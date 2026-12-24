//! Apply externally supplied page changes and their vector checkpoints atomically.
use crate::vectors::*;
use rusqlite::{params, Connection};
use serde::Deserialize;

#[derive(Deserialize)]
struct Cursor {
    binding: String,
    seq: i64,
}

#[derive(Deserialize)]
struct Plan {
    collection: String,
    fts: Cursor,
    previous: Option<Cursor>,
    cursor: Cursor,
    // None requests a snapshot. An empty delta still acknowledges removals.
    pages: Option<Vec<String>>,
}

fn collect_missing(
    rows: &mut rusqlite::Rows<'_>,
    model: &str,
    todo: &mut Vec<Pending>,
) -> rusqlite::Result<()> {
    while let Some(row) = rows.next()? {
        let text = doc_text(&row.get::<_, String>(2)?, &row.get::<_, String>(3)?);
        todo.push((row.get(0)?, row.get(1)?, cache_key(model, &text), text));
    }
    Ok(())
}

/// Consume page changes against the exact FTS commit observed by the reader.
/// FTS triggers already invalidate removed and replaced rows. A failed model
/// load or stale plan must leave both the vectors and their checkpoint intact.
pub fn consume(conn: &mut Connection, input: impl std::io::Read) -> Result<(), String> {
    let plans: Vec<Plan> = serde_json::from_reader(input).map_err(|e| e.to_string())?;
    if plans.is_empty() {
        return Ok(());
    }
    let report = |e| match e {
        rusqlite::Error::QueryReturnedNoRows => "stale vector plan, retry synchronization".into(),
        err => err.to_string(),
    };
    let cached = Embedder::cached().ok();
    if !apply(conn, &plans, cached.as_ref()).map_err(report)? {
        // Never hold the SQLite writer lock while loading a model.
        let model = Embedder::load()?;
        if !apply(conn, &plans, Some(&model)).map_err(report)? {
            return Err("incomplete vector batch".into());
        }
    }
    Ok(())
}

fn apply(
    conn: &mut Connection,
    plans: &[Plan],
    embedder: Option<&Embedder>,
) -> rusqlite::Result<bool> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let active = active_model(&tx)?;
    let model = active
        .as_deref()
        .map(str::to_owned)
        .unwrap_or_else(model_id);
    // All collections share the same vector space. A snapshot change must
    // re-embed the full set in the same transaction as the incoming cursors.
    let replace = embedder.is_some_and(|emb| Some(emb.fingerprint()) != active.as_deref());
    let mut todo = Vec::new();
    for plan in plans {
        let prior = plan.previous.as_ref();
        let changed = tx.execute(
            "UPDATE sources SET meta=json_set(meta,
                '$.dq_vectors',json_object('binding',?1,'seq',?4),'$.dq_vector_source',?2)
             WHERE kind='doc' AND name=?3 AND json_extract(meta,'$.dq_sync.binding')=?2
               AND json_extract(meta,'$.dq_sync.seq')=?4
               AND json_extract(meta,'$.dq_vectors.binding') IS ?5
               AND json_extract(meta,'$.dq_vectors.seq') IS ?6",
            params![
                plan.cursor.binding,
                plan.fts.binding,
                plan.collection,
                plan.fts.seq,
                prior.map(|c| &c.binding),
                prior.map(|c| c.seq)
            ],
        )?;
        if changed != 1 || plan.cursor.seq != plan.fts.seq {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        if replace {
            continue;
        }
        if let Some(pages) = &plan.pages {
            let mut page = tx.prepare_cached(
                "SELECT id,repo,signature,body FROM symbols INDEXED BY symbols_url
                 WHERE kind='doc' AND repo=?1 AND url=?2
                 AND NOT EXISTS (SELECT 1 FROM symbols_vec WHERE rowid=symbols.id)
                 UNION ALL SELECT id,repo,signature,body FROM symbols INDEXED BY symbols_url
                 WHERE kind='doc' AND repo=?1 AND url>=?3 AND url<?4
                 AND NOT EXISTS (SELECT 1 FROM symbols_vec WHERE rowid=symbols.id)",
            )?;
            for key in pages {
                collect_missing(
                    &mut page.query(params![
                        plan.collection,
                        key,
                        format!("{key}#"),
                        format!("{key}$")
                    ])?,
                    &model,
                    &mut todo,
                )?;
            }
        } else {
            let mut snapshot = tx.prepare_cached(
                "SELECT id,repo,signature,body FROM symbols INDEXED BY symbols_repo
                 WHERE kind='doc' AND repo=? AND NOT EXISTS (SELECT 1 FROM symbols_vec WHERE rowid=symbols.id)")?;
            collect_missing(&mut snapshot.query([&plan.collection])?, &model, &mut todo)?;
        }
    }
    let mut stats = SyncStats::default();
    if replace {
        stats = sync_in(&tx, &model, embedder)?;
    } else {
        fill(&tx, &todo, embedder, &mut stats)?;
    }
    if stats.missing != 0 {
        return Ok(false);
    }
    tx.commit()?;
    eprintln!(
        "dq-sql vectors: {} collections, {} cached, {} embedded",
        plans.len(),
        stats.cached,
        stats.embedded
    );
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        crate::db::migrate(&c).unwrap();
        c
    }

    fn unit(i: usize) -> Vec<f32> {
        let mut v = vec![0.0f32; DIM];
        v[i] = 1.0;
        v
    }

    fn add_doc(c: &Connection, repo: &str, sig: &str) -> i64 {
        c.execute(
            "INSERT INTO symbols(repo,path,signature,body,url,kind) VALUES(?1,'p',?2,'body','https://x/'||?2,'doc')",
            params![repo, sig],
        )
        .unwrap();
        c.last_insert_rowid()
    }

    #[test]
    fn projection_commits_vectors_with_the_cursor_or_neither() {
        let mut c = conn();
        c.execute(
            r#"INSERT INTO sources(name,kind,meta)
               VALUES('a','doc','{"dq_sync":{"binding":"fts","seq":2},"keep":42}')"#,
            [],
        )
        .unwrap();
        let first = add_doc(&c, "a", "page");
        let second = add_doc(&c, "a", "page#heading");
        add_doc(&c, "a", "page/child");
        add_doc(&c, "b", "page");
        let plans = [Plan {
            collection: "a".into(),
            previous: None,
            fts: Cursor {
                binding: "fts".into(),
                seq: 2,
            },
            cursor: Cursor {
                binding: "vec".into(),
                seq: 2,
            },
            pages: Some(vec!["https://x/page".into()]),
        }];
        let cache = |c: &Connection, title: &str, i| {
            c.execute(
                "INSERT INTO embed_cache(key, vec) VALUES (?, ?)",
                params![
                    cache_key(&model_id(), &doc_text(title, "body")),
                    to_blob(&unit(i))
                ],
            )
            .unwrap();
        };
        cache(&c, "page", 0);
        assert!(!apply(&mut c, &plans, None).unwrap());
        assert!(!has_vectors(&c, None));
        cache(&c, "page#heading", 1);
        assert!(apply(&mut c, &plans, None).unwrap());
        assert_eq!(knn(&c, &unit(0), None, 10).unwrap(), vec![first, second]);
        let metadata: (i64, i64) = c.query_row(
            "SELECT json_extract(meta,'$.dq_vectors.seq'),json_extract(meta,'$.keep') FROM sources",
            [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
        assert_eq!(metadata, (2, 42));
        assert!(apply(&mut c, &plans, None).is_err());
        c.execute(
            "UPDATE sources SET meta=json_set(json_remove(meta,'$.dq_vectors'),'$.dq_sync.seq',3)",
            [],
        )
        .unwrap();
        assert!(apply(&mut c, &plans, None).is_err());
    }
}
