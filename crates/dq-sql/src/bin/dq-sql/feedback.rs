use dq_sql::{
    db_path,
    query::{self, SearchHit, SearchMode},
    records::{self, Result},
    vectors,
};
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::HashMap, io::Read};

pub fn checked<T>(r: Result<T>) -> T {
    r.unwrap_or_else(|e| {
        eprintln!("dq-sql: {e}");
        std::process::exit(1)
    })
}

/// Legacy search/get must still work if the local locator catalog is unavailable.
pub fn remember<'a>(
    db: Option<&Connection>,
    rows: impl Iterator<Item = (&'a records::Handle, &'a str, &'a str)>,
) {
    let result = match db {
        Some(db) => records::register(db, rows),
        None => records::open().and_then(|db| records::register(&db, rows)),
    };
    if result.is_err() {
        eprintln!("note: local feedback storage unavailable, use URLs for retrieval");
    }
}

pub fn run(op: &str, args: &[String]) -> Result<()> {
    if args
        .iter()
        .any(|a| a != "--json" && !(op == "annotate-records" && a == "--human"))
    {
        return Err("unexpected option".into());
    }
    let mut buf = Vec::new();
    std::io::stdin().take(131073).read_to_end(&mut buf)?;
    if buf.len() > 131072 {
        return Err("request exceeds 128 KiB".into());
    }
    let conn = Connection::open_with_flags(db_path(), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    vectors::register(&conn)?;
    let index = conn.unchecked_transaction()?;
    let mut db = records::open()?;
    let value = match op {
        "scan-index" => scan(&index, &db, serde_json::from_slice(&buf)?)?,
        "resolve-records" | "get-citations" => records::read(
            &index,
            &db,
            serde_json::from_slice(&buf)?,
            op == "get-citations",
        )?,
        "annotate-records" => records::annotate(
            &index,
            &mut db,
            serde_json::from_slice(&buf)?,
            args.iter().any(|a| a == "--human"),
        )?,
        "recall-records" => records::recall(&index, &db, serde_json::from_slice(&buf)?)?,
        _ => unreachable!(),
    };
    println!("{value}");
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scan {
    queries: Vec<String>,
    mode: Option<String>,
    site: Option<String>,
    kind: Option<String>,
    task: Option<String>,
    max_bytes: Option<usize>,
}

fn scan(index: &Connection, db: &Connection, s: Scan) -> Result<Value> {
    let budget = s.max_bytes.unwrap_or(4096);
    let site = s.site.as_deref();
    let kind = s.kind.as_deref();
    if !(1024..=16384).contains(&budget)
        || !(1..=16).contains(&s.queries.len())
        || s.queries
            .iter()
            .any(|q| q.trim().is_empty() || q.chars().count() > 512)
        || kind.is_some_and(|k| !matches!(k, "doc" | "code"))
        || site.is_some_and(|x| x.trim().is_empty() || x.chars().count() > 512)
        || s.task.as_deref().is_some_and(|t| !records::slug(t))
    {
        return Err("invalid scan parameters".into());
    }
    let mode: SearchMode = s.mode.as_deref().unwrap_or("lexical").parse()?;
    let model = if query::wants_vectors(mode, kind) && vectors::has_vectors(index, site) {
        vectors::Embedder::cached().ok()
    } else {
        None
    };
    let used = if model.is_some() {
        mode
    } else {
        SearchMode::Lexical
    };
    let mut cache = HashMap::new();
    let mut hits: Vec<SearchHit> = Vec::new();
    let mut positions = Vec::new();
    for q in s.queries.iter().map(|q| q.trim()) {
        if let Some(&p) = cache.get(q) {
            positions.push(p);
            continue;
        }
        let v = model.as_ref().map(|e| e.encode_query(q)).transpose()?;
        let (rows, _) = records::search(
            index,
            v.as_deref(),
            used,
            site,
            kind,
            None,
            s.task.as_deref().map(|t| (db, t)),
            q,
            query::Output::Scan,
            1,
            0,
        )?;
        let pos = rows.into_iter().next().map(|h| {
            hits.iter()
                .position(|r| r.handle.id == h.handle.id)
                .unwrap_or_else(|| {
                    hits.push(h);
                    hits.len() - 1
                })
        });
        cache.insert(q, pos);
        positions.push(pos);
    }
    let repos = hits.iter().map(|h| h.repo.clone()).collect::<Vec<_>>();
    let mut note = query::freshness_note(index, &repos);
    if note.as_ref().is_some_and(|n| n.len() > 200) {
        note = Some("Some sources may be stale.".into());
    }
    let checks: Vec<_> = positions
        .iter()
        .map(|p| {
            if p.is_some() {
                json!({"mode":"omitted"})
            } else {
                json!({"mode":"miss"})
            }
        })
        .collect();
    let mut out = json!({"checks":checks,"results":[],"note":note,"mode":used.as_str()});
    let mut emitted = Vec::new();
    for (i, h) in hits.iter().enumerate() {
        let mut trial = out.clone();
        let slot = emitted.len();
        for (j, p) in positions.iter().enumerate() {
            if *p == Some(i) {
                trial["checks"][j] = json!({"hit":slot,"mode":used.as_str()});
            }
        }
        trial["results"].as_array_mut().unwrap().push(json!({"id":h.handle.id,"revision":h.handle.revision,"kind":h.handle.kind,"signature":h.signature,"repo":h.repo,"url":h.url}));
        if serde_json::to_vec(&trial)?.len() < budget {
            out = trial;
            emitted.push(h);
        }
    }
    for (slot, h) in emitted.iter().enumerate() {
        let preview: String = h.snippet.chars().take(160).collect();
        out["results"][slot]["preview"] = json!(preview);
        if serde_json::to_vec(&out)?.len() >= budget {
            out["results"][slot]
                .as_object_mut()
                .unwrap()
                .remove("preview");
        }
    }
    records::register(
        db,
        emitted
            .iter()
            .map(|h| (&h.handle, h.repo.as_str(), h.url.as_str())),
    )?;
    Ok(out)
}
