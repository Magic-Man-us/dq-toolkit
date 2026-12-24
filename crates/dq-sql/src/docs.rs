use dq_engine::doc_sets;
use rusqlite::{params, Connection};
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

/// Load every doc set from <root>/config/doc_sets.toml + <root>/<data_dir>/*.jsonl
/// into `symbols` (kind='doc') and the `sources` registry. Full replace: every
/// doc row is cleared first, so a set dropped from the manifest leaves no
/// orphans, then the current manifest is reloaded — all in one transaction, so
/// a mid-load failure rolls back to the prior state.
pub fn load_docsets(conn: &mut Connection, root: &Path) -> Result<usize, DynErr> {
    let cfg = std::fs::read_to_string(root.join("config").join("doc_sets.toml"))?;
    let manifest = doc_sets::parse(&cfg)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let mut total = 0usize;
    let tx = conn.transaction()?;
    let previous = {
        let mut s = tx.prepare("SELECT DISTINCT repo FROM symbols WHERE kind='doc'")?;
        let rows = s.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<std::collections::HashSet<_>>>()?
    };
    tx.execute("DELETE FROM symbols WHERE kind='doc'", [])?;
    tx.execute("DELETE FROM sources WHERE kind='doc'", [])?;
    {
        let mut ins = tx.prepare(
            "INSERT INTO symbols(repo, path, lang, signature, body, anchor, heading_level, url, kind, category)
             VALUES (?1, ?2, 'doc', ?3, ?4, ?5, ?6, ?7, 'doc', ?8)",
        )?;
        for set in &manifest.sets {
            let mut count = 0i64;
            for file in &set.jsonl_files {
                let path = root.join(&set.data_dir).join(file);
                let text = match std::fs::read_to_string(&path) {
                    Ok(text) => text,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::NotFound
                            && set.optional_until_ingested
                            && !previous.contains(&set.name) =>
                    {
                        continue
                    }
                    Err(e) => return Err(format!("{}: {e}", path.display()).into()),
                };
                for line in text.lines() {
                    let line = line.trim();
                    if line.is_empty() {
                        continue;
                    }
                    let r: dq_engine::DocRecord = serde_json::from_str(line)?;
                    // Older bundled records only identify the source site.
                    let category = r.category.as_deref().or_else(|| {
                        if set.name != "pydantic" {
                            return None;
                        }
                        match r.source_site.as_str() {
                            "pydantic" => Some("validation"),
                            source => pydantic_category(source),
                        }
                    });
                    ins.execute(params![
                        set.name,
                        r.page,
                        r.title,
                        r.md_text,
                        r.anchor,
                        r.heading_level,
                        r.url,
                        category
                    ])?;
                    count += 1;
                }
            }
            if count == 0 && previous.contains(&set.name) {
                return Err(
                    format!("refusing to empty previously populated set {}", set.name).into(),
                );
            }
            if count == 0 && set.optional_until_ingested {
                continue;
            }
            tx.execute(
                "INSERT INTO sources(name, kind, origin_type, record_count, indexed_at)
                 VALUES (?1, 'doc', 'local', ?2, ?3)",
                params![set.name, count, now],
            )?;
            total += count as usize;
        }
    }
    tx.commit()?;
    Ok(total)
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
