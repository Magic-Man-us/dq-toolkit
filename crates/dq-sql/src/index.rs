use dq_scan::shard::Shard;
mod snapshots;
use rusqlite::{params, Connection, OptionalExtension};
pub use snapshots::publish_snapshots;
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

fn failure(err: impl std::fmt::Display) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
        Some(err.to_string()),
    )
}

#[derive(Debug, PartialEq)]
struct State {
    root: Option<String>,
    revision: Option<String>,
    origin: Option<String>,
    local: bool,
    cursor: Option<String>,
    count: usize,
}

fn state(conn: &Connection, repo: &str) -> rusqlite::Result<Option<State>> {
    conn.query_row(
        "SELECT kind, root, revision, json_extract(meta,'$.dq_code'), record_count,
                origin_type, location IS NULL FROM sources WHERE name=?",
        [repo],
        |r| {
            if r.get::<_, String>(0)? != "code" {
                return Err(failure(format!(
                    "repo name already belongs to a doc source: {repo}"
                )));
            }
            Ok(State {
                root: r.get(1)?,
                revision: r.get(2)?,
                cursor: r.get(3)?,
                count: r.get::<_, i64>(4)? as usize,
                origin: r.get(5)?,
                local: r.get(6)?,
            })
        },
    )
    .optional()
}

#[derive(serde::Deserialize)]
struct Delta {
    snapshot: bool,
    cursor: serde_json::Value,
    upserts: std::collections::BTreeMap<String, String>,
    removes: Vec<String>,
}

fn project(
    conn: &Connection,
    root: &Path,
    cursor: Option<&str>,
    mut command: std::process::Command,
) -> rusqlite::Result<Delta> {
    use std::process::Stdio;
    let files = dq_scan::source_inventory(root).map_err(failure)?;
    let files = files
        .iter()
        .map(|file| file.strip_prefix(root).unwrap())
        .collect::<Vec<_>>();
    let database = conn
        .path()
        .filter(|p| !p.is_empty())
        .ok_or_else(|| failure("code projection requires an on-disk database"))?;
    let request = serde_json::json!({
        "database": database,
        "root": root,
        "files": files,
        "cursor": cursor.map(serde_json::from_str::<serde_json::Value>).transpose().map_err(failure)?,
    });
    let mut worker = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(failure)?;
    let sent = serde_json::to_writer(worker.stdin.take().unwrap(), &request);
    let out = worker.wait_with_output().map_err(failure)?;
    if !out.status.success() {
        return Err(failure(format!("code projection failed: {}", out.status)));
    }
    sent.map_err(failure)?;
    let delta: Delta = serde_json::from_slice(&out.stdout).map_err(failure)?;
    let expected = files.into_iter().collect::<std::collections::BTreeSet<_>>();
    if (!delta.snapshot && cursor.is_none())
        || delta
            .cursor
            .get("binding")
            .and_then(|b| b.as_str())
            .is_none()
        || delta.cursor.get("seq").and_then(|s| s.as_u64()).is_none()
        || delta
            .upserts
            .keys()
            .any(|file| !expected.contains(Path::new(file)))
        || delta
            .removes
            .iter()
            .any(|file| expected.contains(Path::new(file)))
        || (delta.snapshot && delta.upserts.len() != expected.len())
    {
        return Err(failure("incomplete or inconsistent code projection"));
    }
    Ok(delta)
}

#[derive(Clone, Copy)]
enum Revision<'a> {
    Git(&'a str),
    Snapshot(&'a str),
}

fn refresh(
    conn: &mut Connection,
    root: &Path,
    repo: &str,
    revision: Revision<'_>,
    before: Option<&State>,
) -> rusqlite::Result<usize> {
    // The snapshot publisher stages the database without its projection journals.
    let previous = match revision {
        Revision::Snapshot(_) => None,
        Revision::Git(_) => before
            .filter(|s| s.root.as_deref().map(Path::new) == Some(root))
            .and_then(|s| s.cursor.as_deref()),
    };
    let Some(worker) = dq_engine::worker::command("dq_sync.code").map_err(failure)? else {
        if before.is_some_and(|old| old.cursor.is_some()) && matches!(revision, Revision::Git(_)) {
            return Err(failure(
                "this source requires its configured DQ_SYNC_ROOT worker",
            ));
        }
        let files = dq_scan::read_sources(root).map_err(failure)?;
        let shard = dq_scan::index_sources(root, &files).map_err(failure)?;
        return publish(conn, repo, revision, &shard, before, None, None);
    };
    let delta = project(conn, root, previous, worker)?;
    if !delta.snapshot && delta.upserts.is_empty() && delta.removes.is_empty() {
        if let (Revision::Git(head), Some(old)) = (revision, before) {
            if old.revision.as_deref() == Some(head)
                && old.root.as_deref().map(Path::new) == Some(root)
                && old.cursor.as_deref() == Some(delta.cursor.to_string().as_str())
            {
                return Ok(old.count);
            }
        }
    }
    let shard = dq_scan::index_sources(root, &delta.upserts).map_err(failure)?;
    let touched = (!delta.snapshot).then(|| {
        let mut paths = delta.removes;
        paths.extend(delta.upserts.into_keys());
        serde_json::json!(paths).to_string()
    });
    publish(
        conn,
        repo,
        revision,
        &shard,
        before,
        touched.as_deref(),
        Some(&delta.cursor.to_string()),
    )
}

#[cfg(test)]
fn index_shard(
    conn: &mut Connection,
    repo: &str,
    head: &str,
    shard: &Shard,
) -> rusqlite::Result<()> {
    let before = state(conn, repo)?;
    publish(
        conn,
        repo,
        Revision::Git(head),
        shard,
        before.as_ref(),
        None,
        None,
    )
    .map(|_| ())
}

fn delete_code(
    tx: &rusqlite::Transaction<'_>,
    repo: &str,
    paths: Option<&str>,
) -> rusqlite::Result<()> {
    // Work in sets: one pass per table, including reference-only files. A NULL
    // list denotes a complete bootstrap or a replacement after history expiry.
    tx.execute(
        "DELETE FROM edges WHERE repo=?1 AND (?2 IS NULL OR src IN
            (SELECT id FROM symbols WHERE repo=?1 AND kind='code' AND path IN (SELECT value FROM json_each(?2))))",
        params![repo, paths],
    )?;
    for table in ["defs", "refs", "symbols"] {
        let guard = if table == "symbols" {
            "AND kind='code'"
        } else {
            ""
        };
        tx.execute(&format!("DELETE FROM {table} WHERE repo=?1 {guard} AND (?2 IS NULL OR path IN (SELECT value FROM json_each(?2)))"),params![repo,paths])?;
    }
    Ok(())
}

fn publish(
    conn: &mut Connection,
    repo: &str,
    revision: Revision<'_>,
    shard: &Shard,
    before: Option<&State>,
    paths: Option<&str>,
    cursor: Option<&str>,
) -> rusqlite::Result<usize> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if state(&tx, repo)?.as_ref() != before {
        return Err(failure("code source changed during publication"));
    }
    if tx
        .prepare("SELECT 1 FROM symbols WHERE repo=? AND kind='doc'")?
        .exists([repo])?
    {
        return Err(failure("source name already belongs to documentation"));
    }
    delete_code(&tx, repo, paths)?;
    let mut count = 0;

    {
        let mut s = tx.prepare(
            "INSERT INTO symbols(repo, path, lang, signature, body, anchor, heading_level, url,
                                 kind, symbol_kind, container, line, end_line, meta)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'code', ?9, ?10, ?11, ?12, json_set(coalesce(?13,'{}'),'$.dq_name',?14))",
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
                m.map(|m| m.name.as_str()),
            ])?;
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
        // Include unchanged files when resolving edges after a partial update.
        let mut symbols = dq_store::symbols::Symbols::default();
        let mut names = tx.prepare(
            "SELECT id,json_extract(meta,'$.dq_name'),path FROM symbols WHERE repo=? AND kind='code'"
        )?;
        let mut rows = names.query([repo])?;
        while let Some(row) = rows.next()? {
            count += 1;
            if let Some(name) = row.get::<_, Option<String>>(1)? {
                symbols.add(&row.get::<_, String>(2)?, &name, row.get(0)?);
            }
        }
        if paths.is_some() {
            let mut existing = tx.prepare(
                "SELECT e.rowid,e.dst_name,e.dst_id,s.path,e.kind
                 FROM edges e JOIN symbols s ON s.id=e.src WHERE e.repo=?",
            )?;
            let mut update = tx.prepare("UPDATE edges SET dst_id=? WHERE rowid=?")?;
            let mut rows = existing.query([repo])?;
            while let Some(row) = rows.next()? {
                let dst = symbols.destination(
                    &row.get::<_, String>(3)?,
                    &row.get::<_, String>(1)?,
                    &row.get::<_, String>(4)?,
                );
                if dst != row.get::<_, Option<i64>>(2)? {
                    update.execute(params![dst, row.get::<_, i64>(0)?])?;
                }
            }
        }
        let mut g = tx.prepare(
            "INSERT INTO edges(repo, src, dst_name, dst_id, kind) VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        for edge in &shard.edges {
            let Some(src) = symbols.local(&edge.path, &edge.src_name) else {
                continue;
            };
            let dst = symbols.destination(&edge.path, &edge.dst_name, &edge.kind);
            g.execute(params![repo, src, edge.dst_name, dst, edge.kind])?;
        }
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (origin, head_sha) = match revision {
        Revision::Git(head) => ("git", head),
        Revision::Snapshot(head) => ("snapshot", head),
    };
    tx.execute(
        "INSERT INTO sources(name, kind, origin_type, location, root, revision, record_count, indexed_at, meta)
         VALUES (?1, 'code', ?8, ?2, ?3, ?4, ?5, ?6, json_object('dq_code',json(?7)))
         ON CONFLICT(name) DO UPDATE SET kind='code', origin_type=excluded.origin_type, location=excluded.location,
            root=excluded.root, revision=excluded.revision,
            record_count=excluded.record_count, indexed_at=excluded.indexed_at,
            meta=json_set(CASE WHEN sources.root IS NOT excluded.root OR sources.revision IS NOT excluded.revision
                THEN json_remove(coalesce(sources.meta,'{}'),'$.dq_freshness')
                ELSE coalesce(sources.meta,'{}') END,'$.dq_code',json(?7))",
        params![repo, shard.git_remote, shard.root.display().to_string(), head_sha, count as i64, now, cursor, origin],
    )?;
    tx.commit()?;
    Ok(count)
}

fn lower_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn snapshot_parent(root: &Path) -> Option<&Path> {
    let digest = root.parent()?;
    let trees = digest.parent()?;
    (trees.file_name()? == "trees" && lower_hex(digest.file_name()?.to_str()?, 64)).then_some(trees)
}

fn snapshot_name<'a>(trees: &Path, root: &'a Path) -> rusqlite::Result<&'a str> {
    let repo = root
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or_else(|| failure("invalid snapshot name"))?;
    let digest = root
        .parent()
        .and_then(Path::file_name)
        .ok_or_else(|| failure("invalid snapshot digest"))?;
    if !trees.is_absolute()
        || !trees.is_dir()
        || snapshot_parent(root) != Some(trees)
        || trees.canonicalize().map_err(failure)?.as_os_str() != trees.as_os_str()
        || trees.join(digest).join(repo).as_os_str() != root.as_os_str()
    {
        return Err(failure(
            "expected a real DQ_SNAPSHOT_ROOT/<64 lowercase hex>/<repo> directory",
        ));
    }
    // An evicted tree can still be retired or replaced. Never follow a substituted link.
    for path in [trees.join(digest).as_path(), root] {
        match path.symlink_metadata() {
            Ok(meta) if meta.is_dir() => (),
            Ok(_) => return Err(failure("snapshot path is not a real directory")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(repo),
            Err(e) => return Err(failure(e)),
        }
    }
    if root.join(".git").try_exists().map_err(failure)? {
        return Err(failure("cannot use a Git checkout as a snapshot"));
    }
    Ok(repo)
}

impl State {
    fn managed(&self) -> bool {
        self.origin.as_deref() == Some("snapshot")
            || self
                .root
                .as_deref()
                .and_then(|r| snapshot_parent(Path::new(r)))
                .is_some()
    }

    fn check_snapshot(&self, trees: &Path, repo: &str) -> rusqlite::Result<()> {
        // The original gateway used --repo for tracked-file snapshots.
        let legacy = self.origin.as_deref() == Some("git")
            && self.revision.as_deref() == Some("")
            && self.cursor.is_some();
        let old = self
            .root
            .as_deref()
            .ok_or_else(|| failure("source has no root"))?;
        if !self.local
            || (!legacy && self.origin.as_deref() != Some("snapshot"))
            || snapshot_name(trees, Path::new(old))? != repo
        {
            return Err(failure(format!("not a managed snapshot: {repo}")));
        }
        Ok(())
    }
}

/// Scan an immutable tree under the configured snapshot root at a known revision.
pub fn index_snapshot(
    conn: &mut Connection,
    trees: &Path,
    root: &Path,
    revision: &str,
) -> rusqlite::Result<usize> {
    if !lower_hex(revision, 40) {
        return Err(failure("expected a 40-character lowercase hex revision"));
    }
    let repo = snapshot_name(trees, root)?;
    if !root.is_dir() {
        return Err(failure("new snapshot directory missing"));
    }
    let before = state(conn, repo)?;
    if let Some(old) = &before {
        old.check_snapshot(trees, repo)?;
    }
    refresh(
        conn,
        root,
        repo,
        Revision::Snapshot(revision),
        before.as_ref(),
    )
}

/// Retire only the exact published tree, including its graph rows.
pub fn retire_snapshot(conn: &mut Connection, trees: &Path, root: &Path) -> rusqlite::Result<()> {
    let repo = snapshot_name(trees, root)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let old = state(&tx, repo)?.ok_or_else(|| failure("snapshot not found"))?;
    old.check_snapshot(trees, repo)?;
    if tx.execute(
        "DELETE FROM sources WHERE name=? AND kind='code' AND root=?",
        params![repo, root.to_str()],
    )? != 1
    {
        return Err(failure("snapshot root changed"));
    }
    delete_code(&tx, repo, None)?;
    tx.commit()
}

/// Working trees can change without a commit. Recheck fingerprints on every call.
/// An empty revision marks a working tree that the clone cache cannot replace.
/// Returns (repo_name, symbol_count).
pub fn index_one(conn: &mut Connection, dir: &Path) -> rusqlite::Result<(String, usize)> {
    let root = dir.canonicalize().map_err(failure)?;
    if !root.is_dir() {
        return Err(failure("expected a working tree directory"));
    }
    let repo = dq_scan::repo_name_of(&root);
    let before = state(conn, &repo)?;
    if snapshot_parent(&root).is_some() || before.as_ref().is_some_and(State::managed) {
        return Err(failure("use --snapshot to manage a snapshot source"));
    }
    if let Some(old) = &before {
        if old.root.as_deref().map(Path::new) != Some(root.as_path()) {
            return Err(failure(format!("working tree name already in use: {repo}")));
        }
    }
    let n = refresh(conn, &root, &repo, Revision::Git(""), before.as_ref())?;
    Ok((repo, n))
}

/// Rescan one managed clone at its current committed revision.
pub fn index_cached_repo(conn: &mut Connection, dir: &Path) -> rusqlite::Result<usize> {
    cached_repo(conn, &dq_engine::paths::repo_cache_dir(), dir)
}

fn cached_repo(conn: &mut Connection, cache: &Path, dir: &Path) -> rusqlite::Result<usize> {
    let git = dir.join(".git");
    if !dir.is_absolute()
        || dir.parent() != Some(cache)
        || dir.canonicalize().map_err(failure)?.as_os_str() != dir.as_os_str()
        || snapshot_parent(dir).is_some()
        || !git.try_exists().map_err(failure)?
        || git.is_symlink()
    {
        return Err(failure(
            "expected a direct Git checkout in the DQ clone cache",
        ));
    }
    let repo = dq_scan::repo_name_of(dir);
    let before = state(conn, &repo)?;
    if let Some(old) = &before {
        if old.managed()
            || old.revision.as_deref().is_none_or(str::is_empty)
            || old.root.as_deref().map(Path::new) != Some(dir)
        {
            return Err(failure(format!(
                "source does not belong to this cached clone: {repo}"
            )));
        }
    }
    let head = git_head(dir).ok_or_else(|| failure("cached repository has no HEAD"))?;
    refresh(conn, dir, &repo, Revision::Git(&head), before.as_ref())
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
    let entries = match std::fs::read_dir(cache_root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(stats),
        Err(e) => return Err(failure(e)),
    };
    let cache_root = cache_root.canonicalize().map_err(failure)?;
    for item in entries {
        let entry = item.map_err(failure)?;
        if !entry.file_type().map_err(failure)?.is_dir()
            || !entry.path().join(".git").try_exists().map_err(failure)?
        {
            continue;
        }
        let path = cache_root.join(entry.file_name());
        if snapshot_parent(&path).is_some() {
            stats.skipped += 1;
            continue;
        }
        on_disk.insert(dq_scan::repo_name_of(&path), path);
    }

    for (repo, dir) in &on_disk {
        let before = state(conn, repo)?;
        let head = git_head(dir).unwrap_or_default();
        if before.as_ref().is_some_and(|old| {
            old.managed()
                || old.root.as_deref().map(Path::new) != Some(dir)
                || (!head.is_empty() && old.revision.as_deref() == Some(&head))
        }) {
            stats.skipped += 1;
            continue;
        }
        refresh(conn, dir, repo, Revision::Git(&head), before.as_ref())?;
        stats.indexed += 1;
    }
    // Journal-backed installations retire sources via explicit operations.
    if std::env::var_os("DQ_SYNC_ROOT").is_some() {
        return Ok(stats);
    }
    // Only a committed cache clone in this exact root can be pruned.
    // A working tree has an empty revision even when it lives in this directory.
    let tx = conn.transaction()?;
    let known = {
        let mut stmt =
            tx.prepare("SELECT name, root FROM sources WHERE kind='code' AND origin_type='git' AND revision != '' AND root IS NOT NULL AND json_extract(meta,'$.dq_code') IS NULL")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (repo, root) in known {
        let path = Path::new(&root);
        if path.parent() != Some(&cache_root)
            || on_disk.contains_key(&repo)
            || path.try_exists().map_err(failure)?
        {
            continue;
        }
        tx.execute("DELETE FROM symbols WHERE repo=?1 AND kind='code'", [&repo])?;
        for table in ["defs", "refs", "edges"] {
            tx.execute(&format!("DELETE FROM {table} WHERE repo=?1"), [&repo])?;
        }
        tx.execute("DELETE FROM sources WHERE name=?1 AND kind='code'", [&repo])?;
        stats.removed += 1;
    }
    tx.commit()?;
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
                path: "src/lib.rs".into(),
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
