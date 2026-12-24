
use super::io::*;
use rusqlite::Connection;

fn seeded() -> Connection {
    let c = Connection::open_in_memory().unwrap();
    crate::db::migrate(&c).unwrap();
    c.execute("INSERT INTO sources(name,kind,origin_type,location,root,revision,record_count,indexed_at) VALUES('widget','code','git',NULL,'/tmp/widget','h',1,123)", []).unwrap();
    c.execute("INSERT INTO symbols(repo,path,lang,signature,body,anchor,heading_level,url) VALUES('widget','src/lib.rs','rust','alpha() -> u8','pub fn alpha() -> u8 { 1 }',NULL,2,'src/lib.rs#L1-L1')", []).unwrap();
    c.execute("INSERT INTO defs(name,repo,path,lang,line,end_line,kind) VALUES('alpha','widget','src/lib.rs','rust',1,1,'Function')", []).unwrap();
    c.execute(
        "INSERT INTO refs(name,repo,path,line,col) VALUES('alpha','widget','src/main.rs',5,9)",
        [],
    )
    .unwrap();
    c
}

#[test]
fn export_preserves_doc_identity_and_code_locations() {
    let a = seeded();
    a.execute_batch(
        "UPDATE symbols SET line=1,end_line=1;
            INSERT INTO symbols(repo,path,lang,signature,body,url,kind,category)
            VALUES('guide','p','doc','Intro','body','https://example.org/p','doc','api');",
    )
    .unwrap();
    let mut data = Vec::new();
    export(&a, &mut data).unwrap();
    let mut b = Connection::open_in_memory().unwrap();
    crate::db::migrate(&b).unwrap();
    import(&mut b, data.as_slice()).unwrap();
    let read = |db: &Connection| {
        crate::query::get(db, "https://example.org/p").unwrap()[0]
            .handle
            .id
            .clone()
    };
    assert_eq!(read(&a), read(&b));
    assert_eq!(b.query_row("SELECT count(*) FROM symbols WHERE (kind='doc' AND category='api') OR (kind='code' AND line=1 AND end_line=1)",[],|r|r.get::<_,i64>(0)).unwrap(),2);
}

#[test]
fn export_import_round_trips() {
    let a = seeded();
    let mut buf: Vec<u8> = Vec::new();
    let n = export(&a, &mut buf).unwrap();
    assert_eq!(n, 4, "1 repo + 1 symbol + 1 def + 1 ref");

    let mut b = Connection::open_in_memory().unwrap();
    crate::db::migrate(&b).unwrap();
    let stats = import(&mut b, std::io::Cursor::new(&buf)).unwrap();
    assert_eq!(
        stats,
        ImportStats {
            repos: 1,
            symbols: 1,
            defs: 1,
            refs: 1
        }
    );

    let snapshot = |c: &Connection| -> (String, String, i64) {
        let sig: String = c
            .query_row(
                "SELECT signature FROM symbols WHERE repo='widget'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let kind: String = c
            .query_row("SELECT kind FROM defs WHERE name='alpha'", [], |r| r.get(0))
            .unwrap();
        let refs: i64 = c
            .query_row("SELECT count(*) FROM refs WHERE name='alpha'", [], |r| {
                r.get(0)
            })
            .unwrap();
        (sig, kind, refs)
    };
    assert_eq!(
        snapshot(&a),
        snapshot(&b),
        "round-trip must reproduce the data"
    );

    let fts: i64 = b
        .query_row(
            "SELECT count(*) FROM symbols_fts WHERE symbols_fts MATCH 'alpha'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(fts, 1, "imported symbols must be FTS-searchable");
}

#[test]
fn import_rolls_back_on_malformed_line() {
    let mut b = Connection::open_in_memory().unwrap();
    crate::db::migrate(&b).unwrap();
    let data = "{\"type\":\"def\",\"name\":\"a\",\"repo\":\"w\",\"path\":\"p\",\"lang\":\"rust\",\"line\":1,\"end_line\":1,\"kind\":\"Function\"}\nNOT JSON\n";
    let err = import(&mut b, std::io::Cursor::new(data.as_bytes())).unwrap_err();
    assert!(
        err.to_string().contains("line 2"),
        "error must name the bad line: {err}"
    );
    let n: i64 = b
        .query_row("SELECT count(*) FROM defs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 0, "a malformed line must roll back the whole import");
}
