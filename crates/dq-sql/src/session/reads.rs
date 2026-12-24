//! Auxiliary MCP reads share a connection and see one SQLite snapshot per request.
use super::Session;
use crate::{query, records::Result};
use serde_json::{json, Value};

fn required<'a>(args: &'a Value, name: &str) -> Result<&'a str> {
    args[name]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("{name} is required").into())
}

impl Session {
    /// Read a catalog, graph or record without starting a second DQ process.
    pub fn read(&mut self, name: &str, args: &Value, max_bytes: usize) -> Result<Value> {
        self.read_inner(name, args, max_bytes, false)
    }

    /// Retrieve records and register their locators for standalone feedback.
    pub fn read_records(&mut self, name: &str, args: &Value, max_bytes: usize) -> Result<Value> {
        self.read_inner(name, args, max_bytes, true)
    }

    fn read_inner(
        &mut self,
        name: &str,
        args: &Value,
        max_bytes: usize,
        register: bool,
    ) -> Result<Value> {
        self.connect()?;
        let tx = self.store.as_ref().unwrap().index.unchecked_transaction()?;
        let site = args["site"].as_str();
        let context = args["context"].as_bool().unwrap_or(false);
        let mut repos = Vec::new();
        let mut clipped = false;
        let mut locators = Vec::new();
        let mut result = match name {
            "list_repos" => json!({"results":query::manifest(&tx)?}),
            "list_sources" => json!({"results":query::sources(&tx, args["kind"].as_str())?}),
            "inspect_schema" => json!({"results":query::schema(&tx)?}),
            "get_record" | "get_records" => {
                let urls = if name == "get_record" {
                    vec![required(args, "url")?]
                } else {
                    args["urls"]
                        .as_array()
                        .filter(|a| a.len() <= 100)
                        .ok_or("expected an array of at most 100 urls")?
                        .iter()
                        .map(|v| v.as_str().ok_or("invalid record URL"))
                        .collect::<std::result::Result<Vec<_>, _>>()?
                };
                let cap = match args.get("max_chars") {
                    None | Some(Value::Null) => usize::MAX,
                    Some(n) => usize::try_from(
                        n.as_u64()
                            .filter(|n| *n > 0)
                            .ok_or("max_chars must be positive")?,
                    )?,
                };
                // Resolve a URL once per snapshot, preserving repeated positions
                // and every matching repository for ambiguous handles.
                let mut rows: Vec<Value> = Vec::new();
                let mut seen = std::collections::HashMap::<&str, std::ops::Range<usize>>::new();
                let mut sizes: Vec<usize> = Vec::new();
                let mut budget = super::Budget(max_bytes.saturating_sub(1024));
                'batch: for url in urls {
                    if let Some(range) = seen.get(url) {
                        for i in range.clone() {
                            if budget.0 < sizes[i] {
                                clipped = true;
                                break 'batch;
                            }
                            budget.0 -= sizes[i];
                            sizes.push(sizes[i]);
                            rows.push(rows[i].clone());
                        }
                        continue;
                    }
                    let start = rows.len();
                    let records = query::get_with(&tx, url, |r, body| {
                        register.then(|| query::handle(r, body)).transpose()
                    })?;
                    for mut row in records {
                        if let Some((end, _)) = (row.body.len() > cap)
                            .then(|| row.body.char_indices().nth(cap))
                            .flatten()
                        {
                            row.body.truncate(end);
                            row.body.push_str(&format!("\n…[truncated to {cap} chars]"));
                        }
                        let prior = budget.0;
                        if serde_json::to_writer(&mut budget, &row).is_err() || budget.0 == 0 {
                            clipped = true;
                            break 'batch;
                        }
                        budget.0 -= 1;
                        sizes.push(prior - budget.0);
                        if let Some(handle) = &row.handle {
                            locators.push((handle.clone(), row.repo.clone(), row.url.clone()));
                        }
                        repos.push(row.repo.clone());
                        rows.push(serde_json::to_value(row)?);
                    }
                    seen.insert(url, start..rows.len());
                }
                let mut result = json!({});
                result["results"] = Value::Array(rows);
                result
            }
            "goto_definition" | "find_references" | "explore_symbol" => {
                let symbol = required(args, "name")?;
                let mut defs = Vec::new();
                let mut refs = Vec::new();
                if name != "find_references" {
                    for d in query::def(&tx, symbol)? {
                        if name == "explore_symbol" && site.is_some_and(|s| s != d.repo) {
                            continue;
                        }
                        repos.push(d.repo.clone());
                        defs.push(
                            json!({"name":symbol, "repo":d.repo, "path":d.path, "lang":d.lang,
                            "url":format!("{}#L{}-L{}", d.path,d.line,d.end_line), "kind":d.kind}),
                        );
                    }
                }
                let mut more = None;
                if name != "goto_definition" {
                    let limit = if name == "find_references" {
                        args.get("limit")
                            .map(|v| serde_json::from_value::<std::num::NonZeroU32>(v.clone()))
                            .transpose()
                            .map_err(|_| "limit must be a positive 32-bit integer")?
                    } else {
                        None
                    };
                    let (page, truncated) = query::refs_page(&tx, symbol, site, context, limit)?;
                    more = limit.map(|_| truncated);
                    for r in page {
                        repos.push(r.repo.clone());
                        let mut row = json!(r);
                        row["name"] = json!(symbol);
                        refs.push(row);
                    }
                }
                match name {
                    "goto_definition" => json!({"results":defs}),
                    "find_references" => match more {
                        Some(truncated) => json!({"results": refs, "truncated": truncated}),
                        None => json!({"results": refs}),
                    },
                    _ => {
                        let total = refs.len();
                        if !matches!(args.get("max_refs"), Some(Value::Null)) {
                            refs.truncate(args["max_refs"].as_u64().unwrap_or(50) as usize);
                        }
                        json!({"definitions":defs,"references":refs,"total_references":total})
                    }
                }
            }
            "fetch_doc_page" => {
                let url = required(args, "url")?;
                if !(url.starts_with("https://") || url.starts_with("http://"))
                    || query::get(&tx, url)?.is_empty()
                {
                    return Err("expected an indexed HTTP(S) URL".into());
                }
                drop(tx);
                let body = dq_engine::fetch::fetch_clean(url).map_err(|e| format!("fetch: {e}"))?;
                return Ok(json!({"results":[{"url":url,"body":body}],"note":null}));
            }
            "grep_source" | "ast_query" => {
                let roots = query::repo_roots(&tx)?;
                drop(tx);
                let hits = if name == "ast_query" {
                    dq_scan::rawsearch::ast(
                        &roots,
                        required(args, "query")?,
                        required(args, "lang")?,
                        site,
                        50,
                    )?
                } else {
                    dq_scan::rawsearch::grep(
                        &roots,
                        required(args, "pattern")?,
                        args["lang"].as_str(),
                        site,
                        50,
                    )?
                };
                return Ok(json!({"results":hits,"note":null}));
            }
            _ => return Err(format!("unknown read tool {name}").into()),
        };
        let mut note = query::freshness_note(&tx, &repos);
        drop(tx);
        if !locators.is_empty() {
            let keys = locators.iter().map(|(h, r, u)| (h, r.as_str(), u.as_str()));
            if super::Locators::acquire(&mut self.locators)
                .and_then(|db| crate::records::register(db, keys))
                .is_err()
            {
                note = Some("Local feedback storage unavailable, use URLs for retrieval".into());
            }
        }
        if clipped {
            let warning = "Results clipped. Reduce urls or max_chars.";
            note = Some(note.map_or_else(|| warning.to_owned(), |s| format!("{s}. {warning}")));
        }
        result["note"] = json!(note);
        Ok(result)
    }
}
