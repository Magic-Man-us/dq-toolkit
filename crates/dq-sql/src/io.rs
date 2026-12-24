use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Write};

type DynErr = Box<dyn std::error::Error>;

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Record {
    #[serde(alias = "repo")]
    Source {
        version: Option<u8>,
        repo: String,
        root: Option<String>,
        kind: Option<String>,
        origin_type: Option<String>,
        content_sha: Option<String>,
        meta: Option<String>,
        git_remote: Option<String>,
        head_sha: Option<String>,
        symbol_count: i64,
        indexed_at: i64,
    },
    Edge {
        repo: String,
        src: i64,
        dst_name: String,
        dst_id: Option<i64>,
        kind: String,
    },
    Symbol {
        id: Option<i64>,
        origin: Option<String>,
        symbol_kind: Option<String>,
        container: Option<String>,
        meta: Option<String>,
        repo: String,
        path: String,
        lang: String,
        signature: String,
        body: String,
        anchor: Option<String>,
        heading_level: i64,
        url: String,
        kind: Option<String>,
        category: Option<String>,
        line: Option<i64>,
        end_line: Option<i64>,
    },
    Def {
        name: String,
        repo: String,
        path: String,
        lang: String,
        line: i64,
        end_line: i64,
        kind: String,
    },
    Ref {
        name: String,
        repo: String,
        path: String,
        line: i64,
        col: i64,
    },
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ImportStats {
    pub repos: usize,
    pub symbols: usize,
    pub defs: usize,
    pub refs: usize,
}

fn write_line(w: &mut impl Write, rec: &Record) -> Result<(), DynErr> {
    writeln!(w, "{}", serde_json::to_string(rec)?)?;
    Ok(())
}

pub fn export(conn: &Connection, mut writer: impl Write) -> Result<usize, DynErr> {
    // Keep source metadata, symbols and graph IDs in one read snapshot.
    let snapshot = conn.unchecked_transaction()?;
    let conn = &snapshot;
    let mut n = 0usize;
    {
        let mut s = conn.prepare("SELECT name, root, location, revision, record_count, indexed_at, kind, origin_type, content_sha, meta FROM sources ORDER BY name")?;
        let rows = s.query_map([], |r| {
            Ok(Record::Source {
                version: Some(2),
                kind: r.get(6)?,
                origin_type: r.get(7)?,
                content_sha: r.get(8)?,
                meta: r.get(9)?,
                repo: r.get(0)?,
                root: r.get(1)?,
                git_remote: r.get(2)?,
                head_sha: r.get(3)?,
                symbol_count: r.get(4)?,
                indexed_at: r.get(5)?,
            })
        })?;
        for rec in rows {
            write_line(&mut writer, &rec?)?;
            n += 1;
        }
    }
    {
        let mut s = conn.prepare("SELECT repo, path, lang, signature, body, anchor, heading_level, url, kind, category, line, end_line, id, origin, symbol_kind, container, meta FROM symbols ORDER BY repo, path, id")?;
        let rows = s.query_map([], |r| {
            Ok(Record::Symbol {
                id: r.get(12)?,
                origin: r.get(13)?,
                symbol_kind: r.get(14)?,
                container: r.get(15)?,
                meta: r.get(16)?,
                repo: r.get(0)?,
                path: r.get(1)?,
                lang: r.get(2)?,
                signature: r.get(3)?,
                body: r.get(4)?,
                anchor: r.get(5)?,
                heading_level: r.get(6)?,
                url: r.get(7)?,
                kind: r.get(8)?,
                category: r.get(9)?,
                line: r.get(10)?,
                end_line: r.get(11)?,
            })
        })?;
        for rec in rows {
            write_line(&mut writer, &rec?)?;
            n += 1;
        }
    }
    {
        let mut s = conn.prepare("SELECT name, repo, path, lang, line, end_line, kind FROM defs ORDER BY repo, name, path")?;
        let rows = s.query_map([], |r| {
            Ok(Record::Def {
                name: r.get(0)?,
                repo: r.get(1)?,
                path: r.get(2)?,
                lang: r.get(3)?,
                line: r.get(4)?,
                end_line: r.get(5)?,
                kind: r.get(6)?,
            })
        })?;
        for rec in rows {
            write_line(&mut writer, &rec?)?;
            n += 1;
        }
    }
    {
        let mut s =
            conn.prepare("SELECT name, repo, path, line, col FROM refs ORDER BY repo, name, path")?;
        let rows = s.query_map([], |r| {
            Ok(Record::Ref {
                name: r.get(0)?,
                repo: r.get(1)?,
                path: r.get(2)?,
                line: r.get(3)?,
                col: r.get(4)?,
            })
        })?;
        for rec in rows {
            write_line(&mut writer, &rec?)?;
            n += 1;
        }
    }
    {
        let mut s = conn.prepare(
            "SELECT repo,src,dst_name,dst_id,kind FROM edges ORDER BY repo,src,dst_name",
        )?;
        let rows = s.query_map([], |r| {
            Ok(Record::Edge {
                repo: r.get(0)?,
                src: r.get(1)?,
                dst_name: r.get(2)?,
                dst_id: r.get(3)?,
                kind: r.get(4)?,
            })
        })?;
        for edge in rows {
            write_line(&mut writer, &edge?)?;
            n += 1;
        }
    }
    writer.flush()?;
    Ok(n)
}

pub fn import(conn: &mut Connection, reader: impl BufRead) -> Result<ImportStats, DynErr> {
    let tx = conn.transaction()?;
    let mut stats = ImportStats::default();
    let mut ids = std::collections::HashMap::new();
    let mut touched = std::collections::HashSet::new();
    for (i, line) in reader.lines().enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let rec: Record = serde_json::from_str(&line)
            .map_err(|e| format!("import: malformed JSON on line {}: {e}", i + 1))?;
        match rec {
            Record::Source {
                version,
                repo,
                root,
                kind,
                origin_type,
                git_remote,
                head_sha,
                content_sha,
                meta,
                symbol_count,
                indexed_at,
            } => {
                if !matches!(version, None | Some(2)) {
                    return Err("unsupported DQ dump version".into());
                }
                let kind = kind.as_deref().unwrap_or("code");
                let origin_type = if version.is_none() {
                    Some("git")
                } else {
                    origin_type.as_deref()
                };
                let changed = tx.execute(
                    "INSERT INTO sources(name,kind,origin_type,location,root,revision,record_count,indexed_at,content_sha,meta)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
                     ON CONFLICT(name) DO UPDATE SET origin_type=excluded.origin_type,location=excluded.location,
                        root=excluded.root,revision=excluded.revision,record_count=excluded.record_count,
                        indexed_at=excluded.indexed_at,content_sha=excluded.content_sha,meta=excluded.meta
                     WHERE sources.kind=excluded.kind AND sources.root IS excluded.root",
                    params![repo,kind,origin_type,git_remote,root,head_sha,symbol_count,indexed_at,content_sha,meta])?;
                if changed == 0 {
                    return Err(format!("conflicting source {repo}").into());
                }
                stats.repos += usize::from(kind == "code");
            }
            Record::Edge {
                repo,
                src,
                dst_name,
                dst_id,
                kind,
            } => {
                // A dump's row IDs belong to its original database.
                let resolve = |id| ids.get(&id).copied().ok_or("unknown symbol ID in edge");
                let src = resolve(src)?;
                let dst = dst_id.map(resolve).transpose()?;
                tx.execute(
                    "INSERT INTO edges(repo,src,dst_name,dst_id,kind) VALUES(?,?,?,?,?)",
                    params![repo, src, dst_name, dst, kind],
                )?;
            }
            Record::Symbol {
                id,
                origin,
                symbol_kind,
                container,
                meta,
                repo,
                path,
                lang,
                signature,
                body,
                anchor,
                heading_level,
                url,
                kind,
                category,
                line,
                end_line,
            } => {
                // Older exports use the document language marker without a kind field.
                let kind = kind
                    .as_deref()
                    .unwrap_or(if lang == "doc" { "doc" } else { "code" });
                tx.execute(
                    "INSERT INTO symbols(repo,path,lang,signature,body,anchor,heading_level,url,kind,category,line,end_line,origin,symbol_kind,container,meta)
                    VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
                    params![repo,path,lang,signature,body,anchor,heading_level,url,kind,category,line,end_line,origin,symbol_kind,container,meta])?;
                if let Some(id) = id {
                    if ids.insert(id, tx.last_insert_rowid()).is_some() {
                        return Err("duplicate symbol ID in dump".into());
                    }
                }
                touched.insert((repo, kind.to_owned()));
                stats.symbols += 1;
            }
            Record::Def {
                name,
                repo,
                path,
                lang,
                line,
                end_line,
                kind,
            } => {
                tx.execute(
                    "INSERT INTO defs(name,repo,path,lang,line,end_line,kind) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                    params![name, repo, path, lang, line, end_line, kind])?;
                stats.defs += 1;
            }
            Record::Ref {
                name,
                repo,
                path,
                line,
                col,
            } => {
                tx.execute(
                    "INSERT INTO refs(name,repo,path,line,col) VALUES(?1,?2,?3,?4,?5)",
                    params![name, repo, path, line, col],
                )?;
                stats.refs += 1;
            }
        }
    }
    // Legacy dumps have doc symbols but no matching registry record.
    for (repo, kind) in touched {
        let changed = tx.execute(
            "INSERT INTO sources(name,kind,record_count)
             SELECT ?1,?2,count(*) FROM symbols WHERE repo=?1 AND kind=?2
             ON CONFLICT(name) DO UPDATE SET record_count=excluded.record_count WHERE sources.kind=excluded.kind",
             params![repo,kind])?;
        if changed == 0 {
            return Err(format!("conflicting source {repo}").into());
        }
    }
    tx.commit()?;
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
