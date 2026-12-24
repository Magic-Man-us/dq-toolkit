use rusqlite::Connection;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::OnceLock;

const SCHEMA: &str = "
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS sources (
    name         TEXT PRIMARY KEY,
    kind         TEXT NOT NULL DEFAULT 'code' CHECK (kind IN ('doc','code')),
    origin_type  TEXT,
    location     TEXT,
    root         TEXT,
    revision     TEXT,
    content_sha  TEXT,
    record_count INTEGER NOT NULL DEFAULT 0,
    indexed_at   INTEGER NOT NULL DEFAULT 0,
    meta         TEXT CHECK (meta IS NULL OR json_valid(meta))
);

CREATE VIEW IF NOT EXISTS repos AS
    SELECT name AS repo, root, location AS git_remote, revision AS head_sha,
           record_count AS symbol_count, indexed_at FROM sources WHERE kind='code';

CREATE TABLE IF NOT EXISTS symbols (
    id INTEGER PRIMARY KEY,
    repo TEXT NOT NULL,
    path TEXT NOT NULL,
    lang TEXT NOT NULL DEFAULT 'other',
    signature TEXT NOT NULL,
    body TEXT NOT NULL,
    anchor TEXT,
    heading_level INTEGER NOT NULL DEFAULT 0,
    url TEXT NOT NULL DEFAULT '',
    kind TEXT NOT NULL DEFAULT 'code' CHECK (kind IN ('doc','code')),
    category TEXT,
    origin TEXT,
    symbol_kind TEXT,
    container TEXT,
    line INTEGER,
    end_line INTEGER,
    meta TEXT CHECK (meta IS NULL OR json_valid(meta))
);
CREATE INDEX IF NOT EXISTS symbols_repo ON symbols(repo);
CREATE INDEX IF NOT EXISTS symbols_url ON symbols(url);
CREATE INDEX IF NOT EXISTS symbols_lang ON symbols(lang);
CREATE INDEX IF NOT EXISTS symbols_kind ON symbols(kind);
CREATE INDEX IF NOT EXISTS symbols_symkind ON symbols(symbol_kind) WHERE kind='code';
CREATE INDEX IF NOT EXISTS symbols_container ON symbols(container) WHERE kind='code';

CREATE VIRTUAL TABLE IF NOT EXISTS symbols_fts USING fts5(
    signature, body, content='symbols', content_rowid='id', tokenize='porter unicode61'
);

CREATE TRIGGER IF NOT EXISTS symbols_ai AFTER INSERT ON symbols BEGIN
    INSERT INTO symbols_fts(rowid, signature, body) VALUES (new.id, new.signature, new.body);
END;
CREATE TRIGGER IF NOT EXISTS symbols_ad AFTER DELETE ON symbols BEGIN
    INSERT INTO symbols_fts(symbols_fts, rowid, signature, body) VALUES ('delete', old.id, old.signature, old.body);
END;
CREATE TRIGGER IF NOT EXISTS symbols_au AFTER UPDATE ON symbols BEGIN
    INSERT INTO symbols_fts(symbols_fts, rowid, signature, body) VALUES ('delete', old.id, old.signature, old.body);
    INSERT INTO symbols_fts(rowid, signature, body) VALUES (new.id, new.signature, new.body);
END;

-- Doc-record vectors (see vectors.rs). The width must equal vectors::DIM.
CREATE VIRTUAL TABLE IF NOT EXISTS symbols_vec USING vec0(
    repo TEXT PARTITION KEY,
    embedding float[256] distance_metric=cosine
);
CREATE TRIGGER IF NOT EXISTS symbols_vec_ad AFTER DELETE ON symbols WHEN old.kind = 'doc' BEGIN
    DELETE FROM symbols_vec WHERE rowid = old.id;
END;
CREATE TRIGGER IF NOT EXISTS symbols_vec_au AFTER UPDATE ON symbols WHEN old.kind = 'doc' BEGIN
    DELETE FROM symbols_vec WHERE rowid = old.id;
END;
-- Vectors by (model, text) key, so a rebuild that churns doc ids re-embeds nothing
-- whose text is unchanged.
CREATE TABLE IF NOT EXISTS embed_cache (
    key TEXT PRIMARY KEY,
    vec BLOB NOT NULL
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS defs (
    name TEXT NOT NULL, repo TEXT NOT NULL, path TEXT NOT NULL, lang TEXT NOT NULL DEFAULT 'other',
    line INTEGER NOT NULL, end_line INTEGER NOT NULL, kind TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS defs_name ON defs(name);
CREATE INDEX IF NOT EXISTS defs_repo ON defs(repo);

CREATE TABLE IF NOT EXISTS refs (
    name TEXT NOT NULL, repo TEXT NOT NULL, path TEXT NOT NULL,
    line INTEGER NOT NULL, col INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS refs_name ON refs(name);
CREATE INDEX IF NOT EXISTS refs_repo ON refs(repo);
CREATE INDEX IF NOT EXISTS refs_name_repo ON refs(name, repo);

CREATE TABLE IF NOT EXISTS edges (
    repo TEXT NOT NULL,
    src INTEGER NOT NULL,
    dst_name TEXT NOT NULL,
    dst_id INTEGER,
    kind TEXT NOT NULL CHECK (kind IN ('inherits','implements','imports','contains'))
);
CREATE INDEX IF NOT EXISTS edges_repo ON edges(repo);
CREATE INDEX IF NOT EXISTS edges_src ON edges(src);
CREATE INDEX IF NOT EXISTS edges_dst ON edges(dst_name);
CREATE INDEX IF NOT EXISTS edges_kind ON edges(kind);

CREATE VIEW IF NOT EXISTS v_symbols AS
    SELECT repo, path, lang, signature, url, anchor, heading_level, body FROM symbols;
CREATE VIEW IF NOT EXISTS v_defs AS
    SELECT name, repo, path, lang, line, end_line, kind FROM defs;
CREATE VIEW IF NOT EXISTS v_def_refs AS
    SELECT d.name, d.repo AS def_repo, d.path AS def_path, d.line AS def_line,
           r.repo AS ref_repo, r.path AS ref_path, r.line AS ref_line
    FROM defs d JOIN refs r ON r.name = d.name AND r.repo = d.repo;
CREATE VIEW IF NOT EXISTS v_repos AS
    SELECT repo, root, git_remote, head_sha, symbol_count,
           datetime(indexed_at, 'unixepoch') AS indexed_at FROM repos;
";

pub fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    crate::vectors::register(conn)?;
    conn.execute_batch(SCHEMA)
}

/// Per-connection runtime tuning. Schema-neutral (creates no objects), so it does
/// not affect schema classification and is applied to *every* connection `open()`
/// returns — including the fast path where the live schema already matches and
/// `migrate()` is skipped.
///   - `busy_timeout`: a reader (e.g. `search`) waits for the lock instead of
///     failing with `SQLITE_BUSY` when a writer (`index`) holds it under WAL.
///   - `synchronous=NORMAL`: safe under WAL and much faster for the bulk-insert
///     index path. `code.db` is a derived cache, so the durability tradeoff is moot.
///   - `cache_size`/`mmap_size`/`temp_store`: speed up the read-heavy query path.
pub fn tune(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "PRAGMA busy_timeout = 5000;
         PRAGMA foreign_keys = ON;
         PRAGMA synchronous = NORMAL;
         PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = -16000;
         PRAGMA mmap_size = 268435456;",
    )
}

fn schema_objects(conn: &Connection) -> rusqlite::Result<BTreeSet<(String, String)>> {
    let mut stmt = conn.prepare("SELECT name, sql FROM sqlite_master WHERE sql IS NOT NULL")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    rows.collect()
}

// The set of schema objects the current code would create. Cached: built once
// in a throwaway in-memory DB. Editing SCHEMA changes this, which is what makes
// every existing code.db check for migrations — no version number to bump.
fn expected_schema() -> &'static BTreeSet<(String, String)> {
    static EXPECTED: OnceLock<BTreeSet<(String, String)>> = OnceLock::new();
    EXPECTED.get_or_init(|| {
        let conn = Connection::open_in_memory().expect("in-memory db");
        migrate(&conn).expect("build expected schema");
        schema_objects(&conn).expect("read expected schema")
    })
}

const BASE_TABLES: [&str; 5] = ["symbols", "defs", "refs", "edges", "sources"];

/// What `open()` must do to reconcile a live DB with the expected schema.
enum Heal {
    /// Live schema already matches expected — nothing to do.
    Match,
    /// Only derived objects (FTS / index / view / trigger) drifted; recreate them
    /// in place and rebuild the FTS from `symbols`. Carries the object names to drop.
    Surgical(Vec<String>),
    Initialize,
    Incompatible,
}

/// The `DROP` statement for a live object, derived from its stored `CREATE` SQL.
fn drop_stmt(name: &str, sql: &str) -> String {
    let u = sql.trim_start().to_uppercase();
    let kw = if u.starts_with("CREATE VIEW") {
        "VIEW"
    } else if u.starts_with("CREATE TRIGGER") {
        "TRIGGER"
    } else if u.starts_with("CREATE INDEX") || u.starts_with("CREATE UNIQUE INDEX") {
        "INDEX"
    } else {
        "TABLE" // plain or virtual table
    };
    format!("DROP {kw} IF EXISTS \"{name}\";")
}

fn classify(conn: &Connection) -> rusqlite::Result<Heal> {
    let live = schema_objects(conn)?;
    if live.is_empty() {
        return Ok(Heal::Initialize);
    }
    let expected = expected_schema();
    if &live == expected {
        return Ok(Heal::Match);
    }
    let live_map: std::collections::BTreeMap<&str, &str> =
        live.iter().map(|(n, s)| (n.as_str(), s.as_str())).collect();
    let exp_map: std::collections::BTreeMap<&str, &str> = expected
        .iter()
        .map(|(n, s)| (n.as_str(), s.as_str()))
        .collect();

    // Every base table must be present with matching SQL, else stop (its data
    // is derived from expensive external sources and can't be cheaply preserved).
    for b in BASE_TABLES {
        if live_map.get(b) != exp_map.get(b) {
            return Ok(Heal::Incompatible);
        }
    }
    // Collect drifted/extra live objects to drop. A foreign *table* (not in expected)
    // means an unknown/foreign DB — leave it untouched.
    let mut to_drop = Vec::new();
    for (name, sql) in &live {
        if exp_map.get(name.as_str()) == Some(&sql.as_str()) {
            continue; // matches expected
        }
        let is_table = {
            let u = sql.trim_start().to_uppercase();
            u.starts_with("CREATE TABLE") || u.starts_with("CREATE VIRTUAL TABLE")
        };
        if is_table && !exp_map.contains_key(name.as_str()) {
            return Ok(Heal::Incompatible); // foreign table
        }
        to_drop.push(name.clone());
    }
    Ok(Heal::Surgical(to_drop))
}

/// Open a published database read-only, without migrations or file creation.
pub fn open_reader(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    crate::vectors::register(&conn)?;
    tune(&conn)?;
    Ok(conn)
}

/// Require an existing, current schema before applying an incremental update.
pub fn open_current(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    crate::vectors::register(&conn)?;
    if !matches!(classify(&conn)?, Heal::Match) {
        return Err(rusqlite::Error::InvalidQuery);
    }
    tune(&conn)?;
    Ok(conn)
}

/// Open a writable index, initializing new files and repairing only derived data.
pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // Classify the connection we actually opened, including new, empty files.
    let mut conn = Connection::open(path)?;
    crate::vectors::register(&conn)?;
    match classify(&conn)? {
        Heal::Match => {}
        Heal::Surgical(drop_names) => {
            let live = schema_objects(&conn)?;
            let sql_of: std::collections::BTreeMap<&str, &str> =
                live.iter().map(|(n, s)| (n.as_str(), s.as_str())).collect();
            for name in &drop_names {
                if let Some(sql) = sql_of.get(name.as_str()) {
                    conn.execute_batch(&drop_stmt(name, sql))?;
                }
            }
            migrate(&conn)?; // recreates dropped/missing objects with current SQL
            conn.execute_batch("INSERT INTO symbols_fts(symbols_fts) VALUES('rebuild');")?;
            // Refill doc vectors a dropped symbols_vec lost, from the cache only:
            // loading the model here would tax every command that opens the DB.
            crate::vectors::sync(&mut conn, &crate::vectors::model_id(), None)?;
            eprintln!("dq-sql: symbols_fts/derived schema healed in place — base data preserved");
        }
        Heal::Initialize => migrate(&conn)?,
        Heal::Incompatible => {
            let message = format!(
                "incompatible database at {} left untouched. \
                 Back it up and move it aside before rebuilding",
                path.display()
            );
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_SCHEMA),
                Some(message),
            ));
        }
    }
    tune(&conn)?;
    Ok(conn)
}

#[cfg(test)]
mod vec_heal_tests {
    use super::*;

    #[test]
    fn a_db_without_vector_tables_heals_surgically_and_keeps_its_data() {
        let dir = std::env::temp_dir().join(format!("dqheal_vec_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("code.db");
        {
            let c = open(&path).unwrap();
            c.execute(
                "INSERT INTO symbols(repo,path,signature,body,kind) VALUES('r','p','sig','hello','doc')",
                [],
            )
            .unwrap();
            // Shape it like a DB written before vectors existed.
            c.execute_batch(
                "DROP TRIGGER symbols_vec_ad; DROP TRIGGER symbols_vec_au;
                 DROP TABLE symbols_vec; DROP TABLE embed_cache;",
            )
            .unwrap();
        }
        let c = open(&path).unwrap();
        let n: i64 = c
            .query_row("SELECT count(*) FROM symbols", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1, "adding vector tables must not wipe base data");
        assert_eq!(&schema_objects(&c).unwrap(), expected_schema());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_vector_width_change_recreates_symbols_vec_and_refills_from_cache() {
        let dir = std::env::temp_dir().join(format!("dqheal_dim_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("code.db");
        let model = crate::vectors::model_id();
        {
            let c = open(&path).unwrap();
            c.execute(
                "INSERT INTO symbols(repo,path,signature,body,kind) VALUES('r','p','sig','hello','doc')",
                [],
            )
            .unwrap();
            let key = crate::vectors::cache_key(&model, &crate::vectors::doc_text("sig", "hello"));
            let v = vec![0.5f32; crate::vectors::DIM];
            c.execute(
                "INSERT INTO embed_cache(key, vec) VALUES (?, ?)",
                rusqlite::params![key, crate::vectors::to_blob(&v)],
            )
            .unwrap();
            c.execute_batch(
                "DROP TABLE symbols_vec;
                 CREATE VIRTUAL TABLE symbols_vec USING vec0(repo TEXT PARTITION KEY, embedding float[8] distance_metric=cosine);",
            )
            .unwrap();
        }
        let c = open(&path).unwrap();
        assert_eq!(&schema_objects(&c).unwrap(), expected_schema());
        let n: i64 = c
            .query_row("SELECT count(*) FROM symbols_vec", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1, "the healed table is refilled from embed_cache");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fts_stems_so_validate_matches_validation() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        conn.execute(
            "INSERT INTO symbols(repo,path,signature,body) VALUES('r','p','sig','model validation rules')",
            [],
        )
        .unwrap();
        let n: i64 = conn
            .query_row(
                "SELECT count(*) FROM symbols_fts WHERE symbols_fts MATCH 'validate'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "porter tokenizer should stem validation→validate");
    }

    #[test]
    fn fts_only_drift_heals_in_place_preserving_data() {
        let dir = std::env::temp_dir().join(format!("dqheal_fts_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("code.db");

        // A correctly-built DB with one row of base-table data.
        {
            let c = open(&path).unwrap();
            c.execute(
                "INSERT INTO symbols(repo,path,signature,body) VALUES('r','p','sig','hello world')",
                [],
            )
            .unwrap();
        }
        // Simulate a derived-object (FTS) schema change: drop symbols_fts and recreate it
        // with a different definition so its stored SQL no longer matches expected.
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(
                "DROP TABLE symbols_fts;
                 CREATE VIRTUAL TABLE symbols_fts USING fts5(signature, body, content='symbols', content_rowid='id', tokenize='porter');",
            )
            .unwrap();
        }

        // Reopen via open(): must heal in place (NOT wipe) — base data survives, FTS works.
        let c = open(&path).unwrap();
        let symbols: i64 = c
            .query_row("SELECT count(*) FROM symbols", [], |r| r.get(0))
            .unwrap();
        assert_eq!(symbols, 1, "base-table data must survive an FTS-only heal");
        let fts: i64 = c
            .query_row(
                "SELECT count(*) FROM symbols_fts WHERE symbols_fts MATCH 'hello'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            fts, 1,
            "symbols_fts must be rebuilt from symbols and searchable"
        );
        assert_eq!(&schema_objects(&c).unwrap(), expected_schema());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn forward_shaped_schema_objects_exist() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();

        let kind: String = conn
            .query_row(
                "SELECT type FROM sqlite_master WHERE name='repos'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kind, "view", "repos must be a view, not a table");

        let cols = |t: &str| -> Vec<String> {
            let mut s = conn
                .prepare(&format!("SELECT name FROM pragma_table_info('{t}')"))
                .unwrap();
            let r = s.query_map([], |r| r.get::<_, String>(0)).unwrap();
            r.filter_map(Result::ok).collect()
        };
        let src = cols("sources");
        for c in [
            "name",
            "kind",
            "origin_type",
            "location",
            "root",
            "revision",
            "content_sha",
            "record_count",
            "indexed_at",
            "meta",
        ] {
            assert!(src.iter().any(|x| x == c), "sources missing column {c}");
        }
        let sym = cols("symbols");
        for c in [
            "kind",
            "category",
            "origin",
            "symbol_kind",
            "container",
            "line",
            "end_line",
            "meta",
        ] {
            assert!(sym.iter().any(|x| x == c), "symbols missing column {c}");
        }
        let edge = cols("edges");
        for c in ["repo", "src", "dst_name", "dst_id", "kind"] {
            assert!(edge.iter().any(|x| x == c), "edges missing column {c}");
        }

        let au: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='trigger' AND name='symbols_au'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(au, 1, "symbols_au trigger must exist");
    }

    #[test]
    fn migrate_creates_tables_fts_and_triggers() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        let names: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT name FROM sqlite_master ORDER BY name")
                .unwrap();
            let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
            rows.filter_map(Result::ok).collect()
        };
        for expected in [
            "repos",
            "symbols",
            "symbols_fts",
            "defs",
            "refs",
            "symbols_ai",
            "symbols_ad",
        ] {
            assert!(
                names.iter().any(|n| n == expected),
                "missing {expected} in {names:?}"
            );
        }
    }

    #[test]
    fn fts_trigger_mirrors_inserts_and_deletes() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        conn.execute(
            "INSERT INTO symbols(repo,path,signature,body) VALUES('r','p','sig','hello world')",
            [],
        )
        .unwrap();
        let n: i64 = conn
            .query_row(
                "SELECT count(*) FROM symbols_fts WHERE symbols_fts MATCH 'hello'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "insert should be searchable via FTS");
        conn.execute("DELETE FROM symbols WHERE repo='r'", [])
            .unwrap();
        let n2: i64 = conn
            .query_row(
                "SELECT count(*) FROM symbols_fts WHERE symbols_fts MATCH 'hello'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n2, 0, "delete should remove from FTS");
    }

    #[test]
    fn migrate_creates_enriched_columns_and_views() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        let cols = |t: &str| -> Vec<String> {
            let mut s = conn
                .prepare(&format!("SELECT name FROM pragma_table_info('{t}')"))
                .unwrap();
            let r = s.query_map([], |r| r.get::<_, String>(0)).unwrap();
            r.filter_map(Result::ok).collect()
        };
        for c in ["lang", "anchor", "heading_level", "url"] {
            assert!(
                cols("symbols").iter().any(|x| x == c),
                "symbols missing column {c}"
            );
        }
        assert!(
            cols("defs").iter().any(|x| x == "lang"),
            "defs missing lang"
        );
        assert!(
            cols("repos").iter().any(|x| x == "indexed_at"),
            "repos missing indexed_at"
        );
        let views: Vec<String> = {
            let mut s = conn
                .prepare("SELECT name FROM sqlite_master WHERE type='view' ORDER BY name")
                .unwrap();
            let r = s.query_map([], |r| r.get::<_, String>(0)).unwrap();
            r.filter_map(Result::ok).collect()
        };
        for v in ["v_def_refs", "v_defs", "v_repos", "v_symbols"] {
            assert!(views.iter().any(|x| x == v), "missing view {v}");
        }
    }

    #[test]
    fn v_def_refs_joins_def_to_refs() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn).unwrap();
        conn.execute("INSERT INTO defs(name,repo,path,lang,line,end_line,kind) VALUES('alpha','w','lib.rs','rust',1,1,'Function')", []).unwrap();
        conn.execute(
            "INSERT INTO refs(name,repo,path,line,col) VALUES('alpha','w','main.rs',5,9)",
            [],
        )
        .unwrap();
        let (name, ref_path): (String, String) = conn
            .query_row(
                "SELECT name, ref_path FROM v_def_refs WHERE name='alpha'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(name, "alpha");
        assert_eq!(ref_path, "main.rs");
    }

    #[test]
    fn open_preserves_foreign_and_current_databases() {
        let dir = std::env::temp_dir().join(format!("dqmcp_heal_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("code.db");

        // A stale DB with a foreign schema.
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch("CREATE TABLE junk(x);").unwrap();
            c.execute("INSERT INTO junk(x) VALUES(1)", []).unwrap();
        }
        assert!(open(&path).is_err());
        let old = Connection::open(&path).unwrap();
        assert_eq!(
            old.query_row("SELECT x FROM junk", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        drop(old);
        let path = dir.join("current.db");

        // A correct DB must NOT be wiped: data survives a re-open.
        {
            let c = open(&path).unwrap();
            c.execute(
                "INSERT INTO sources(name,kind,root,revision,record_count) VALUES('keepme','code','/r','h',0)",
                [],
            )
            .unwrap();
        }
        let c2 = open(&path).unwrap();
        let n: i64 = c2
            .query_row("SELECT count(*) FROM repos WHERE repo='keepme'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(n, 1, "a current schema must be preserved, not rebuilt");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
