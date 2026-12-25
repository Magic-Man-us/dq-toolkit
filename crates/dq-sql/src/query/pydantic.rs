//! Scoped documentation lookups and bounded batch scans in one read transaction.
pub(crate) mod docs;
mod related;
mod scan;

pub use docs::{Branch, Passage};
pub use related::Neighborhood;
pub use scan::Report;

use crate::{query, records::Result as ResultOf, session::Model};
use rusqlite::Connection;
use serde_json::{json, Value};

type Reply = (Value, Option<String>);

pub(crate) fn run(
    tx: &Connection,
    model: &mut Model,
    args: &[String],
    batch: bool,
) -> ResultOf<Value> {
    if batch {
        return scan::run(tx, model, args);
    }
    let (mut body, note) = pydantic(tx, model, args)?;
    if let Some(note) = note {
        body["note"] = json!(note);
    }
    Ok(body)
}

pub fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    // Flags are only recognized before a literal `--`; everything after it is a
    // positional value (so a `--`-prefixed query/url can't be read as a flag).
    let end = args.iter().position(|a| a == "--").unwrap_or(args.len());
    args[..end]
        .iter()
        .position(|a| a == name)
        .filter(|i| i + 1 < end)
        .and_then(|i| args.get(i + 1))
        .map(|s| s.as_str())
}
fn positional_args(args: &[String]) -> Vec<&str> {
    const VALUE_FLAGS: &[&str] = &[
        "--site",
        "--scope",
        "--related",
        "-k",
        "--limit",
        "--lang",
        "--kind",
        "--category",
        "--max-chars",
        "--offset",
        "--mode",
    ];
    const BOOL_FLAGS: &[&str] = &["--json", "--context"];
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            // Everything past the end-of-options marker is positional, verbatim.
            out.extend(args[i + 1..].iter().map(String::as_str));
            break;
        } else if VALUE_FLAGS.contains(&a) {
            i += 2;
        } else if BOOL_FLAGS.contains(&a) {
            i += 1;
        } else {
            out.push(a);
            i += 1;
        }
    }
    out
}
struct Lookup<'a> {
    hits: Vec<query::SearchHit>,
    total: i64,
    used: &'static str,
    lookup: &'a str,
}

fn lookup<'a>(
    tx: &rusqlite::Connection,
    model: &mut Model,
    site: &str,
    q: &'a str,
    requested: &str,
    limit: usize,
    offset: usize,
) -> ResultOf<Lookup<'a>> {
    let browse = q.starts_with("docs/");
    let url = q.starts_with("https://");
    let auto = matches!(requested, "auto" | "fast");
    let mut lookup = q;
    let mut route = if browse { "browse" } else { "exact" };
    let mut direct = (vec![], 0);
    if auto && !browse && !url && q.contains(' ') {
        direct = docs::direct(tx, site, q, limit, offset, docs::Route::Topic)?;
        if direct.1 > 0 {
            route = "topic";
        }
    }
    if (auto || requested == "exact") && direct.1 == 0 {
        direct = docs::direct(tx, site, q, limit, offset, docs::Route::Heading)?;
    }
    if auto && direct.1 == 0 {
        if let Some((prefix, name)) = docs::qualified(q) {
            direct = docs::direct(
                tx,
                site,
                name,
                limit,
                offset,
                docs::Route::Qualified(prefix),
            )?;
            if direct.1 > 0 {
                route = "qualified";
                lookup = name;
            }
        }
    }
    let (hits, total, used) =
        if browse || url || direct.1 > 0 || matches!(requested, "fast" | "exact") {
            (direct.0, direct.1, route)
        } else {
            let mode = if auto {
                query::SearchMode::Hybrid
            } else {
                requested.parse()?
            };
            let vector = model
                .get(tx, mode, Some(site), Some("doc"))
                .and_then(|e| e.encode_query(q).ok());
            let mode = if vector.is_some() {
                mode
            } else {
                query::SearchMode::Lexical
            };
            let (hits, total) = query::search_with(
                tx,
                q,
                vector.as_deref(),
                mode,
                Some(site),
                Some("doc"),
                None,
                limit,
                offset,
            )?;
            (hits, total, mode.as_str())
        };
    Ok(Lookup {
        hits,
        total,
        used,
        lookup,
    })
}

fn pydantic(tx: &Connection, model: &mut Model, args: &[String]) -> ResultOf<Reply> {
    const USAGE:&str = "usage: dq-sql pydantic <symbol|question|docs/path/|url> [--scope all|ai|blog|graph|harness|validation|settings|logfire|monty|jiter|httpx2|dev|archive] [--mode auto|exact|hybrid|lexical|vector] [--related 0..12] [-k 1..20] [--offset n] [--json]";
    let scope = flag(args, "--scope").unwrap_or("all");
    let site = docs::scope(scope).ok_or(USAGE)?;
    let input = positional_args(args).join(" ");
    let q = input.trim();
    let requested = flag(args, "--mode").unwrap_or("auto");
    let limit = flag(args, "-k")
        .or_else(|| flag(args, "--limit"))
        .unwrap_or("5")
        .parse::<usize>()
        .map_err(|_| USAGE)?;
    let offset = flag(args, "--offset")
        .unwrap_or("0")
        .parse::<usize>()
        .map_err(|_| USAGE)?;
    let related = flag(args, "--related")
        .unwrap_or("0")
        .parse::<usize>()
        .map_err(|_| USAGE)?;
    let browse = q.starts_with("docs/");
    let url = q.starts_with("https://");
    if q.is_empty()
        || requested == "fast"
        || related > 12
        || q.chars().count() > 2048
        || !(1..=20).contains(&limit)
        || offset > 4000
        || (browse && (!q.ends_with('/') || q.contains('#') || q.contains('?')))
        || ((browse || url) && !matches!(requested, "auto" | "exact"))
    {
        return Err(USAGE.into());
    }
    let branches = if browse {
        docs::browse(tx, site, q)?
    } else {
        vec![]
    };
    let Lookup {
        hits,
        total,
        used,
        lookup,
    } = lookup(tx, model, site, q, requested, limit, offset)?;
    let graph = if related > 0 {
        hits.first()
            .map(|hit| related::recommend(tx, site, hit, related))
            .transpose()?
    } else {
        None
    };
    let mut rows = Vec::new();
    for h in &hits {
        let passage = docs::context(tx, h, if browse || url { &h.signature } else { lookup })?;
        rows.push(json!({"repo":h.repo,"path":h.path,"lang":h.lang,"signature":h.signature,"url":h.url,"passage":passage}));
    }
    let repos: Vec<_> = hits.iter().map(|h| h.repo.clone()).collect();
    Ok((
        json!({"mode":used,"scope":scope,"branches":branches,"total":total,"results":rows,"graph":graph}),
        query::freshness_note(tx, &repos),
    ))
}
