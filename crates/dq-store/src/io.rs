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
    // A stream can begin with symbols, edges or refs without a registry row.
    // Check each destination once, before this transaction first writes to it.
    let mut checked = std::collections::HashSet::new();
    for (i, line) in reader.lines().enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let rec: Record = serde_json::from_str(&line)
            .map_err(|e| format!("import: malformed JSON on line {}: {e}", i + 1))?;
        let destination = match &rec {
            Record::Source { repo, .. }
            | Record::Symbol { repo, .. }
            | Record::Edge { repo, .. }
            | Record::Def { repo, .. }
            | Record::Ref { repo, .. } => repo,
        };
        if !checked.contains(destination) {
            let owned: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sources WHERE name=?1
                   AND (kind='doc' OR origin_type='snapshot' OR meta IS NOT NULL))",
                [destination],
                |r| r.get(0),
            )?;
            if owned {
                return Err(format!(
                    "import would alter managed code or documentation: {destination}"
                )
                .into());
            }
            checked.insert(destination.clone());
        }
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
