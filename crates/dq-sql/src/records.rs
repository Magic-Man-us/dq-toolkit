//! Local record locators and revision-bound annotations, independent of code.db.
use crate::query::{self, SearchHit};
use ring::digest::{Context, SHA256};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::HashSet, fs::OpenOptions};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn digest(fields: &[&str]) -> String {
    let mut ctx = Context::new(&SHA256);
    for field in fields {
        ctx.update(&(field.len() as u64).to_be_bytes());
        ctx.update(field.as_bytes());
    }
    let bytes = ctx.finish();
    format!(
        "{:032x}",
        u128::from_be_bytes(bytes.as_ref()[..16].try_into().unwrap())
    )
}

#[derive(Clone, Debug, Serialize)]
pub struct Handle {
    pub id: String,
    pub revision: String,
    pub kind: String,
}

impl Handle {
    pub fn new(kind: &str, repo: &str, url: &str, signature: &str, body: &str) -> Self {
        let symbol = if kind == "code" { signature } else { "" };
        let key = digest(&["dq-record-v1", kind, repo, url, symbol]);
        Self {
            id: format!("dq_{key}"),
            revision: digest(&["dq-content-v1", signature, body]),
            kind: kind.into(),
        }
    }
}

pub fn open() -> Result<Connection> {
    if std::env::var("DQ_FEEDBACK").as_deref() == Ok("off") {
        return Err("local record storage disabled by DQ_FEEDBACK=off".into());
    }
    let dir = dq_engine::paths::data_dir();
    if !dir.is_absolute() {
        return Err("DQ requires an absolute data directory".into());
    }
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("feedback.db");
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(&path) {
        Ok(_) => (),
        Err(e)
            if e.kind() == std::io::ErrorKind::AlreadyExists
                && path.symlink_metadata()?.is_file() => {}
        Err(e) => return Err(e.into()),
    }
    let db = Connection::open(path)?;
    db.execute_batch("PRAGMA foreign_keys=ON;
    CREATE TABLE IF NOT EXISTS locator(id TEXT PRIMARY KEY,kind TEXT NOT NULL,repo TEXT NOT NULL,url TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS feedback(
        id TEXT NOT NULL REFERENCES locator(id),task TEXT NOT NULL,author TEXT NOT NULL,
        revision TEXT NOT NULL, usefulness INTEGER NOT NULL CHECK(usefulness BETWEEN 1 AND 5),
        outcome TEXT NOT NULL,tags TEXT NOT NULL,alias TEXT,updated INTEGER NOT NULL,
        PRIMARY KEY(task,id,author), UNIQUE(task,author,alias));")?;
    Ok(db)
}

pub fn register<'a>(
    db: &Connection,
    rows: impl IntoIterator<Item = (&'a Handle, &'a str, &'a str)>,
) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    {
        let mut stmt = tx.prepare(
            "INSERT INTO locator(id,kind,repo,url) VALUES(?,?,?,?) ON CONFLICT(id) DO NOTHING",
        )?;
        for (key, repo, url) in rows {
            stmt.execute(params![key.id, key.kind, repo, url])?;
        }
    }
    tx.commit()?;
    Ok(())
}

fn hex(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub fn slug(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

struct Row {
    handle: Handle,
    repo: String,
    url: String,
    path: String,
    signature: String,
    body: String,
    line: Option<i64>,
    end_line: Option<i64>,
    commit: Option<String>,
}

enum Resolution {
    Found(Box<Row>),
    Missing,
    Ambiguous,
}

fn resolve(index: &Connection, db: &Connection, id: &str) -> Result<Resolution> {
    if !id.strip_prefix("dq_").is_some_and(hex) {
        return Err("invalid record ID".into());
    }
    let locator = db
        .query_row("SELECT kind,repo,url FROM locator WHERE id=?", [id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .optional()?;
    let Some((kind, repo, url)) = locator else {
        return Ok(Resolution::Missing);
    };
    let mut stmt = index.prepare_cached(
        "SELECT s.signature,s.body,s.path,s.line,s.end_line,nullif(src.revision,'')
        FROM symbols s INDEXED BY symbols_url LEFT JOIN sources src ON src.name=s.repo
        WHERE s.url=? AND s.kind=? AND s.repo=?",
    )?;
    let mut rows = stmt.query(params![url, kind, repo])?;
    let mut found = None;
    while let Some(r) = rows.next()? {
        let signature: String = r.get(0)?;
        let body: String = r.get(1)?;
        let handle = Handle::new(&kind, &repo, &url, &signature, &body);
        if handle.id != id {
            continue;
        }
        if found.is_some() {
            return Ok(Resolution::Ambiguous);
        }
        let commit: Option<String> = r.get(5)?;
        found = Some(Box::new(Row {
            handle,
            repo: repo.clone(),
            url: url.clone(),
            signature,
            body,
            path: r.get(2)?,
            line: r.get(3)?,
            end_line: r.get(4)?,
            commit: commit.filter(|s| {
                kind == "code"
                    && matches!(s.len(), 40 | 64)
                    && s.bytes().all(|b| b.is_ascii_hexdigit())
            }),
        }));
    }
    Ok(found.map_or(Resolution::Missing, Resolution::Found))
}

impl Row {
    fn metadata(&self) -> Value {
        json!({"id":self.handle.id,"revision":self.handle.revision,"status":"current","repo":self.repo,
            "kind":self.handle.kind,"url":self.url,"signature":self.signature,"path":self.path,
            "line":self.line,"end_line":self.end_line,"commit":self.commit})
    }
    fn markdown(&self) -> String {
        let plain = |s: &str| {
            s.chars()
                .filter(|c| !c.is_control())
                .map(|c| if c == '`' { '\'' } else { c })
                .collect::<String>()
        };
        if self.handle.kind == "doc"
            && self.url.starts_with("https://")
            && !self.url.contains(['<', '>', '\\', '"', '`'])
            && !self.url.contains(char::is_whitespace)
            && !self.url[8..].split('/').next().unwrap_or("").contains('@')
        {
            let title = plain(&self.signature)
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('\\', "\\\\")
                .replace('[', "\\[")
                .replace(']', "\\]");
            return format!("[{title}](<{}>)", self.url);
        }
        let commit = self
            .commit
            .as_deref()
            .map(|s| format!("@{s}"))
            .unwrap_or_default();
        format!("`{}{commit}:{}`", plain(&self.repo), plain(&self.url))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ids {
    ids: Vec<String>,
    max_chars: Option<usize>,
    format: Option<String>,
}

pub fn read(index: &Connection, db: &Connection, req: Ids, cite: bool) -> Result<Value> {
    let max = req.max_chars.unwrap_or(4000);
    let format = req.format.as_deref().unwrap_or("markdown");
    if !(1..=16).contains(&req.ids.len())
        || !(1..=100000).contains(&max)
        || !matches!(format, "markdown" | "json")
        || (cite && req.max_chars.is_some())
        || (!cite && req.format.is_some())
    {
        return Err("invalid record request".into());
    }
    let mut repos = Vec::new();
    let mut results = Vec::new();
    for id in req.ids {
        results.push(match resolve(index, db, &id)? {
            Resolution::Missing => json!({"id":id,"status":"missing"}),
            Resolution::Ambiguous => json!({"id":id,"status":"ambiguous"}),
            Resolution::Found(r) => {
                let mut entry = r.metadata();
                if !cite {
                    let body: String = r.body.chars().take(max).collect();
                    entry["truncated"] = json!(body.len() < r.body.len());
                    entry["body"] = Value::String(body);
                } else if format == "markdown" {
                    entry["citation"] = Value::String(r.markdown());
                }
                repos.push(r.repo);
                entry
            }
        });
    }
    Ok(json!({"results":results,"note":query::freshness_note(index,&repos)}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    task: String,
    records: Vec<Rating>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rating {
    id: String,
    revision: String,
    usefulness: u8,
    outcome: String,
    #[serde(default)]
    tags: Vec<String>,
    alias: Option<String>,
}

pub fn annotate(
    index: &Connection,
    db: &mut Connection,
    batch: Batch,
    human: bool,
) -> Result<Value> {
    if !slug(&batch.task) || !(1..=16).contains(&batch.records.len()) {
        return Err("invalid task or batch length".into());
    }
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let author = if human { "human" } else { "agent" };
    let mut seen = HashSet::new();
    for r in &batch.records {
        if !seen.insert(&r.id)
            || !(1..=5).contains(&r.usefulness)
            || !hex(&r.revision)
            || !matches!(
                r.outcome.as_str(),
                "verified" | "supporting" | "unhelpful" | "obsolete"
            )
            || r.tags.len() > 8
            || !r.tags.iter().all(|t| slug(t))
            || r.alias.as_deref().is_some_and(|a| !slug(a))
        {
            return Err("invalid or duplicate rating".into());
        }
        let Resolution::Found(row) = resolve(index, &tx, &r.id)? else {
            return Err("record missing or ambiguous".into());
        };
        if row.handle.revision != r.revision {
            return Err("stale revision; resolve and review again".into());
        }
        tx.execute("INSERT INTO feedback(id,task,author,revision,usefulness,outcome,tags,alias,updated)
        VALUES(?,?,?,?,?,?,?,?,unixepoch()) ON CONFLICT(task,id,author) DO UPDATE SET
        revision=excluded.revision,usefulness=excluded.usefulness,outcome=excluded.outcome,
        tags=excluded.tags,alias=excluded.alias,updated=excluded.updated
        WHERE (feedback.revision,feedback.usefulness,feedback.outcome,feedback.tags,feedback.alias)
        IS NOT (excluded.revision,excluded.usefulness,excluded.outcome,excluded.tags,excluded.alias)",
        params![r.id,batch.task,author,r.revision,r.usefulness,r.outcome,serde_json::to_string(&r.tags)?,r.alias])?;
    }
    tx.commit()?;
    Ok(json!({"saved":seen.len(),"author":author}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filters {
    task: Option<String>,
    alias: Option<String>,
    tag: Option<String>,
    limit: Option<usize>,
}

pub fn recall(index: &Connection, db: &Connection, f: Filters) -> Result<Value> {
    let limit = f.limit.unwrap_or(10);
    let labels = [&f.task, &f.tag, &f.alias];
    if labels.iter().all(|a| a.is_none())
        || !labels.into_iter().flatten().all(|a| slug(a))
        || !(1..=50).contains(&limit)
    {
        return Err("provide a valid task, tag or alias and a limit of 1..50".into());
    }
    let mut stmt = db.prepare(
        "SELECT id,revision,task,author,usefulness,outcome,tags,alias,updated FROM feedback
        WHERE (?1 IS NULL OR task=?1) AND (?2 IS NULL OR alias=?2)
        AND (?3 IS NULL OR EXISTS(SELECT 1 FROM json_each(tags) WHERE value=?3))
        ORDER BY usefulness DESC, updated DESC,id,task,author LIMIT ?4",
    )?;
    let mut rows = stmt.query(params![f.task, f.alias, f.tag, limit as i64])?;
    let mut results = Vec::new();
    let mut repos = Vec::new();
    while let Some(r) = rows.next()? {
        let id: String = r.get(0)?;
        let revision: String = r.get(1)?;
        let mut item = match resolve(index, db, &id)? {
            Resolution::Missing => json!({"id":id,"status":"missing"}),
            Resolution::Ambiguous => json!({"id":id,"status":"ambiguous"}),
            Resolution::Found(row) => {
                let mut item = row.metadata();
                repos.push(row.repo);
                if row.handle.revision != revision {
                    item["status"] = json!("changed");
                }
                item
            }
        };
        item["feedback"] = json!({"revision":revision,"task":r.get::<_,String>(2)?,"author":r.get::<_,String>(3)?,
            "usefulness":r.get::<_,u8>(4)?,"outcome":r.get::<_,String>(5)?,
            "tags":serde_json::from_str::<Value>(&r.get::<_,String>(6)?)?,"alias":r.get::<_,Option<String>>(7)?,"updated":r.get::<_,i64>(8)?});
        results.push(item);
    }
    Ok(json!({"results":results,"note":query::freshness_note(index,&repos)}))
}

/// Rerank a fixed prefix before slicing pages. Exact symbol matches keep their slots.
#[allow(clippy::too_many_arguments)]
pub fn search(
    index: &Connection,
    vector: Option<&[f32]>,
    mode: query::SearchMode,
    site: Option<&str>,
    kind: Option<&str>,
    category: Option<&str>,
    task: Option<(&Connection, &str)>,
    query: &str,
    output: query::Output,
    limit: usize,
    offset: usize,
) -> Result<(Vec<SearchHit>, i64)> {
    let search = |n, start| {
        query::search_window(
            index,
            query,
            vector,
            mode,
            site,
            kind,
            category,
            query::Window {
                limit: n,
                offset: start,
                output,
            },
        )
    };
    let limit = limit.clamp(1, 50);
    let Some((db, task)) = task else {
        return Ok(search(limit, offset)?);
    };
    if !slug(task) {
        return Err("invalid task".into());
    }
    if offset >= 10
        || !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM feedback WHERE task=?)",
            [task],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Ok(search(limit, offset)?);
    }
    let (mut hits, total) = search((offset + limit).max(10), 0)?;
    let mut stmt = db.prepare_cached(
        "SELECT usefulness,outcome,max(0, unixepoch()-updated)
        FROM feedback WHERE task=? AND id=? AND revision=? ORDER BY (author='human') DESC LIMIT 1",
    )?;
    let mut slots = Vec::new();
    let mut scored = Vec::new();
    let q = query.trim();
    for (i, h) in hits.iter().take(10).enumerate() {
        let name = h
            .signature
            .split('(')
            .next()
            .unwrap_or("")
            .split_whitespace()
            .last()
            .unwrap_or("");
        if h.signature.trim().eq_ignore_ascii_case(q) || name.eq_ignore_ascii_case(q) {
            continue;
        }
        let boost = stmt
            .query_row(params![task, h.handle.id, h.handle.revision], |r| {
                let rating = r.get::<_, f64>(0)? - 3.;
                let outcome = r.get::<_, String>(1)?;
                let age = r.get::<_, f64>(2)?;
                let weight = match outcome.as_str() {
                    "verified" => rating * 1.25,
                    "supporting" => rating,
                    _ => -rating.abs().max(1.),
                };
                Ok(weight * 0.5f64.powf(age / (90. * 86400.)))
            })
            .optional()?
            .unwrap_or_default();
        let boost =
            if boost != 0. && !matches!(resolve(index, db, &h.handle.id)?, Resolution::Found(_)) {
                0.
            } else {
                boost
            };
        slots.push(i);
        scored.push((i as f64 - boost, h.clone()));
    }
    scored.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (slot, (_, hit)) in slots.into_iter().zip(scored) {
        hits[slot] = hit;
    }
    Ok((hits.into_iter().skip(offset).take(limit).collect(), total))
}
