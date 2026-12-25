//! One search session per MCP stdio process. No background worker or network access.
use crate::{
    query::{self, SearchHit, SearchMode},
    records::{self, Result},
    vectors,
};
use dq_engine::paths::db_path;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{fs, path::Path};

mod cache;
mod reads;

/// Count escaped JSON bytes without allocating a second copy of the payload.
struct Budget(usize);

impl std::io::Write for Budget {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(bytes.len())
            .ok_or_else(|| std::io::Error::other("output too large"))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
use cache::Cache;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Search {
    pub query: String,
    pub site: Option<String>,
    pub kind: Option<String>,
    pub category: Option<String>,
    pub task: Option<String>,
    pub mode: Option<String>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
    #[serde(default)]
    pub full: bool,
    #[serde(default)]
    pub rerank: bool,
    #[serde(default)]
    pub hierarchical: bool,
    pub max_chars: Option<usize>,
}

#[derive(Clone)]
pub struct Page {
    pub hits: Vec<SearchHit>,
    pub total: i64,
    pub mode: SearchMode,
    pub note: Option<String>,
    cached: bool,
}

impl Page {
    pub fn json(&self) -> Value {
        json!({"results":self.hits,"total":self.total,"mode":self.mode.as_str()})
    }
}

impl Search {
    fn mode(&self) -> Result<SearchMode> {
        if self.query.trim().is_empty()
            || self.task.as_deref().is_some_and(|s| !records::slug(s))
            || self
                .kind
                .as_deref()
                .is_some_and(|k| !matches!(k, "code" | "doc"))
            || self.max_chars == Some(0)
            || self.offset.unwrap_or_default() > i64::MAX as usize - 50
        {
            return Err("invalid search parameters".into());
        }
        Ok(self
            .mode
            .clone()
            .or_else(|| {
                std::env::var("DQ_SEARCH_MODE")
                    .ok()
                    .filter(|m| !m.is_empty())
            })
            .as_deref()
            .unwrap_or("hybrid")
            .parse()?)
    }

    fn run(
        &self,
        index: &Connection,
        model: &mut Model,
        mode: SearchMode,
        feedback: Option<&Connection>,
    ) -> Result<Page> {
        let site = self.site.as_deref();
        let kind = self.kind.as_deref();
        let vector = model
            .get(index, mode, site, kind)
            .and_then(|e| e.encode_query(&self.query).ok());
        let used = if vector.is_some() {
            mode
        } else {
            SearchMode::Lexical
        };
        let output = if self.full {
            query::Output::Full {
                max_chars: self.max_chars.unwrap_or(usize::MAX),
            }
        } else {
            query::Output::Preview
        };
        let (hits, total) = query::Retrieval {
            query: &self.query,
            query_vec: vector.as_deref(),
            mode: used,
            hierarchical: self.hierarchical,
            site,
            kind,
            category: self.category.as_deref(),
        }
        .ranked(
            index,
            query::Window {
                limit: self.limit.unwrap_or(5),
                offset: self.offset.unwrap_or_default(),
                output,
            },
            self.rerank,
            feedback.zip(self.task.as_deref()),
        )?;
        Ok(Page {
            hits,
            total,
            mode: used,
            note: None,
            cached: false,
        })
    }
}

#[derive(Default)]
pub(crate) struct Model(Option<vectors::Embedder>);
impl Model {
    pub(crate) fn get(
        &mut self,
        index: &Connection,
        mode: SearchMode,
        site: Option<&str>,
        kind: Option<&str>,
    ) -> Option<&vectors::Embedder> {
        let partition = query::pydantic::docs::search_partition(site);
        if !query::wants_vectors(mode, kind) || !vectors::has_vectors(index, partition) {
            return None;
        }
        // Retry on the next request if a background install hasn't finished yet.
        let active = vectors::active_model(index).ok()??;
        if self.0.as_ref().is_none_or(|m| m.fingerprint() != active) {
            self.0 = vectors::Embedder::cached().ok();
        }
        self.0.as_ref().filter(|m| m.fingerprint() == active)
    }
}

/// Keep the WAL open between requests. Only derived locator rows are written
/// here. Annotation commands use separate connections with full synchronization.
struct Locators {
    db: Connection,
    identity: fs::Metadata,
}
impl Locators {
    fn acquire(slot: &mut Option<Self>) -> Result<&Connection> {
        let path = records::db_path();
        if !slot.as_ref().is_some_and(|d| same_file(&d.identity, &path)) {
            *slot = None;
            let db = records::open()?;
            db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;
            *slot = Some(Self {
                db,
                identity: fs::metadata(path)?,
            });
        }
        Ok(&slot.as_ref().unwrap().db)
    }
}

struct Store {
    index: Connection,
    directory: fs::Metadata,
    identity: fs::Metadata,
    cache: Cache,
}
fn same_file(identity: &fs::Metadata, path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(path).is_ok_and(|m| m.dev() == identity.dev() && m.ino() == identity.ino())
    }
    #[cfg(not(unix))]
    {
        let _ = (path, identity);
        false
    }
}

#[derive(Default)]
pub struct Session {
    locators: Option<Locators>,
    store: Option<Store>,
    model: Model,
    cache_hit: bool,
}

impl Session {
    fn connect(&mut self) -> Result<()> {
        let path = db_path();
        if self
            .store
            .as_ref()
            .is_some_and(|store| same_file(&store.identity, &path))
        {
            return Ok(());
        }
        // An atomic directory swap carries its own WAL and shared memory.
        // A file-only swap in the same directory can leave the old WAL behind.
        let parent = path.parent().ok_or("missing index directory")?;
        if self
            .store
            .as_ref()
            .is_some_and(|store| same_file(&store.directory, parent))
            && fs::metadata(path.with_extension("db-wal")).is_ok_and(|f| f.len() > 0)
        {
            return Err("index replaced with an active SQLite WAL. Close writers and install a checkpointed database before restarting DQ".into());
        }
        self.store = None;
        self.model = Model::default();
        let identity =
            fs::metadata(&path).map_err(|_| "local index unavailable. Run dq-sql rebuild first")?;
        let index = crate::db::open_reader(&path)?;
        self.store = Some(Store {
            directory: fs::metadata(parent)?,
            index,
            identity,
            cache: Cache::default(),
        });
        Ok(())
    }

    /// Open the read-only index and load its matching cached embedder if available.
    /// A missing index or model is retried by the next real request.
    pub fn warm_reader(&mut self) {
        if self.connect().is_ok() {
            let index = &self.store.as_ref().unwrap().index;
            self.model.get(index, SearchMode::Hybrid, None, Some("doc"));
        }
    }

    /// Whether the most recent search used the session page cache.
    pub fn cache_hit(&self) -> bool {
        self.cache_hit
    }

    /// Query the index without opening a local feedback database.
    pub fn search_read_only(&mut self, request: &Search) -> Result<Value> {
        if request.task.is_some() {
            return Err("feedback tasks are unavailable in reader mode".into());
        }
        self.search_inner(request, false)
    }

    /// Run a standalone search and register its record locators.
    pub fn search(&mut self, request: &Search) -> Result<Value> {
        self.search_inner(request, true)
    }

    fn search_inner(&mut self, request: &Search, register: bool) -> Result<Value> {
        let mode = request.mode()?;
        self.connect()?;
        let store = self.store.as_mut().unwrap();
        let page = execute(
            &store.index,
            &mut self.model,
            Some(&mut store.cache),
            Some(&mut self.locators),
            request,
            mode,
            register,
        )?;
        self.cache_hit = page.cached;
        let mut out = page.json();
        out["note"] = json!(page.note);
        Ok(out)
    }

    /// Run a scoped lookup or batch using the session's existing index and model.
    pub fn pydantic(&mut self, args: &[String], batch: bool) -> Result<Value> {
        self.connect()?;
        let tx = self.store.as_ref().unwrap().index.unchecked_transaction()?;
        query::pydantic::run(&tx, &mut self.model, args, batch)
    }

    pub fn scan(&mut self, scan: crate::scan::Scan) -> Result<Value> {
        self.connect()?;
        let tx = self.store.as_ref().unwrap().index.unchecked_transaction()?;
        crate::scan::run(
            &tx,
            Locators::acquire(&mut self.locators)?,
            scan,
            &mut self.model,
        )
    }
}

/// The CLI uses the same retrieval and registration path without keeping results.
pub fn search_once(index: &Connection, request: &Search, register: bool) -> Result<Page> {
    execute(
        index,
        &mut Model::default(),
        None,
        None,
        request,
        request.mode()?,
        register,
    )
}

fn execute(
    conn: &Connection,
    model: &mut Model,
    mut cache: Option<&mut Cache>,
    locators: Option<&mut Option<Locators>>,
    request: &Search,
    mode: SearchMode,
    register: bool,
) -> Result<Page> {
    let index = conn.unchecked_transaction()?;
    let db = request.task.as_ref().map(|_| records::open()).transpose()?;
    if let Some(c) = cache.as_mut() {
        // Standalone sessions exclude full bodies. A dedicated reader caches
        // small repeated full-page requests under the same size and TTL limits.
        c.cache_full = !register;
        c.refresh(&index)?;
    }
    let mut page = if let Some(mut hit) = cache.as_mut().and_then(|c| c.lookup(request)) {
        hit.cached = true;
        hit
    } else {
        let page = request.run(&index, model, mode, db.as_ref())?;
        if let Some(c) = cache {
            // A lexical fallback must not mask a newly installed model.
            if mode == page.mode || !query::wants_vectors(mode, request.kind.as_deref()) {
                c.insert(request, &page)
            }
        }
        page
    };
    let repos = page.hits.iter().map(|h| h.repo.clone()).collect::<Vec<_>>();
    page.note = query::freshness_note(&index, &repos);
    drop(index);
    if register {
        let rows = page
            .hits
            .iter()
            .map(|h| (&h.handle, h.repo.as_str(), h.url.as_str()));
        let saved = match db {
            Some(db) => records::register(&db, rows),
            None => match locators {
                Some(slot) => Locators::acquire(slot).and_then(|db| records::register(db, rows)),
                None => records::open().and_then(|db| records::register(&db, rows)),
            },
        };
        if saved.is_err() {
            page.note =
                Some("note: local feedback storage unavailable, use URLs for retrieval".into());
        }
    }
    Ok(page)
}
