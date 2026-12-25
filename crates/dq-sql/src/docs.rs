use crate::vectors;
use dq_engine::{doc_sets, DocRecord};
use ring::digest::{digest, Context, SHA256};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

type DynErr = Box<dyn std::error::Error>;

/// Repo/plugin root holding config/doc_sets.toml + data/. Resolution order:
/// `--docs-root`, then `$DQ_DOCS_ROOT`, then `$CLAUDE_PLUGIN_ROOT` (the deployed
/// plugin), then the current directory — so running from a checkout just works.
pub fn docs_root(flag: Option<&str>) -> PathBuf {
    if let Some(d) = flag {
        return PathBuf::from(d);
    }
    for var in ["DQ_DOCS_ROOT", "CLAUDE_PLUGIN_ROOT"] {
        if let Ok(d) = std::env::var(var) {
            if !d.is_empty() {
                return PathBuf::from(d);
            }
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

pub(crate) fn pydantic_category(source: &str) -> Option<&'static str> {
    match source {
        "pydantic_ai" => Some("ai"),
        "pydantic_settings" => Some("settings"),
        "pydantic_hub" => Some("overview"),
        _ => None,
    }
}

// A standalone rebuild owns only its own JSONL sources. Legacy imports have
// no stamp. Adopt them when explicitly listed, never prune them by inference.
fn owner(root: &Path) -> Result<String, DynErr> {
    let path = root.canonicalize()?;
    Ok(format!(
        "jsonl-v1:{:?}:",
        digest(&SHA256, path.as_os_str().as_encoded_bytes())
    ))
}

fn journal_exists(conn: &Connection, name: &str) -> std::io::Result<bool> {
    let Some(parent) = conn.path().and_then(|p| Path::new(p).parent()) else {
        return Ok(false);
    };
    if Path::new(name).file_name() != Some(name.as_ref()) {
        return Ok(false);
    }
    parent
        .join("sync")
        .join(name)
        .join("journal.db")
        .try_exists()
}

// Fail closed for replicas, snapshots, worker state (including partial
// checkpoints), unknown provenance and a journal surviving an older rebuild.
fn protected(
    conn: &Connection,
    prefix: &str,
    allow_legacy: bool,
) -> Result<HashSet<String>, DynErr> {
    let mut stmt = conn.prepare(
        "SELECT name,origin_type IS 'local' AND meta IS NULL,content_sha FROM sources WHERE kind='doc'",
    )?;
    let mut rows = stmt.query([])?;
    let mut names = HashSet::new();
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let stamp: Option<String> = row.get(2)?;
        if !row.get::<_, bool>(1)?
            || stamp
                .as_ref()
                .map_or(!allow_legacy, |s| !s.starts_with(prefix))
            || journal_exists(conn, &name)?
        {
            names.insert(name);
        }
    }
    Ok(names)
}

fn records<'a>(
    name: &'a str,
    files: &'a [String],
) -> impl Iterator<Item = serde_json::Result<DocRecord>> + 'a {
    files
        .iter()
        .flat_map(|text| text.lines())
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(move |line| {
            let mut r: DocRecord = serde_json::from_str(line)?;
            if name == "pydantic" && r.category.is_none() {
                r.category = match r.source_site.as_str() {
                    "pydantic" => Some("validation"),
                    source => pydantic_category(source),
                }
                .map(str::to_owned);
            }
            Ok(r)
        })
}

// Compare the actual indexed fields once when adopting an unstamped source.
// Reusing its rows also preserves FTS rowids and embeddings.
fn matches_legacy(tx: &Connection, name: &str, files: &[String]) -> Result<bool, DynErr> {
    let mut stmt = tx.prepare(
        "SELECT path,signature,body,anchor,heading_level,url,category,lang
        FROM symbols INDEXED BY symbols_repo WHERE repo=? AND kind='doc' ORDER BY id",
    )?;
    let mut rows = stmt.query([name])?;
    for record in records(name, files) {
        let r = record?;
        let Some(row) = rows.next()? else {
            return Ok(false);
        };
        if row.get::<_, String>(0)? != r.page
            || row.get::<_, String>(1)? != r.title
            || row.get::<_, String>(2)? != r.md_text
            || row.get::<_, Option<String>>(3)? != r.anchor
            || row.get::<_, i32>(4)? != r.heading_level
            || row.get::<_, String>(5)? != r.url
            || row.get::<_, Option<String>>(6)? != r.category
            || row.get::<_, String>(7)? != "doc"
        {
            return Ok(false);
        }
    }
    Ok(rows.next()?.is_none())
}

fn load_set(
    tx: &Connection,
    root: &Path,
    prefix: &str,
    set: &doc_sets::DocSetEntry,
) -> Result<usize, DynErr> {
    let name = &set.name;
    let prior = tx
        .query_row(
            "SELECT kind,content_sha,record_count FROM sources WHERE name=?",
            [name],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()?;
    if prior.as_ref().is_some_and(|(kind, _, _)| kind != "doc") {
        return Err(format!("documentation name {name} belongs to code").into());
    }
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM symbols INDEXED BY symbols_repo WHERE repo=? AND kind='doc'",
        [name],
        |r| r.get(0),
    )?;
    let populated = count > 0 || prior.as_ref().is_some_and(|(_, _, n)| *n > 0);
    let mut hash = Context::new(&SHA256);
    let mut files = Vec::new();
    for file in &set.jsonl_files {
        let path = root.join(&set.data_dir).join(file);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound
                    && set.optional_until_ingested
                    && !populated =>
            {
                continue
            }
            Err(e) => return Err(format!("{}: {e}", path.display()).into()),
        };
        hash.update(&(text.len() as u64).to_le_bytes());
        hash.update(text.as_bytes());
        files.push(text);
    }
    let stamp = format!("{prefix}{:?}", hash.finish());
    if let Some((_, previous, stored)) = prior {
        if count == stored {
            if previous.as_ref() == Some(&stamp) {
                return Ok(count as usize);
            }
            if previous.is_none() && matches_legacy(tx, name, &files)? {
                tx.execute(
                    "UPDATE sources SET content_sha=? WHERE name=?",
                    params![stamp, name],
                )?;
                return Ok(count as usize);
            }
        }
    }
    tx.execute("DELETE FROM symbols WHERE kind='doc' AND repo=?", [name])?;
    let mut ins = tx.prepare_cached(
        "INSERT INTO symbols(repo,path,lang,signature,body,anchor,heading_level,url,kind,category)
         VALUES (?1,?2,'doc',?3,?4,?5,?6,?7,'doc',?8)",
    )?;
    let mut loaded = 0i64;
    for record in records(name, &files) {
        let r = record?;
        ins.execute(params![
            name,
            r.page,
            r.title,
            r.md_text,
            r.anchor,
            r.heading_level,
            r.url,
            r.category
        ])?;
        loaded += 1;
    }
    if loaded == 0 && populated {
        return Err(format!("refusing to empty previously populated set {name}").into());
    }
    if loaded > 0 || !set.optional_until_ingested {
        tx.execute(
            "INSERT INTO sources(name,kind,origin_type,record_count,indexed_at,content_sha)
            VALUES (?1,'doc','local',?2,unixepoch(),?3)
            ON CONFLICT(name) DO UPDATE SET record_count=excluded.record_count,
            indexed_at=excluded.indexed_at, content_sha=excluded.content_sha",
            params![name, loaded, stamp],
        )?;
    }
    Ok(loaded as usize)
}

/// Refresh changed standalone JSONL collections atomically. A worker owns
/// journaled collections even if they also appear in this manifest.
pub fn load_docsets(conn: &mut Connection, root: &Path) -> Result<usize, DynErr> {
    let manifest = doc_sets::parse(&std::fs::read_to_string(root.join("config/doc_sets.toml"))?)?;
    let prefix = owner(root)?;
    let tx = conn.transaction()?;
    let skip = protected(&tx, &prefix, true)?;
    let mut seen = HashSet::new();
    let mut total = 0;
    for set in &manifest.sets {
        if !seen.insert(&set.name) {
            return Err(format!("duplicate documentation set {}", set.name).into());
        }
        if !skip.contains(&set.name) && !journal_exists(&tx, &set.name)? {
            total += load_set(&tx, root, &prefix, set)?;
        }
    }
    let owned = {
        let mut stmt =
            tx.prepare("SELECT name FROM sources WHERE kind='doc' AND instr(content_sha,?)=1")?;
        let rows = stmt.query_map([&prefix], |r| r.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for name in owned {
        if !seen.contains(&name) && !skip.contains(&name) {
            tx.execute("DELETE FROM symbols WHERE repo=? AND kind='doc'", [&name])?;
            tx.execute("DELETE FROM sources WHERE name=? AND kind='doc'", [&name])?;
        }
    }
    tx.commit()?;
    if !skip.is_empty() {
        eprintln!(
            "rebuild: preserved {} externally managed collections",
            skip.len()
        );
    }
    Ok(total)
}

/// Retry missing vectors even after an earlier offline rebuild. Skip model
/// loading entirely if the vector index is complete.
pub fn embed_rebuild(conn: &mut Connection, root: &Path) -> Result<(), DynErr> {
    let complete: bool = conn.query_row(
        "SELECT (SELECT count(*) FROM symbols WHERE kind='doc') = (SELECT count(*) FROM symbols_vec)",
        [], |r|r.get(0))?;
    if complete {
        return Ok(());
    }
    let prefix = owner(root)?;
    // A worker may still be filling its own rows. Do not fetch a model
    // just because a projection is incomplete.
    let skip = protected(conn, &prefix, false)?;
    if !skip.is_empty() {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT repo FROM symbols WHERE kind='doc'
             AND NOT EXISTS (SELECT 1 FROM symbols_vec WHERE rowid=symbols.id)",
        )?;
        let gaps = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        if gaps.is_subset(&skip) {
            return Ok(());
        }
    }
    let emb = vectors::Embedder::load()?;
    // Recheck ownership after model loading, in the transaction that writes vectors.
    let tx = conn.transaction()?;
    let skip = protected(&tx, &prefix, false)?;
    let stats = vectors::sync_excluding(&tx, emb.id(), Some(&emb), &skip)?;
    tx.commit()?;
    eprintln!(
        "rebuild: {} embedded, {} from cache, {} already present",
        stats.embedded, stats.cached, stats.present
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pydantic_import_fills_only_missing_categories() {
        let dir = std::env::temp_dir().join(format!("dq_pydantic_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("config")).unwrap();
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::write(
            dir.join("config/doc_sets.toml"),
            r#"[[sets]]
name = "pydantic"
data_dir = "data"
jsonl_files = ["sample.jsonl"]
"#,
        )
        .unwrap();
        let rows = [
            ("pydantic", None),
            ("pydantic_ai", None),
            ("pydantic_settings", None),
            ("pydantic_ai", Some("custom")),
        ];
        let records = rows
            .iter()
            .enumerate()
            .map(|(id, (site, category))| {
                serde_json::json!({
                    "title": "docs", "anchor": "intro", "heading_level": 1,
                    "md_text": "sample", "page": "docs/intro", "url": format!("https://d/{id}"),
                    "source_site": site, "category": category
                })
                .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(dir.join("data/sample.jsonl"), records).unwrap();
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate(&conn).unwrap();
        load_docsets(&mut conn, &dir).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        let mut stmt = conn
            .prepare("SELECT category FROM symbols ORDER BY id")
            .unwrap();
        let values = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(values, ["validation", "ai", "settings", "custom"]);
    }

    #[test]
    fn loads_a_doc_set_into_symbols_and_sources() {
        let dir = std::env::temp_dir().join(format!("dqdocs_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("config")).unwrap();
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::write(
            dir.join("config/doc_sets.toml"),
            "[[sets]]\nname = \"demo\"\ndisplay_name = \"Demo\"\ndata_dir = \"data\"\njsonl_files = [\"demo.jsonl\"]\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("data/demo.jsonl"),
            "{\"title\":\"Intro\",\"anchor\":\"intro\",\"heading_level\":1,\"md_text\":\"hello world\",\"url\":\"https://x/y#intro\",\"page\":\"docs/intro\",\"source_site\":\"demo\"}\n",
        )
        .unwrap();

        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate(&conn).unwrap();
        let n = load_docsets(&mut conn, &dir).unwrap();
        assert_eq!(n, 1);

        let (repo, kind, sig, body): (String, String, String, String) = conn
            .query_row(
                "SELECT repo, kind, signature, body FROM symbols WHERE kind='doc'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            (repo.as_str(), kind.as_str(), sig.as_str(), body.as_str()),
            ("demo", "doc", "Intro", "hello world")
        );
        let scount: i64 = conn
            .query_row(
                "SELECT record_count FROM sources WHERE name='demo' AND kind='doc'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(scount, 1);

        let fts: i64 = conn
            .query_row(
                "SELECT count(*) FROM symbols_fts WHERE symbols_fts MATCH 'hello'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(fts, 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dropping_a_set_from_the_manifest_prunes_its_rows() {
        let dir = std::env::temp_dir().join(format!("dqdocs_prune_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("config")).unwrap();
        std::fs::create_dir_all(dir.join("data")).unwrap();
        let rec = |site: &str| {
            format!("{{\"title\":\"T\",\"anchor\":\"t\",\"heading_level\":1,\"md_text\":\"body\",\"url\":\"https://x/{site}#t\",\"page\":\"docs/t\",\"source_site\":\"{site}\"}}\n")
        };
        std::fs::write(dir.join("data/a.jsonl"), rec("a")).unwrap();
        std::fs::write(dir.join("data/b.jsonl"), rec("b")).unwrap();

        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate(&conn).unwrap();

        let two = "[[sets]]\nname = \"a\"\ndata_dir = \"data\"\njsonl_files = [\"a.jsonl\"]\n\
                   [[sets]]\nname = \"b\"\ndata_dir = \"data\"\njsonl_files = [\"b.jsonl\"]\n";
        std::fs::write(dir.join("config/doc_sets.toml"), two).unwrap();
        load_docsets(&mut conn, &dir).unwrap();

        let one = "[[sets]]\nname = \"a\"\ndata_dir = \"data\"\njsonl_files = [\"a.jsonl\"]\n";
        std::fs::write(dir.join("config/doc_sets.toml"), one).unwrap();
        load_docsets(&mut conn, &dir).unwrap();

        let b_symbols: i64 = conn
            .query_row("SELECT count(*) FROM symbols WHERE repo='b'", [], |r| {
                r.get(0)
            })
            .unwrap();
        let b_sources: i64 = conn
            .query_row("SELECT count(*) FROM sources WHERE name='b'", [], |r| {
                r.get(0)
            })
            .unwrap();
        let b_fts: i64 = conn
            .query_row(
                "SELECT count(*) FROM symbols_fts WHERE symbols_fts MATCH 'body'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!((b_symbols, b_sources, b_fts), (0, 0, 1));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
