//! Batch work stays inside a single read snapshot. Reserve space for every
//! input's outcome before spending any on graph hops or evidence.
use super::{docs, related};
use super::{flag, lookup, query, Model, ResultOf};
use serde::Serialize;
use std::collections::HashMap;

#[derive(schemars::JsonSchema, Serialize)]
#[schemars(deny_unknown_fields)]
struct Check {
    mode: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "usize")]
    hit: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "i64")]
    total: Option<i64>,
}

#[derive(schemars::JsonSchema, Serialize)]
#[schemars(deny_unknown_fields)]
struct Entry<'a> {
    url: &'a str,
    signature: String,
    lang: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "usize")]
    from: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "related::Relation")]
    relation: Option<related::Relation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "String")]
    preview: Option<String>,
}

#[derive(schemars::JsonSchema, Serialize)]
#[schemars(deny_unknown_fields)]
pub struct Report<'a> {
    checks: Vec<Check>,
    results: Vec<Entry<'a>>,
    clipped: bool,
    note: Option<String>,
}

impl Report<'_> {
    fn fits(&self, budget: usize) -> bool {
        serde_json::to_vec(self).expect("serializable report").len() <= budget
    }
}

fn compact(text: &str, n: usize) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(n)
        .collect()
}

fn report(
    inputs: &[usize],
    lookups: &[super::Lookup<'_>],
    seeds: &[query::SearchHit],
    hops: &[(usize, related::Relation)],
    note: Option<String>,
    budget: usize,
) -> serde_json::Value {
    let mut report = Report {
        checks: inputs
            .iter()
            .map(|&i| Check {
                mode: if lookups[i].hits.is_empty() {
                    "miss"
                } else {
                    "omitted"
                },
                hit: None,
                total: None,
            })
            .collect(),
        results: vec![],
        clipped: false,
        note,
    };
    if !report.fits(budget) {
        report.note = Some("Freshness warning. Check list_sources.".into());
        report.clipped = true;
    }
    let roots = seeds.len() - hops.len();
    let mut mapped = vec![None; seeds.len()];
    for (i, h) in seeds.iter().enumerate() {
        let (from, relation) = if i >= roots {
            let (parent, relation) = hops[i - roots];
            let Some(id) = mapped[parent] else { continue };
            (Some(id), Some(relation))
        } else {
            (None, None)
        };
        let id = report.results.len();
        report.results.push(Entry {
            url: &h.url,
            signature: compact(&h.signature, 96),
            lang: "doc",
            from,
            relation,
            preview: None,
        });
        for (pos, &index) in inputs.iter().enumerate() {
            let l = &lookups[index];
            if l.hits.first().is_some_and(|root| root.url == h.url) {
                report.checks[pos] = Check {
                    mode: l.used,
                    hit: Some(id),
                    total: Some(l.total),
                };
            }
        }
        if report.fits(budget) {
            mapped[i] = Some(id);
        } else {
            report.results.pop();
            for check in &mut report.checks {
                if check.hit == Some(id) {
                    *check = Check {
                        mode: "omitted",
                        hit: None,
                        total: None,
                    };
                }
            }
            report.clipped = true;
        }
    }
    let room = budget.saturating_sub(serde_json::to_vec(&report).unwrap().len());
    let chars = (room / report.results.len().max(1))
        .saturating_sub(15)
        .min(160);
    for (h, id) in seeds.iter().zip(mapped) {
        let Some(id) = id else { continue };
        if chars < 24 {
            report.clipped = true;
            break;
        }
        report.results[id].preview = Some(compact(&h.snippet, chars));
        if !report.fits(budget) {
            report.results[id].preview = None;
            report.clipped = true;
        }
    }
    serde_json::to_value(&report).expect("serializable report")
}

const USAGE:&str="usage: dq-sql scan-pydantic [--scope all|ai|graph|harness|...] [--mode fast|auto] [--max-bytes 1024..16384] [--follow 0..4] -- <1 to 16 queries of up to 512 characters>";
pub(super) fn run(
    tx: &rusqlite::Connection,
    model: &mut Model,
    args: &[String],
) -> ResultOf<serde_json::Value> {
    let Some(end) = args.iter().position(|a| a == "--") else {
        return Err(USAGE.into());
    };
    let mut options = args[..end].iter();
    while let Some(option) = options.next() {
        match option.as_str() {
            "--json" => (),
            "--scope" | "--mode" | "--max-bytes" | "--follow" if options.next().is_some() => (),
            _ => return Err(USAGE.into()),
        }
    }
    let queries = &args[end + 1..];
    let site = docs::scope(flag(args, "--scope").unwrap_or("all")).ok_or(USAGE)?;
    let mode = flag(args, "--mode").unwrap_or("fast");
    let budget = flag(args, "--max-bytes")
        .unwrap_or("4096")
        .parse::<usize>()
        .map_err(|_| USAGE)?;
    let follow = flag(args, "--follow")
        .unwrap_or("0")
        .parse::<usize>()
        .map_err(|_| USAGE)?;
    if !(1..=16).contains(&queries.len())
        || !(1024..=16384).contains(&budget)
        || follow > 4
        || !matches!(mode, "fast" | "auto")
        || queries.iter().any(|q| {
            q.trim().is_empty() || q.chars().count() > 512 || q.trim().starts_with("docs/")
        })
    {
        return Err(USAGE.into());
    }
    let mut seen = HashMap::new();
    let mut lookups = vec![];
    let mut inputs = vec![];
    for q in queries.iter().map(|q| q.trim()) {
        let index = match seen.entry(q) {
            std::collections::hash_map::Entry::Occupied(e) => *e.get(),
            std::collections::hash_map::Entry::Vacant(e) => {
                lookups.push(lookup(tx, model, site, q, mode, 1, 0)?);
                *e.insert(lookups.len() - 1)
            }
        };
        inputs.push(index);
    }
    let mut seeds = Vec::new();
    for h in lookups.iter().filter_map(|l| l.hits.first()) {
        if !seeds.iter().any(|s: &query::SearchHit| s.url == h.url) {
            seeds.push(h.clone());
        }
    }
    let mut hops = vec![];
    for parent in 0..follow {
        let Some(seed) = seeds.get(parent) else { break };
        let graph = related::recommend(tx, site, seed, 5)?;
        if let Some(edge) = graph
            .suggestions
            .into_iter()
            .find(|e| !seeds.iter().any(|s| s.url == e.url))
        {
            let (mut hits, _) = docs::direct(tx, site, &edge.url, 1, 0, docs::Route::Heading)?;
            if let Some(h) = hits.pop() {
                seeds.push(h);
                hops.push((parent, edge.relation));
            }
        }
    }
    let repos: Vec<_> = seeds.iter().map(|h| h.repo.clone()).collect();
    Ok(report(
        &inputs,
        &lookups,
        &seeds,
        &hops,
        query::freshness_note(tx, &repos),
        budget,
    ))
}
#[cfg(test)]
mod tests {
    use super::*;

    fn hit(id: usize) -> query::SearchHit {
        query::SearchHit {
            handle: crate::records::Handle::new("doc", "pydantic", "example", "Example", ""),
            repo: "pydantic".into(),
            url: format!("https://pydantic.dev/docs/ai/{id}/#node"),
            path: format!("docs/ai/{id}"),
            lang: "doc".into(),
            signature: "Example".into(),
            snippet: "🦀\"\\a".repeat(90),
            retrieve: String::new(),
            body: None,
            truncated: true,
        }
    }

    fn root(id: usize) -> super::super::Lookup<'static> {
        super::super::Lookup {
            hits: vec![hit(id)],
            total: 1,
            used: "exact",
            lookup: "Example",
        }
    }

    #[test]
    fn budget_includes_freshness_escapes_and_all_input_statuses() {
        let mut seeds: Vec<_> = (0..16).map(hit).collect();
        seeds[0].signature = "⭐".repeat(200);
        let roots: Vec<_> = (0..16).map(root).collect();
        let inputs: Vec<_> = (0..16).collect();
        for budget in [1024, 1200, 2048, 4096, 16384] {
            let v = report(
                &inputs,
                &roots,
                &seeds,
                &[],
                Some("fresh".repeat(100)),
                budget,
            );
            assert!(v.to_string().len() <= budget);

            let checks = v["checks"].as_array().unwrap();
            assert_eq!(checks.len(), 16);
            for (i, check) in checks.iter().enumerate() {
                if let Some(hit) = check["hit"].as_u64() {
                    assert_eq!(v["results"][hit as usize]["url"], seeds[i].url);
                } else {
                    assert_eq!(check["mode"], "omitted");
                    assert_eq!(v["clipped"], true);
                }
            }
        }
    }

    #[test]
    fn duplicates_misses_and_parent_indices_survive_omissions() {
        let mut seeds: Vec<_> = (0..4).map(hit).collect();
        seeds[0].url = "x".repeat(1800);
        let mut roots = vec![root(0), root(1), root(2)];
        roots[0].hits[0].url = seeds[0].url.clone();
        roots[2].hits.clear();
        let hops = [
            (0, related::Relation::Defines),
            (1, related::Relation::Example),
        ];
        let v = report(&[0, 1, 1, 2], &roots, &seeds, &hops, None, 1024);

        assert_eq!(v["checks"][0]["mode"], "omitted");
        assert_eq!(v["checks"][1]["hit"], 0);
        assert_eq!(v["checks"][2]["hit"], 0);
        assert_eq!(v["checks"][3]["mode"], "miss");
        assert_eq!(v["results"][1]["url"], seeds[3].url);
        assert_eq!(v["results"][1]["from"], 0);
    }
}
