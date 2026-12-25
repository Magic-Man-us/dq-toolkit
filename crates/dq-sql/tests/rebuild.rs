//! Standalone JSONL refreshes must coexist with projections in one SQLite store.
use dq_sql::{db, docs::load_docsets, vectors};
use rusqlite::Connection;
use std::fs;
use std::path::PathBuf;

struct Fixture(PathBuf);

impl Fixture {
    fn new(label: &str) -> (Self, Connection) {
        let root = std::env::temp_dir().join(format!("dq-rebuild-{label}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("config")).unwrap();
        let conn = db::open(&root.join("code.db")).unwrap();
        (Self(root), conn)
    }

    fn manifest(&self, names: &[&str]) {
        let sets = names
            .iter()
            .map(|name| {
                format!("[[sets]]\nname='{name}'\ndata_dir='.'\njsonl_files=['{name}.jsonl']\n")
            })
            .collect::<String>();
        fs::write(self.0.join("config/doc_sets.toml"), sets).unwrap();
    }

    fn write(&self, name: &str, body: &str) {
        fs::write(self.0.join(format!("{name}.jsonl")),serde_json::json!({"title":name,"md_text":body,"url":format!("https://example.org/{name}")}).to_string()).unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn hits(conn: &Connection, term: &str) -> i64 {
    conn.query_row(
        "SELECT count(*) FROM symbols_fts WHERE symbols_fts MATCH ?",
        [term],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn preserve_checkpoints_vectors_replicas_and_surviving_journals() {
    let (root, mut conn) = Fixture::new("worker");
    let names = ["blog", "remote", "seed", "journal", "local"];
    root.manifest(&names);
    for name in names {
        root.write(name, "original");
    }
    load_docsets(&mut conn, &root.0).unwrap();
    let meta =
        r#"{"dq_sync":{"seq":266},"dq_vectors":{"seq":266},"dq_freshness":{"verified_at":123}}"#;
    conn.execute("UPDATE sources SET meta=? WHERE name='blog'", [meta])
        .unwrap();
    conn.execute_batch(
        "UPDATE sources SET origin_type='replica' WHERE name='remote';
        UPDATE sources SET origin_type='replica-seed' WHERE name='seed';
        INSERT INTO symbols_vec(rowid,repo,embedding) SELECT id,repo,zeroblob(1024) FROM symbols;",
    )
    .unwrap();
    fs::create_dir_all(root.0.join("sync/journal")).unwrap();
    fs::write(root.0.join("sync/journal/journal.db"), []).unwrap();
    root.manifest(&["blog", "journal", "seed", "local"]);
    root.write("blog", "stale");
    root.write("local", "newtext");
    fs::remove_file(root.0.join("journal.jsonl")).unwrap();
    assert_eq!(load_docsets(&mut conn, &root.0).unwrap(), 1);
    root.manifest(&["local"]);
    load_docsets(&mut conn, &root.0).unwrap();
    assert_eq!(hits(&conn, "stale"), 0);
    assert_eq!(hits(&conn, "original"), 4);
    assert_eq!(hits(&conn, "newtext"), 1);
    let restored: String = conn
        .query_row("SELECT meta FROM sources WHERE name='blog'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(restored, meta);
    for name in &names[..4] {
        assert!(vectors::has_vectors(&conn, Some(name)));
    }
    assert!(!vectors::has_vectors(&conn, Some("local")));
}

#[test]
fn adopt_legacy_rows_without_rewriting_then_skip_unchanged_inputs() {
    let (root, mut conn) = Fixture::new("legacy");
    root.manifest(&["one", "two"]);
    root.write("one", "alpha");
    root.write("two", "beta");
    load_docsets(&mut conn, &root.0).unwrap();
    conn.execute_batch(
        "UPDATE sources SET content_sha=NULL,indexed_at=7;
        INSERT INTO symbols_vec(rowid,repo,embedding) SELECT id,repo,zeroblob(1024) FROM symbols;",
    )
    .unwrap();
    root.write("two", "gamma");
    assert_eq!(load_docsets(&mut conn, &root.0).unwrap(), 2);
    assert_eq!(hits(&conn, "beta"), 0);
    assert_eq!(hits(&conn, "gamma"), 1);
    assert!(vectors::has_vectors(&conn, Some("one")));
    assert!(!vectors::has_vectors(&conn, Some("two")));
    let indexed: i64 = conn
        .query_row("SELECT indexed_at FROM sources WHERE name='one'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(indexed, 7);
    let changes = conn.total_changes();
    assert_eq!(load_docsets(&mut conn, &root.0).unwrap(), 2);
    assert_eq!(conn.total_changes(), changes);
    // A missing row invalidates the stamp even if the files did not change.
    conn.execute("DELETE FROM symbols WHERE repo='one'", [])
        .unwrap();
    load_docsets(&mut conn, &root.0).unwrap();
    assert_eq!(hits(&conn, "alpha"), 1);
}

#[test]
fn rollback_when_a_later_set_is_invalid_or_conflicts_with_code() {
    let (root, mut conn) = Fixture::new("atomic");
    root.manifest(&["one"]);
    root.write("one", "original");
    load_docsets(&mut conn, &root.0).unwrap();
    root.write("one", "modified");
    conn.execute(
        "INSERT INTO sources(name,kind) VALUES ('project','code')",
        [],
    )
    .unwrap();
    fs::write(root.0.join("broken.jsonl"), "{").unwrap();
    for name in ["broken", "project", "one"] {
        root.manifest(&["one", name]);
        assert!(load_docsets(&mut conn, &root.0).is_err());
        assert_eq!(hits(&conn, "original"), 1);
        assert_eq!(hits(&conn, "modified"), 0);
    }
}

#[test]
fn different_manifests_do_not_prune_each_others_sources() {
    let (first, mut conn) = Fixture::new("first");
    let (other, _db) = Fixture::new("second");
    first.manifest(&["one", "shared"]);
    first.write("one", "alpha");
    first.write("shared", "original");
    load_docsets(&mut conn, &first.0).unwrap();
    other.manifest(&["two", "shared"]);
    other.write("two", "beta");
    other.write("shared", "stale");
    load_docsets(&mut conn, &other.0).unwrap();
    assert_eq!(hits(&conn, "alpha"), 1);
    assert_eq!(hits(&conn, "original"), 1);
    assert_eq!(hits(&conn, "beta"), 1);
    assert_eq!(hits(&conn, "stale"), 0);
}

#[test]
fn managed_gaps_do_not_start_embedding_or_write_to_the_cache() {
    let (root, mut conn) = Fixture::new("managed-gaps");
    root.manifest(&["blog"]);
    root.write("blog", "original");
    load_docsets(&mut conn, &root.0).unwrap();
    conn.execute("UPDATE sources SET meta='{}' WHERE name='blog'", [])
        .unwrap();
    let before = conn.total_changes();
    dq_sql::docs::embed_rebuild(&mut conn, &root.0).unwrap();
    assert_eq!(conn.total_changes(), before);
    assert!(!vectors::has_vectors(&conn, Some("blog")));
}
