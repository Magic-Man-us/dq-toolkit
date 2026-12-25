//! Dense vectors for doc records: sqlite-vec storage, model2vec embedding, and KNN.
//!
//! Vectors live in the `symbols_vec` vec0 table keyed by `symbols.id`, partitioned by
//! `repo` so a `--site` filter narrows the KNN the same way it narrows BM25. Replaced
//! collections can change doc row IDs, so `embed_cache`
//! keeps each vector under a key derived from the model id and the embedded text, and a
//! sync only runs the model for text it has not seen. Only `kind='doc'` rows are
//! embedded: code symbols already have exact `def`/`refs`/`grep` lookups.

use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, c_int};

// Text uses hex keys. A reserved key avoids adding a table that older DQ
// binaries would treat as foreign.
const ACTIVE_MODEL: &str = "@active-model-v1";

pub fn active_model(conn: &Connection) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT CAST(vec AS TEXT) FROM embed_cache WHERE key=?",
        [ACTIVE_MODEL],
        |r| r.get(0),
    )
    .optional()
}

/// The default embedding model: a static (lookup-table) model, so loading it is a
/// file read and encoding a query is well under a millisecond.
pub const DEFAULT_MODEL: &str = "minishlab/potion-base-8M";
/// Output width of [`DEFAULT_MODEL`]. Must equal the `float[N]` in `db::SCHEMA`.
pub const DIM: usize = 256;
/// Characters of a record's body that go into its embedding, after the signature.
const BODY_CHARS: usize = 1500;

type Init = unsafe extern "C" fn(
    *mut rusqlite::ffi::sqlite3,
    *mut *mut c_char,
    *const rusqlite::ffi::sqlite3_api_routines,
) -> c_int;

/// Register sqlite-vec (`vec0`, `vec_*` functions) on one connection. Idempotent, and
/// required on every connection that touches `symbols`: the delete trigger writes to
/// `symbols_vec`.
pub fn register(conn: &Connection) -> rusqlite::Result<()> {
    // SAFETY: the crate exports the extension entry point with a zero-argument
    // signature; its real ABI is SQLite's `xEntryPoint(db, pzErrMsg, pApi)`. It is
    // compiled with SQLITE_CORE against the bundled SQLite, so `pApi` is unused, and
    // `conn.handle()` is a live connection for the duration of the call.
    let rc = unsafe {
        let init =
            std::mem::transmute::<*const (), Init>(sqlite_vec::sqlite3_vec_init as *const ());
        init(conn.handle(), std::ptr::null_mut(), std::ptr::null())
    };
    if rc == rusqlite::ffi::SQLITE_OK {
        Ok(())
    } else {
        Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rc),
            Some("sqlite-vec failed to initialize".into()),
        ))
    }
}

/// The model to embed with: `$DQ_EMBED_MODEL` (a Hugging Face repo id or a local
/// model directory), else [`DEFAULT_MODEL`].
pub fn model_id() -> String {
    std::env::var("DQ_EMBED_MODEL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_MODEL.to_string())
}

pub use crate::embedding::Embedder;

/// The text a doc record is embedded from: its signature (title/heading), then the
/// start of its body.
pub fn doc_text(signature: &str, body: &str) -> String {
    let cut = body
        .char_indices()
        .nth(BODY_CHARS)
        .map_or(body.len(), |(i, _)| i);
    format!("{signature}\n{}", &body[..cut])
}

/// `embed_cache` key for `text` under `model`: 64-bit FNV-1a over both plus the text's
/// byte length. A false hit needs a 64-bit collision between two texts of equal length
/// under one model, which is negligible at doc-corpus sizes.
pub fn cache_key(model: &str, text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in model.bytes().chain([0u8]).chain(text.bytes()) {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}-{}", text.len())
}

pub fn to_blob(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|f| f.to_le_bytes()).collect()
}

/// Outcome of [`sync`].
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SyncStats {
    /// Doc rows that already had a vector.
    pub present: usize,
    /// Rows whose vector came from `embed_cache`.
    pub cached: usize,
    /// Rows the model embedded.
    pub embedded: usize,
    /// Rows left without a vector (no embedder and no cache entry).
    pub missing: usize,
}

/// Give every doc row a vector. Rows that already have one are left alone; the rest are
/// filled from `embed_cache`, and with an `embedder` the cache misses are encoded and
/// cached. Without one (the schema healer's path) misses stay missing. With an embedder
/// the pass also prunes cache entries no current doc row uses.
pub fn sync(
    conn: &mut Connection,
    model: &str,
    embedder: Option<&Embedder>,
) -> rusqlite::Result<SyncStats> {
    let tx = conn.transaction()?;
    let stats = sync_in(&tx, model, embedder)?;
    tx.commit()?;
    Ok(stats)
}

/// Refresh the vector set inside the same transaction as a caller's checkpoint.
pub fn sync_in(
    tx: &rusqlite::Transaction<'_>,
    model: &str,
    embedder: Option<&Embedder>,
) -> rusqlite::Result<SyncStats> {
    sync_excluding(tx, model, embedder, &HashSet::new())
}

/// Preserve externally managed vectors during a standalone JSONL refresh.
/// A change of vector space requires the worker to advance its checkpoints.
pub fn sync_excluding(
    tx: &rusqlite::Transaction<'_>,
    model: &str,
    embedder: Option<&Embedder>,
    protected: &HashSet<String>,
) -> rusqlite::Result<SyncStats> {
    let previous = active_model(tx)?;
    let model = match embedder {
        Some(emb) => {
            let fingerprint = emb.fingerprint();
            if previous.as_deref() != Some(fingerprint) {
                if !protected.is_empty() {
                    return Err(rusqlite::Error::ToSqlConversionFailure(
                        "model change requires a managed vector refresh".into(),
                    ));
                }
                tx.execute("DELETE FROM symbols_vec", [])?;
                tx.execute(
                    "INSERT OR REPLACE INTO embed_cache(key, vec) VALUES(?,?)",
                    params![ACTIVE_MODEL, fingerprint.as_bytes()],
                )?;
            }
            fingerprint
        }
        None => previous.as_deref().unwrap_or(model),
    };
    let have: HashSet<i64> = {
        let mut s = tx.prepare("SELECT rowid FROM symbols_vec")?;
        let rows = s.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    // Bound pending text and vector buffers during a large import.
    const BATCH_SIZE: usize = 512;
    let mut todo: Vec<Pending> = Vec::new();
    let mut live_keys: HashSet<String> = HashSet::new();
    let mut stats = SyncStats::default();
    {
        let mut s = tx.prepare("SELECT id, repo, signature, body FROM symbols WHERE kind='doc'")?;
        let mut rows = s.query([])?;
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            let text = doc_text(&r.get::<_, String>(2)?, &r.get::<_, String>(3)?);
            let key = cache_key(model, &text);
            if embedder.is_some() {
                live_keys.insert(key.clone());
            }
            // Include managed cache keys in the live set but never fill
            // holes that belong to an in-progress projection.
            let repo: String = r.get(1)?;
            if protected.contains(&repo) {
                continue;
            }
            if have.contains(&id) {
                stats.present += 1;
            } else {
                todo.push((id, repo, key, text));
                if todo.len() == BATCH_SIZE {
                    fill(tx, &todo, embedder, &mut stats)?;
                    todo.clear();
                }
            }
        }
    }
    fill(tx, &todo, embedder, &mut stats)?;
    if embedder.is_some() {
        let stale: Vec<String> = {
            let mut s = tx.prepare("SELECT key FROM embed_cache")?;
            let rows = s.query_map([], |r| r.get::<_, String>(0))?;
            rows.filter_map(Result::ok)
                .filter(|k| k != ACTIVE_MODEL && !live_keys.contains(k))
                .collect()
        };
        let mut del = tx.prepare("DELETE FROM embed_cache WHERE key = ?")?;
        for k in &stale {
            del.execute([k])?;
        }
    }
    Ok(stats)
}

/// True when doc vectors are stored — under `site` when given — so callers can skip
/// loading the model when there is nothing to search. Probes one doc row through the
/// `symbols` indexes, then its vector by rowid: a `repo = ?` scan on vec0 itself has no
/// index and costs tens of milliseconds. A sync embeds every doc row it can, so one
/// row stands for its set.
pub fn has_vectors(conn: &Connection, site: Option<&str>) -> bool {
    let id: rusqlite::Result<i64> = match site {
        Some(s) => conn.query_row(
            "SELECT id FROM symbols WHERE repo = ? AND kind = 'doc' LIMIT 1",
            [s],
            |r| r.get(0),
        ),
        None => conn.query_row(
            "SELECT id FROM symbols WHERE kind = 'doc' LIMIT 1",
            [],
            |r| r.get(0),
        ),
    };
    id.is_ok_and(|id| {
        conn.query_row(
            "SELECT 1 FROM symbols_vec WHERE rowid = ?",
            [id],
            |_| Ok(()),
        )
        .is_ok()
    })
}

/// The `k` doc rows nearest `query` by cosine distance, nearest first, restricted to
/// `site`'s partition when given.
pub fn knn(
    conn: &Connection,
    query: &[f32],
    site: Option<&str>,
    k: usize,
) -> rusqlite::Result<Vec<i64>> {
    knn_filtered(conn, query, site, None, k)
}

/// Restrict eligible row IDs inside vec0 before selecting nearest neighbors.
pub fn knn_filtered(
    conn: &Connection,
    query: &[f32],
    site: Option<&str>,
    category: Option<&str>,
    k: usize,
) -> rusqlite::Result<Vec<i64>> {
    let mut sql = String::from("SELECT rowid FROM symbols_vec WHERE embedding MATCH ?1 AND k=?2");
    let blob = to_blob(query);
    let k = k.clamp(1, 4096) as i64;
    let mut args: Vec<&dyn rusqlite::ToSql> = vec![&blob, &k];
    if site.is_some() {
        sql.push_str(" AND repo=?");
        args.push(&site);
    }
    if category.is_some() {
        sql.push_str(" AND rowid IN (SELECT id FROM symbols WHERE kind='doc' AND category=?)");
        args.push(&category);
    }
    sql.push_str(" ORDER BY distance");
    let mut st = conn.prepare(&sql)?;
    let ids = st.query_map(args.as_slice(), |r| r.get(0))?;
    ids.collect()
}

/// A missing document vector with its row ID, partition, cache key and input.
pub type Pending = (i64, String, String, String);

/// Fill a batch of missing vectors, reusing cached results for repeated text.
pub fn fill(
    tx: &rusqlite::Transaction<'_>,
    todo: &[Pending],
    embedder: Option<&Embedder>,
    stats: &mut SyncStats,
) -> rusqlite::Result<()> {
    let mut vecs: HashMap<String, Vec<u8>> = HashMap::new();
    {
        let mut s = tx.prepare("SELECT vec FROM embed_cache WHERE key = ?")?;
        for (_, _, key, _) in todo {
            if vecs.contains_key(key) {
                continue;
            }
            match s.query_row([key], |r| r.get::<_, Vec<u8>>(0)) {
                Ok(v) if v.len() == DIM * 4 => {
                    vecs.insert(key.clone(), v);
                }
                Ok(_) | Err(rusqlite::Error::QueryReturnedNoRows) => {}
                Err(e) => return Err(e),
            }
        }
    }
    let cached_keys: HashSet<String> = vecs.keys().cloned().collect();
    if let Some(emb) = embedder {
        let mut put = tx.prepare("INSERT OR REPLACE INTO embed_cache(key, vec) VALUES (?, ?)")?;
        for (_, _, key, text) in todo {
            if vecs.contains_key(key) {
                continue;
            }
            let v = emb
                .encode_query(text)
                .map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.into()))?;
            let blob = to_blob(&v);
            put.execute(params![key, blob])?;
            vecs.insert(key.clone(), blob);
        }
    }
    {
        let mut ins =
            tx.prepare("INSERT INTO symbols_vec(rowid, repo, embedding) VALUES (?, ?, ?)")?;
        for (id, repo, key, _) in todo {
            match vecs.get(key) {
                Some(blob) => {
                    ins.execute(params![id, repo, blob])?;
                    if cached_keys.contains(key) {
                        stats.cached += 1;
                    } else {
                        stats.embedded += 1;
                    }
                }
                None => stats.missing += 1,
            }
        }
    }
    Ok(())
}

/// Page ordered (symbol ID, URL) rows. The closest row owns a repeated URL.
pub fn distinct_page(
    rows: &mut rusqlite::Rows<'_>,
    offset: usize,
    limit: usize,
) -> rusqlite::Result<(Vec<i64>, i64)> {
    let mut seen = std::collections::HashSet::new();
    let mut total = 0;
    let mut page = Vec::new();
    while let Some(row) = rows.next()? {
        let url: String = row.get(1)?;
        if !url.is_empty() && !seen.insert(url) {
            continue;
        }
        if total >= offset && page.len() < limit {
            page.push(row.get(0)?);
        }
        total += 1;
    }
    Ok((page, total as i64))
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

    fn put_vec(c: &Connection, id: i64, repo: &str, v: &[f32]) {
        c.execute(
            "INSERT INTO symbols_vec(rowid, repo, embedding) VALUES (?,?,?)",
            params![id, repo, to_blob(v)],
        )
        .unwrap();
    }

    #[test]
    fn knn_orders_by_cosine_and_scopes_by_site() {
        let c = conn();
        let a0 = add_doc(&c, "a", "zero");
        let a1 = add_doc(&c, "a", "one");
        let b0 = add_doc(&c, "b", "zero-b");
        put_vec(&c, a0, "a", &unit(0));
        put_vec(&c, a1, "a", &unit(1));
        put_vec(&c, b0, "b", &unit(0));
        let mut q = unit(0);
        q[1] = 0.5;
        assert_eq!(knn(&c, &q, Some("a"), 5).unwrap(), vec![a0, a1]);
        assert_eq!(knn(&c, &q, Some("b"), 5).unwrap(), vec![b0]);
        assert_eq!(knn(&c, &q, None, 5).unwrap().len(), 3);
        assert!(has_vectors(&c, Some("a")));
        assert!(!has_vectors(&c, Some("nope")));
    }

    #[test]
    fn deleting_or_updating_a_doc_row_drops_its_vector() {
        let c = conn();
        let a = add_doc(&c, "a", "x");
        let b = add_doc(&c, "a", "y");
        put_vec(&c, a, "a", &unit(0));
        put_vec(&c, b, "a", &unit(1));
        c.execute("DELETE FROM symbols WHERE id = ?", [a]).unwrap();
        c.execute("UPDATE symbols SET body = 'changed' WHERE id = ?", [b])
            .unwrap();
        let n: i64 = c
            .query_row("SELECT count(*) FROM symbols_vec", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0, "stale vectors must not outlive their rows");
    }

    #[test]
    fn sync_without_embedder_refills_from_cache_after_ids_churn() {
        let mut c = conn();
        let id = add_doc(&c, "a", "title");
        let key = cache_key("m", &doc_text("title", "body"));
        c.execute(
            "INSERT INTO embed_cache(key, vec) VALUES (?, ?)",
            params![key, to_blob(&unit(3))],
        )
        .unwrap();
        // Simulate a rebuild: same doc, new id.
        c.execute("DELETE FROM symbols WHERE id = ?", [id]).unwrap();
        let id2 = add_doc(&c, "a", "title");
        let other = add_doc(&c, "a", "uncached");
        let stats = sync(&mut c, "m", None).unwrap();
        assert_eq!(
            stats,
            SyncStats {
                present: 0,
                cached: 1,
                embedded: 0,
                missing: 1
            }
        );
        assert_eq!(knn(&c, &unit(3), None, 1).unwrap(), vec![id2]);
        assert_ne!(id2, other);
        // A second pass finds the vector already present and leaves the cache alone.
        let again = sync(&mut c, "m", None).unwrap();
        assert_eq!(again.present, 1);
        let cached: i64 = c
            .query_row("SELECT count(*) FROM embed_cache", [], |r| r.get(0))
            .unwrap();
        assert_eq!(cached, 1);
    }

    #[test]
    fn standalone_fill_leaves_managed_gaps_for_the_worker() {
        let mut c = conn();
        add_doc(&c, "remote", "title");
        add_doc(&c, "local", "title");
        c.execute(
            "INSERT INTO embed_cache(key, vec) VALUES (?, ?)",
            params![
                cache_key("m", &doc_text("title", "body")),
                to_blob(&unit(2))
            ],
        )
        .unwrap();
        let tx = c.transaction().unwrap();
        let stats = sync_excluding(&tx, "m", None, &HashSet::from(["remote".into()])).unwrap();
        tx.commit().unwrap();
        assert_eq!(stats.cached, 1);
        assert!(has_vectors(&c, Some("local")));
        assert!(!has_vectors(&c, Some("remote")));
    }

    #[test]
    fn cache_key_separates_models_and_texts() {
        assert_eq!(cache_key("m", "t"), cache_key("m", "t"));
        assert_ne!(cache_key("m", "t"), cache_key("n", "t"));
        assert_ne!(cache_key("m", "t"), cache_key("m", "u"));
        // The model/text boundary is unambiguous.
        assert_ne!(cache_key("ab", "c"), cache_key("a", "bc"));
    }

    #[test]
    fn doc_text_caps_the_body_on_a_char_boundary() {
        let body = "é".repeat(BODY_CHARS + 10);
        let t = doc_text("sig", &body);
        assert_eq!(t.chars().count(), "sig\n".len() + BODY_CHARS);
    }

    #[test]
    fn schema_width_matches_dim() {
        let c = conn();
        let sql: String = c
            .query_row(
                "SELECT sql FROM sqlite_master WHERE name = 'symbols_vec'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(sql.contains(&format!("float[{DIM}]")), "{sql}");
    }
}
