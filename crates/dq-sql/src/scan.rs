use crate::{
    query::{self, SearchHit, SearchMode},
    records::{self, Result},
};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scan {
    queries: Vec<String>,
    mode: Option<String>,
    site: Option<String>,
    kind: Option<String>,
    task: Option<String>,
    max_bytes: Option<usize>,
    #[serde(default)]
    rerank: bool,
    #[serde(default)]
    hierarchical: bool,
}

pub(crate) fn run(
    index: &Connection,
    db: &Connection,
    s: Scan,
    loader: &mut crate::session::Model,
) -> Result<Value> {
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
    let model = loader.get(index, mode, site, kind);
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
        let (rows, _) = query::Retrieval {
            query: q,
            query_vec: v.as_deref(),
            mode: used,
            hierarchical: s.hierarchical,
            site,
            kind,
            category: None,
        }
        .ranked(
            index,
            query::Window {
                limit: 1,
                offset: 0,
                output: query::Output::Scan,
            },
            s.rerank,
            s.task.as_deref().map(|t| (db, t)),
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
