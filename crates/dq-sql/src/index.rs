use dq_scan::shard::Shard;
use rusqlite::{params, Connection};
use std::path::Path;

pub(crate) fn lang_of_path(path: &str) -> String {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    match ext.as_str() {
        "rs" => "rust".into(),
        "py" | "pyi" => "python".into(),
        "ts" | "tsx" => "typescript".into(),
        "js" | "jsx" | "mjs" | "cjs" => "javascript".into(),
        "go" => "go".into(),
        "" => "other".into(),
        _ => ext,
    }
}

pub(crate) fn git_head(dir: &Path) -> Option<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8(out.stdout).ok()?.trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

pub(crate) fn index_shard(
    conn: &mut Connection,
    repo: &str,
    head_sha: &str,
    shard: &Shard,
) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    tx.execute("DELETE FROM symbols WHERE repo = ?1", params![repo])?;
    tx.execute("DELETE FROM defs WHERE repo = ?1", params![repo])?;
    tx.execute("DELETE FROM refs WHERE repo = ?1", params![repo])?;
    tx.execute("DELETE FROM edges WHERE repo = ?1", params![repo])?;
    let mut name_to_id: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    {
        let mut s = tx.prepare(
            "INSERT INTO symbols(repo, path, lang, signature, body, anchor, heading_level, url,
                                 kind, symbol_kind, container, line, end_line, meta)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'code', ?9, ?10, ?11, ?12, ?13)",
        )?;
        for (i, r) in shard.records.iter().enumerate() {
            let m = shard.metas.get(i);
            s.execute(params![
                repo,
                r.page,
                lang_of_path(&r.page),
                r.title,
                r.md_text,
                r.anchor,
                r.heading_level,
                r.url,
                m.map(|m| m.symbol_kind.as_str()),
                m.and_then(|m| m.container.as_deref()),
                m.map(|m| m.line as i64),
                m.map(|m| m.end_line as i64),
                m.and_then(|m| m.meta_json.as_deref()),
            ])?;
            if let Some(m) = m {
                name_to_id.insert(m.name.clone(), tx.last_insert_rowid());
            }
        }
        let mut d = tx.prepare("INSERT INTO defs(name, repo, path, lang, line, end_line, kind) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)")?;
        for e in &shard.defs {
            d.execute(params![
                e.name,
                repo,
                e.path,
                lang_of_path(&e.path),
                e.line as i64,
                e.end_line as i64,
                format!("{:?}", e.kind)
            ])?;
        }
        let mut f = tx
            .prepare("INSERT INTO refs(name, repo, path, line, col) VALUES (?1, ?2, ?3, ?4, ?5)")?;
        for e in &shard.refs {
            f.execute(params![e.name, repo, e.path, e.line as i64, e.col as i64])?;
        }
        let mut g = tx.prepare(
            "INSERT INTO edges(repo, src, dst_name, dst_id, kind) VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        for edge in &shard.edges {
            let Some(&src) = name_to_id.get(&edge.src_name) else {
                continue;
            };
            let dst = name_to_id.get(&edge.dst_name).copied();
            g.execute(params![repo, src, edge.dst_name, dst, edge.kind])?;
        }
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    tx.execute(
        "INSERT INTO sources(name, kind, origin_type, location, root, revision, record_count, indexed_at)
         VALUES (?1, 'code', 'git', ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(name) DO UPDATE SET kind='code', origin_type='git', location=excluded.location,
            root=excluded.root, revision=excluded.revision,
            record_count=excluded.record_count, indexed_at=excluded.indexed_at",
        params![repo, shard.git_remote, shard.root.display().to_string(), head_sha, shard.records.len() as i64, now],
    )?;
    tx.commit()
}

/// Index a single repo from its working tree, always re-scanning (no HEAD-gate —
/// working trees are dirty). Stores an empty `revision` so a later `index_all` over
/// the clone cache always re-evaluates this repo rather than HEAD-skipping it.
/// Returns (repo_name, symbol_count).
pub fn index_one(conn: &mut Connection, dir: &Path) -> rusqlite::Result<(String, usize)> {
    let repo = dq_scan::repo_name_of(dir);
    let shard = dq_scan::index_repo(dir);
    let n = shard.records.len();
    index_shard(conn, &repo, "", &shard)?;
    Ok((repo, n))
}

#[derive(Debug, Default)]
pub struct IndexStats {
    pub indexed: usize,
    pub skipped: usize,
    pub removed: usize,
}

pub fn index_all(conn: &mut Connection, cache_root: &Path) -> rusqlite::Result<IndexStats> {
    let mut stats = IndexStats::default();

    let mut on_disk: std::collections::BTreeMap<String, std::path::PathBuf> =
        std::collections::BTreeMap::new();
    if let Ok(entries) = std::fs::read_dir(cache_root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            if !path.join(".git").exists() {
                continue;
            }
            on_disk.insert(dq_scan::repo_name_of(&path), path);
        }
    }

    for (repo, dir) in &on_disk {
        let head = git_head(dir).unwrap_or_default();
        let stored: Option<String> = conn
            .query_row(
                "SELECT head_sha FROM repos WHERE repo = ?1",
                params![repo],
                |r| r.get(0),
            )
            .ok();
        // Only skip on a real, matching HEAD. An empty head (no commits / git
        // failure) is never a valid skip key, so such repos always re-index
        // rather than being silently treated as "unchanged".
        if stored.as_deref() == Some(head.as_str()) && !head.is_empty() {
            stats.skipped += 1;
            continue;
        }
        let shard = dq_scan::index_repo(dir);
        index_shard(conn, repo, &head, &shard)?;
        stats.indexed += 1;
    }

    let known: Vec<String> = {
        let mut stmt = conn.prepare("SELECT repo FROM repos")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.filter_map(Result::ok).collect()
    };
    for repo in known {
        if !on_disk.contains_key(&repo) {
            let tx = conn.transaction()?;
            tx.execute("DELETE FROM symbols WHERE repo=?1", params![repo])?;
            tx.execute("DELETE FROM defs WHERE repo=?1", params![repo])?;
            tx.execute("DELETE FROM refs WHERE repo=?1", params![repo])?;
            tx.execute("DELETE FROM edges WHERE repo=?1", params![repo])?;
            tx.execute(
                "DELETE FROM sources WHERE name=?1 AND kind='code'",
                params![repo],
            )?;
            tx.commit()?;
            stats.removed += 1;
        }
    }
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dq_engine::DocRecord;
    use dq_scan::navindex::{DefEntry, DefKind, RefEntry};
    use dq_scan::shard::Shard;

    fn fixture_shard() -> Shard {
        Shard {
            git_remote: Some("https://github.com/me/widget".into()),
            root: std::path::PathBuf::from("/tmp/widget"),
            records: vec![DocRecord {
                title: "alpha() -> u8".into(),
                anchor: None,
                heading_level: 2,
                md_text: "pub fn alpha() -> u8 { 1 }".into(),
                url: "src/lib.rs#L1-L1".into(),
                page: "src/lib.rs".into(),
                source_site: "widget".into(),
                category: None,
            }],
            defs: vec![DefEntry {
                name: "alpha".into(),
                path: "src/lib.rs".into(),
                line: 1,
                end_line: 1,
                kind: DefKind::Function,
            }],
            refs: vec![RefEntry {
                name: "alpha".into(),
                path: "src/main.rs".into(),
                line: 5,
                col: 9,
            }],
            metas: vec![dq_scan::navindex::SymbolMeta {
                name: "alpha".into(),
                symbol_kind: "function".into(),
                container: None,
                line: 1,
                end_line: 1,
                meta_json: Some("{\"is_async\":false}".into()),
            }],
            edges: vec![dq_scan::navindex::EdgeEntry {
                src_name: "alpha".into(),
                dst_name: "Base".into(),
                kind: "inherits".into(),
            }],
        }
    }

    #[test]
    fn index_shard_populates_all_tables_and_reindex_replaces() {
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate(&conn).unwrap();
        let s = fixture_shard();
        index_shard(&mut conn, "widget", "sha1", &s).unwrap();

        let count = |c: &rusqlite::Connection, t: &str| -> i64 {
            c.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(count(&conn, "symbols"), 1);
        assert_eq!(count(&conn, "symbols_fts"), 1);
        assert_eq!(count(&conn, "defs"), 1);
        assert_eq!(count(&conn, "refs"), 1);
        let (root, head): (String, String) = conn
            .query_row(
                "SELECT root, head_sha FROM repos WHERE repo='widget'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(head, "sha1");
        assert!(root.contains("widget"));

        let (lang, url, hl): (String, String, i64) = conn
            .query_row(
                "SELECT lang, url, heading_level FROM symbols WHERE repo='widget'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(lang, "rust");
        assert_eq!(url, "src/lib.rs#L1-L1");
        assert_eq!(hl, 2);
        let dlang: String = conn
            .query_row("SELECT lang FROM defs WHERE name='alpha'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(dlang, "rust");
        let iat: i64 = conn
            .query_row(
                "SELECT indexed_at FROM repos WHERE repo='widget'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(iat > 0, "indexed_at should be set");

        // structured columns populated from the shard's metas
        let sk: String = conn
            .query_row(
                "SELECT symbol_kind FROM symbols WHERE repo='widget'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(sk, "function");

        // the fixture's edge (alpha inherits Base) is populated, src resolved to alpha's id
        let (ekind, edst): (String, String) = conn
            .query_row(
                "SELECT kind, dst_name FROM edges WHERE repo='widget'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((ekind.as_str(), edst.as_str()), ("inherits", "Base"));
        let src_is_alpha: i64 = conn
            .query_row(
                "SELECT count(*) FROM edges e JOIN symbols s ON s.id = e.src WHERE s.signature LIKE 'alpha%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            src_is_alpha, 1,
            "edge src must resolve to the alpha symbol id"
        );

        // registry row lands in `sources` (kind='code'); a stray edge must be cleared on reindex
        let (skind, scount): (String, i64) = conn
            .query_row(
                "SELECT kind, record_count FROM sources WHERE name='widget'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(skind, "code");
        assert_eq!(scount, 1);
        conn.execute(
            "INSERT INTO edges(repo, src, dst_name, dst_id, kind) VALUES('widget', 1, 'STRAY', NULL, 'inherits')",
            [],
        )
        .unwrap();

        index_shard(&mut conn, "widget", "sha2", &s).unwrap();
        assert_eq!(
            count(&conn, "symbols"),
            1,
            "re-index must replace, not append"
        );
        assert_eq!(count(&conn, "symbols_fts"), 1);
        // reindex clears edges then repopulates from the shard: only the fixture edge remains
        assert_eq!(
            count(&conn, "edges"),
            1,
            "reindex replaces edges (stray cleared)"
        );
        let stray: i64 = conn
            .query_row(
                "SELECT count(*) FROM edges WHERE dst_name='STRAY'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stray, 0, "stray edge must be cleared on reindex");
        let head2: String = conn
            .query_row("SELECT head_sha FROM repos WHERE repo='widget'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(head2, "sha2");
    }

    #[test]
    fn index_one_always_rescans_including_uncommitted() {
        let base = std::env::temp_dir().join(format!("dqmcp_one_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let repo = base.join("widget");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/lib.rs"), "pub fn alpha() -> u8 { 1 }\n").unwrap();
        let git = |args: &[&str]| {
            // Hermetic: disable signing so commits succeed regardless of the
            // host's global git config (commit.gpgsign is common on Linux/macOS).
            std::process::Command::new("git")
                .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
                .arg("-C")
                .arg(&repo)
                .args(args)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@t")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@t")
                .output()
                .unwrap();
        };
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "one"]);

        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate(&conn).unwrap();

        let (repo_name, n1) = index_one(&mut conn, &repo).unwrap();
        assert_eq!(repo_name, "widget");
        assert!(n1 >= 1);

        // Uncommitted edit: HEAD is unchanged, but a re-index must pick beta up.
        std::fs::write(
            repo.join("src/lib.rs"),
            "pub fn alpha() -> u8 { 1 }\npub fn beta() {}\n",
        )
        .unwrap();
        index_one(&mut conn, &repo).unwrap();
        let beta: i64 = conn
            .query_row(
                "SELECT count(*) FROM defs WHERE name='beta' AND repo='widget'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(beta, 1, "uncommitted symbol must be indexed (no HEAD-gate)");
        // re-index replaces, not appends
        let alpha: i64 = conn
            .query_row(
                "SELECT count(*) FROM defs WHERE name='alpha' AND repo='widget'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(alpha, 1);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn lang_of_path_maps_extensions() {
        assert_eq!(lang_of_path("a/b.rs"), "rust");
        assert_eq!(lang_of_path("x.pyi"), "python");
        assert_eq!(lang_of_path("c.tsx"), "typescript");
        assert_eq!(lang_of_path("d.mjs"), "javascript");
        assert_eq!(lang_of_path("e.jsx"), "javascript");
        assert_eq!(lang_of_path("m/main.go"), "go");
        assert_eq!(lang_of_path("README.md"), "md");
        assert_eq!(lang_of_path("Makefile"), "other");
    }

    #[test]
    fn index_all_is_incremental_and_drops_missing() {
        let base = std::env::temp_dir().join(format!("dqmcp_all_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let cache = base.join("repos");
        let repo = cache.join("widget");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/lib.rs"), "pub fn alpha() -> u8 { 1 }\n").unwrap();
        let git = |args: &[&str]| {
            // Hermetic: disable signing so commits succeed regardless of the
            // host's global git config (commit.gpgsign is common on Linux/macOS).
            std::process::Command::new("git")
                .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
                .arg("-C")
                .arg(&repo)
                .args(args)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@t")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@t")
                .output()
                .unwrap();
        };
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "one"]);

        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate(&conn).unwrap();

        let s1 = index_all(&mut conn, &cache).unwrap();
        assert_eq!(s1.indexed, 1);
        assert_eq!(s1.skipped, 0);

        let s2 = index_all(&mut conn, &cache).unwrap();
        assert_eq!(s2.indexed, 0);
        assert_eq!(s2.skipped, 1);

        std::fs::remove_dir_all(&repo).unwrap();
        let s3 = index_all(&mut conn, &cache).unwrap();
        assert_eq!(s3.removed, 1);
        let n: i64 = conn
            .query_row("SELECT count(*) FROM symbols", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);

        let _ = std::fs::remove_dir_all(&base);
    }
}
