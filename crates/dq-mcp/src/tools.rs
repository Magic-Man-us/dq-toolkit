//! MCP schemas and dispatch for local search, citations and feedback.
//! The engine owns retrieval, ranking and annotation validation.

use crate::dq::{self, EngineError};
use serde_json::{json, Value};

/// Ceiling on the cumulative body bytes a single composed call (e.g. `get_records`) may
/// return, so a long url list can't compose an unbounded result the parent must buffer.
const MAX_COMPOSED_BYTES: usize = 8_000_000;

/// Hard cap on `get_records`'s url-list length, mirrored in its input schema's `maxItems`.
const MAX_GET_MANY_URLS: usize = 100;

fn str_arg(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
}

fn int_arg(args: &Value, key: &str) -> Option<i64> {
    args.get(key).and_then(|v| v.as_i64())
}

fn bool_arg(args: &Value, key: &str) -> bool {
    args.get(key).and_then(|v| v.as_bool()).unwrap_or(false)
}

fn require_str(args: &Value, key: &str) -> Result<String, EngineError> {
    str_arg(args, key).ok_or_else(|| EngineError(format!("{key} is required")))
}

/// Compose a dq-sql arg vector with the program-controlled `flags` first, then a `--`
/// end-of-options marker, then the user-derived `positionals`, so a positional that
/// looks like a flag (a query/url/name of `--site`, `-k`, …) is never parsed as one.
fn argv(flags: Vec<String>, positionals: Vec<String>) -> Vec<String> {
    let mut a = flags;
    a.push("--".into());
    a.extend(positionals);
    a
}

/// Truncate to `max` chars (char-aware, matching Python's `body[:max]`) and append
/// the truncation marker.
fn truncate(body: &str, max: usize) -> String {
    let head: String = body.chars().take(max).collect();
    format!("{head}\n…[truncated to {max} chars]")
}

fn scan_args(args: &Value) -> Result<Vec<String>, EngineError> {
    let queries = args
        .get("queries")
        .and_then(Value::as_array)
        .filter(|qs| (1..=16).contains(&qs.len()))
        .ok_or_else(|| EngineError("queries requires 1 to 16 strings".into()))?;
    let mut values = Vec::new();
    for query in queries {
        let q = query
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.chars().count() <= 512 && !s.contains('\0'))
            .ok_or_else(|| EngineError("invalid scan query".into()))?;
        values.push(q.to_owned());
    }
    let flags = pydantic_flags(
        args,
        [
            ("max_bytes", "--max-bytes", 1024..=16384),
            ("follow", "--follow", 0..=4),
        ],
    )?;
    Ok(argv(flags, values))
}

fn pydantic_flags<'a>(
    args: &Value,
    numeric: impl IntoIterator<Item = (&'a str, &'a str, std::ops::RangeInclusive<i64>)>,
) -> Result<Vec<String>, EngineError> {
    let mut flags = Vec::new();
    for (key, flag) in [("scope", "--scope"), ("mode", "--mode")] {
        if args.get(key).is_some() {
            let value = require_str(args, key)?;
            if !value
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            {
                return Err(EngineError(format!("invalid {key}")));
            }
            flags.extend([flag.to_owned(), value]);
        }
    }
    for (key, flag, range) in numeric {
        if args.get(key).is_some() {
            let n = int_arg(args, key)
                .filter(|n| range.contains(n))
                .ok_or_else(|| EngineError(format!("invalid {key}")))?;
            flags.extend([flag.to_owned(), n.to_string()]);
        }
    }
    Ok(flags)
}

fn lookup_args(args: &Value) -> Result<Vec<String>, EngineError> {
    let query = require_str(args, "query")?;
    let flags = pydantic_flags(
        args,
        [
            ("limit", "-k", 1..=20),
            ("offset", "--offset", 0..=4000),
            ("related", "--related", 0..=12),
        ],
    )?;
    Ok(argv(flags, vec![query]))
}

fn tool_search(args: &Value) -> Result<Value, EngineError> {
    let query = require_str(args, "query")?;
    let mut flags: Vec<String> = Vec::new();
    if args.get("task").is_some() {
        let task = require_str(args, "task")?;
        if task.len() > 64
            || !task.bytes().enumerate().all(|(i, b)| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || (i > 0 && matches!(b, b'_' | b'-'))
            })
        {
            return Err(EngineError("invalid task slug".into()));
        }
        flags.extend(["--task".into(), task]);
    }
    if let Some(site) = str_arg(args, "site") {
        flags.extend(["--site".into(), site]);
    }
    if let Some(kind) = str_arg(args, "kind") {
        flags.extend(["--kind".into(), kind]);
    }
    if let Some(category) = str_arg(args, "category") {
        flags.extend(["--category".into(), category]);
    }
    if let Some(mode) = str_arg(args, "mode") {
        flags.extend(["--mode".into(), mode]);
    }
    flags.extend(["-k".into(), int_arg(args, "limit").unwrap_or(5).to_string()]);
    let offset = int_arg(args, "offset").unwrap_or(0);
    if offset > 0 {
        flags.extend(["--offset".into(), offset.to_string()]);
    }

    if bool_arg(args, "hierarchical") {
        flags.push("--hierarchical".into());
    }
    if bool_arg(args, "rerank") {
        flags.push("--rerank".into());
    }
    if bool_arg(args, "full") {
        flags.push("--full".into());
        if let Some(n) = int_arg(args, "max_chars") {
            if n < 1 {
                return Err(EngineError("max_chars must be positive".into()));
            }
            flags.extend(["--max-chars".into(), n.to_string()]);
        }
    }
    let (mut value, note) = dq::run("search", &argv(flags, vec![query]))?;
    if let Value::Object(map) = &mut value {
        map.insert(
            "note".into(),
            note.map(Value::String).unwrap_or(Value::Null),
        );
    }
    Ok(value)
}

fn tool_refs(args: &Value) -> Result<Value, EngineError> {
    let name = require_str(args, "name")?;
    let mut flags: Vec<String> = Vec::new();
    if let Some(value) = args.get("limit") {
        let limit = serde_json::from_value::<std::num::NonZeroU32>(value.clone())
            .map_err(|_| EngineError("limit must be a positive 32-bit integer".into()))?;
        flags.extend(["--limit".into(), limit.to_string()]);
    }
    if let Some(site) = str_arg(args, "site") {
        flags.extend(["--site".into(), site]);
    }
    if bool_arg(args, "context") {
        flags.push("--context".into());
    }
    dq::run_with_note("refs", &argv(flags, vec![name]))
}

/// goto_definition + get_record-per-def + find_references in one call: each definition hydrated with its full
/// body (the def-lookup `kind` preserved, which `get_record`'s record drops), plus the
/// references (capped by `max_refs`; `total_references` always reports the true count).
fn tool_explore(args: &Value) -> Result<Value, EngineError> {
    let name = require_str(args, "name")?;
    let (defs, defs_note) = dq::run("def", &argv(vec![], vec![name.clone()]))?;

    let mut definitions: Vec<Value> = Vec::new();
    if let Some(hits) = defs.get("results").and_then(|v| v.as_array()) {
        for hit in hits {
            let Some(url) = hit.get("url").and_then(|v| v.as_str()).map(str::to_string) else {
                continue;
            };
            let kind = hit.get("kind").cloned().unwrap_or(Value::Null);
            let (record, _) = dq::run("get", &argv(vec![], vec![url]))?;
            if let Some(full) = record
                .get("results")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|r| r.as_object())
            {
                let mut obj = full.clone();
                obj.insert("kind".into(), kind);
                definitions.push(Value::Object(obj));
            }
        }
    }

    let mut ref_flags: Vec<String> = Vec::new();
    if let Some(site) = str_arg(args, "site") {
        ref_flags.extend(["--site".into(), site]);
    }
    if bool_arg(args, "context") {
        ref_flags.push("--context".into());
    }
    let (refs, refs_note) = dq::run("refs", &argv(ref_flags, vec![name]))?;
    let refs_all: Vec<Value> = refs
        .get("results")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let total = refs_all.len();

    // Absent → default 50; explicit null → all; a number → that cap.
    let max_refs = if args.get("max_refs").map(Value::is_null).unwrap_or(false) {
        None
    } else {
        Some(int_arg(args, "max_refs").unwrap_or(50).max(0) as usize)
    };
    let references: Vec<Value> = match max_refs {
        Some(cap) => refs_all.into_iter().take(cap).collect(),
        None => refs_all,
    };

    Ok(json!({
        "definitions": definitions,
        "references": references,
        "total_references": total,
        "note": defs_note.or(refs_note),
    }))
}

fn tool_get_many(args: &Value) -> Result<Value, EngineError> {
    let urls = args
        .get("urls")
        .and_then(|v| v.as_array())
        .ok_or_else(|| EngineError("urls is required".into()))?;
    if urls.len() > MAX_GET_MANY_URLS {
        return Err(EngineError(format!(
            "too many urls ({}): at most {MAX_GET_MANY_URLS} per call",
            urls.len()
        )));
    }
    let max_chars = int_arg(args, "max_chars");

    let mut records: Vec<Value> = Vec::new();
    let mut note: Option<String> = None;
    let mut budget = 0usize;
    for url in urls {
        let Some(url) = url.as_str() else { continue };
        let (fetched, fetched_note) = dq::run("get", &argv(vec![], vec![url.to_string()]))?;
        if note.is_none() {
            note = fetched_note;
        }
        if let Some(rows) = fetched.get("results").and_then(|v| v.as_array()) {
            for row in rows {
                let Some(obj) = row.as_object() else { continue };
                let mut obj = obj.clone();
                if let Some(max) = max_chars {
                    if let Some(body) = obj.get("body").and_then(|b| b.as_str()) {
                        if body.chars().count() as i64 > max {
                            obj.insert("body".into(), Value::String(truncate(body, max as usize)));
                        }
                    }
                }
                // Aggregate-size ceiling: even with per-body `max_chars`, a long url list
                // could compose an unbounded result. Stop once the cumulative body bytes
                // cross the budget and tell the caller the result was clipped.
                budget += obj
                    .get("body")
                    .and_then(|b| b.as_str())
                    .map_or(0, |s| s.len());
                records.push(Value::Object(obj));
                if budget > MAX_COMPOSED_BYTES {
                    let n = records.len();
                    return Ok(json!({
                        "results": records,
                        "note": format!("results clipped at {n} record(s): composed body exceeded {MAX_COMPOSED_BYTES} bytes"),
                    }));
                }
            }
        }
    }
    Ok(json!({ "results": records, "note": note }))
}

fn tool_grep(args: &Value) -> Result<Value, EngineError> {
    let pattern = require_str(args, "pattern")?;
    let mut flags: Vec<String> = Vec::new();
    if let Some(lang) = str_arg(args, "lang") {
        flags.extend(["--lang".into(), lang]);
    }
    if let Some(site) = str_arg(args, "site") {
        flags.extend(["--site".into(), site]);
    }
    dq::run_with_note("grep", &argv(flags, vec![pattern]))
}

fn tool_ast(args: &Value) -> Result<Value, EngineError> {
    let query = require_str(args, "query")?;
    let mut flags: Vec<String> = vec!["--lang".into(), require_str(args, "lang")?];
    if let Some(site) = str_arg(args, "site") {
        flags.extend(["--site".into(), site]);
    }
    dq::run_with_note("ast", &argv(flags, vec![query]))
}

fn tool_sources(args: &Value) -> Result<Value, EngineError> {
    let mut a = Vec::new();
    if let Some(kind) = str_arg(args, "kind") {
        a.extend(["--kind".into(), kind]);
    }
    dq::run_with_note("sources", &a)
}

/// Dispatch a `tools/call` to its engine query (or composed sequence).
pub fn dispatch(
    session: &mut dq_sql::session::Session,
    name: &str,
    args: &Value,
) -> Result<Value, EngineError> {
    let reader = reader_mode();
    if reader {
        if !reader_tool(name) {
            return Err(EngineError(format!("unknown reader tool: {name}")));
        }
    } else if !matches!(
        name,
        "search_index"
            | "scan_index"
            | "scan_pydantic"
            | "search_pydantic"
            | "get_records"
            | "get_record"
            | "find_references"
    ) || std::env::var_os("DQ_DQ_SQL_BIN").is_some_and(|p| !p.is_empty())
    {
        return call(name, args);
    }
    if !args.is_object() {
        return Err(EngineError("expected an arguments object".into()));
    }
    let input = serde_json::to_vec(args).map_err(|e| EngineError(e.to_string()))?;
    if input.len() > 128 * 1024 {
        return Err(EngineError("request exceeds 128 KiB".into()));
    }
    let value = if name == "scan_pydantic" {
        session.pydantic(&scan_args(args)?, true)
    } else if name == "search_pydantic" {
        session.pydantic(&lookup_args(args)?, false)
    } else if name == "search_index" {
        let request = serde_json::from_slice(&input).map_err(|e| EngineError(e.to_string()))?;
        if reader {
            session.search_read_only(&request)
        } else {
            session.search(&request)
        }
    } else if name == "scan_index" {
        session.scan(serde_json::from_slice(&input).map_err(|e| EngineError(e.to_string()))?)
    } else if !reader && matches!(name, "get_record" | "get_records") {
        session.read_records(name, args, dq::MAX_OUTPUT_BYTES)
    } else {
        session.read(name, args, dq::MAX_OUTPUT_BYTES)
    }
    .map_err(|e| EngineError(e.to_string()))?;
    Ok(value)
}

/// Bound the same serialized payload that goes to the client.
pub fn encode(value: &Value) -> Result<String, EngineError> {
    let text = serde_json::to_string(value).map_err(|e| EngineError(e.to_string()))?;
    if text.len() > dq::MAX_OUTPUT_BYTES {
        return Err(EngineError(
            "result too large, reduce limit or max_chars".into(),
        ));
    }
    Ok(text)
}

pub fn call(name: &str, args: &Value) -> Result<Value, EngineError> {
    match name {
        "scan_index" | "resolve_records" | "get_citations" | "annotate_records"
        | "recall_records" => dq::run_json(&name.replace('_', "-"), args),
        "scan_pydantic" => dq::run("scan-pydantic", &scan_args(args)?).map(|(value, _)| value),
        "search_pydantic" => dq::run("pydantic", &lookup_args(args)?).map(|(value, _)| value),
        "search_index" => tool_search(args),
        "get_record" => dq::run_with_note("get", &argv(vec![], vec![require_str(args, "url")?])),
        "fetch_doc_page" => {
            dq::run_with_note("fetch", &argv(vec![], vec![require_str(args, "url")?]))
        }
        "goto_definition" => {
            dq::run_with_note("def", &argv(vec![], vec![require_str(args, "name")?]))
        }
        "find_references" => tool_refs(args),
        "explore_symbol" => tool_explore(args),
        "get_records" => tool_get_many(args),
        "grep_source" => tool_grep(args),
        "ast_query" => tool_ast(args),
        "list_repos" => dq::run_with_note("manifest", &[]),
        "list_sources" => tool_sources(args),
        "inspect_schema" => dq::run_with_note("schema", &[]),
        other => Err(EngineError(format!("unknown tool: {other}"))),
    }
}

/// Advertise the exact contracts of the selected profile.
pub fn definitions() -> Value {
    let mut tools = all_definitions();
    let reader = reader_mode();
    let items = tools.as_array_mut().unwrap();
    if reader {
        items.retain(|t| t["name"].as_str().is_some_and(reader_tool));
    }
    for tool in items {
        let name = tool["name"].as_str().unwrap();
        if reader_tool(name) {
            tool["outputSchema"] = crate::output::schema(name, reader);
        }
        if reader && tool["name"] == "search_index" {
            let props = tool["inputSchema"]["properties"].as_object_mut().unwrap();
            for key in ["task", "hierarchical", "rerank"] {
                props.remove(key);
            }
        }
    }
    tools
}

/// Deployments may explicitly select the catalog reader without feedback tools.
pub fn reader_mode() -> bool {
    std::env::var_os("DQ_MCP_PROFILE").is_some_and(|v| v == "reader")
}

pub(super) fn reader_tool(name: &str) -> bool {
    matches!(
        name,
        "search_index"
            | "search_pydantic"
            | "scan_pydantic"
            | "list_repos"
            | "list_sources"
            | "get_record"
            | "get_records"
            | "fetch_doc_page"
            | "goto_definition"
            | "find_references"
            | "explore_symbol"
            | "grep_source"
            | "ast_query"
            | "inspect_schema"
    )
}

fn all_definitions() -> Value {
    let hierarchical = || json!({"type":"boolean","default":false,"description":"Experimental documentation-only page and section retrieval for prose questions. Returns a bounded candidate set."});
    let rerank = || json!({"type":"boolean","default":false,"description":"Experimental local ranking of the first 20 documentation candidates by heading, page and links."});
    let optional_site = || json!({ "type": "string", "description": "Limit to one repo/doc set" });
    let slug = || json!({ "type":"string","pattern":"^[a-z0-9][a-z0-9_-]{0,63}$" });
    let record_id = || json!({ "type":"string","pattern":"^dq_[0-9a-f]{32}$" });
    let ids = || json!({ "type":"array","items":record_id(),"minItems":1,"maxItems":16 });
    let pydantic_scope = || json!({"type":"string","enum":["all","ai","blog","graph","harness","validation","settings","logfire","jiter","monty","httpx2","dev","archive"],"default":"all","description":"Current docs by default. AI includes Graph, Harness and blog articles. Use blog for all Pydantic articles. Graph covers its guides and API. Harness covers its guides. Dev and archive are opt-in."});
    json!([
        {
            "name": "scan_pydantic",
            "description":"Check several Pydantic names, topics or section URLs in one local snapshot. checks follows input order. hit is a zero-based index into deduplicated results. fast misses mean no direct match. auto also tries hybrid search, which can suggest unrelated results. omitted means budget exhausted. follow expands one fresh graph target per result breadth-first. Batch selected URLs with get_records for full evidence.",
            "inputSchema":{
                "type":"object","additionalProperties":false,"required":["queries"],
                "properties":{
                    "queries":{"type":"array","minItems":1,"maxItems":16,"items":{"type":"string","minLength":1,"maxLength":512}},
                    "scope":pydantic_scope(),
                    "mode":{"type":"string","enum":["fast","auto"],"default":"fast"},
                    "follow":{"type":"integer","minimum":0,"maximum":4,"default":0,"description":"Maximum graph expansions for the whole batch. from indexes the parent result."},
                    "max_bytes":{"type":"integer","minimum":1024,"maximum":16384,"default":4096,"description":"Maximum UTF-8 bytes in the returned JSON text."}
                }
            }
        },
        {
            "name": "search_pydantic",
            "description": "Look up Pydantic AI, Graph, Harness and related docs offline. Pass a symbol or question, docs/ to browse the tree, a returned branch path ending in / to descend, or a section URL to open it. Auto tries topic paths, exact headings, qualified API paths, then hybrid search. Results give real section-relative lines and next_url. Set related=5 to predict useful next sections from the first hit. Follow graph.suggestions URLs to traverse relationships. Batch missing sections with get_records. Branch counts include descendants. total counts matching sections at this level for browsing.",
            "inputSchema": {
                "type":"object",
                "additionalProperties":false,
                "properties":{
                    "query":{"type":"string","minLength":1,"maxLength":2048},
                    "scope":pydantic_scope(),
                    "mode":{"type":"string","enum":["auto","exact","hybrid","lexical","vector"],"default":"auto","description":"Use auto for paths and URLs. Exact returns no semantic guesses."},
                    "limit":{"type":"integer","minimum":1,"maximum":20,"default":5},
                    "related":{"type":"integer","minimum":0,"maximum":12,"default":0,"description":"Rank connections for the first result in this scope. related_to and suggested_by are inferred. via lists supporting neighbor URLs."},
                    "offset":{"type":"integer","minimum":0,"maximum":4000,"default":0}
                },
                "required":["query"]
            }
        },
        {
            "name": "scan_index",
            "description": "Batch local code and docs searches. checks follows query order. Its hit indexes the deduplicated results array from zero. miss means no result, omitted means the byte budget was exhausted. Resolve selected IDs for evidence.",
            "inputSchema": {
                "type":"object", "additionalProperties":false, "required":["queries"],
                "properties":{
                    "queries":{"type":"array","minItems":1,"maxItems":16,"items":{"type":"string","minLength":1,"maxLength":512}},
                    "kind":{"type":"string","enum":["code","doc"]},
                    "site":{"type":"string","minLength":1,"maxLength":512,"pattern":r"\S"},
                    "mode":{"type":"string","enum":["lexical","hybrid","vector"],"default":"lexical"},
                    "task":slug(),
                    "rerank":rerank(),
                    "hierarchical":hierarchical(),
                    "max_bytes":{"type":"integer","minimum":1024,"maximum":16384,"default":4096}
                }
            }
        },
        {
            "name":"resolve_records",
            "description":"Fetch current indexed text by ID. Check status, revision and truncation before using a record as evidence.",
            "inputSchema":{
                "type":"object","additionalProperties":false,"required":["ids"],
                "properties":{
                    "ids":ids(),
                    "max_chars":{"type":"integer","minimum":1,"maximum":100000,"default":4000}
                }
            }
        },
        {
            "name":"get_citations",
            "description":"Resolve record IDs into citations without fetching record bodies. Check the revision against your evidence.",
            "inputSchema":{
                "type":"object","additionalProperties":false,"required":["ids"],
                "properties":{
                    "ids":ids(),
                    "format":{"type":"string","enum":["markdown","json"],"default":"markdown"}
                }
            }
        },
        {
            "name":"annotate_records",
            "description":"Save local task-specific feedback after checking records. Use their exact IDs and revisions. Rate usefulness from 1 (low) to 5 (high). Reserve verified for evidence you tested. Never put sensitive information in labels.",
            "annotations":{"readOnlyHint":false,"openWorldHint":false},
            "inputSchema":{
                "type":"object","additionalProperties":false,"required":["task","records"],
                "properties":{
                    "task":slug(),
                    "records":{"type":"array","minItems":1,"maxItems":16,"items":{
                        "type":"object","additionalProperties":false,"required":["id","revision","usefulness","outcome"],
                        "properties":{
                            "id":record_id(),
                            "revision":{"type":"string","pattern":"^[0-9a-f]{32}$"},
                            "usefulness":{"type":"integer","minimum":1,"maximum":5},
                            "outcome":{"type":"string","enum":["verified","supporting","unhelpful","obsolete"]},
                            "tags":{"type":"array","items":slug(),"maxItems":8},
                            "alias":slug()
                        }
                    }}
                }
            }
        },
        {
            "name":"recall_records",
            "description":"Find local annotations by task, tag or alias. Verify current source text before relying on a saved annotation.",
            "inputSchema":{
                "type":"object","additionalProperties":false,
                "anyOf":[{"required":["task"]},{"required":["tag"]},{"required":["alias"]}],
                "properties":{
                    "task":slug(),"tag":slug(),"alias":slug(),
                    "limit":{"type":"integer","minimum":1,"maximum":50}
                }
            }
        },
        {
            "name": "search_index",
            "description": "Search indexed symbols and docs. Use task to apply matching local feedback. Results include id and revision for citations and annotation. mode='hybrid' (default) fuses BM25 with semantic vector search over doc records, so a paraphrase finds the page that names it differently; 'lexical' is BM25 only (exact names and identifiers); 'vector' is semantic only. Code symbols are always matched lexically, and every mode falls back to lexical when no vectors are stored; the result's `mode` says which ran. kind='code'|'doc' scopes; site filters to one repo/doc set; category filters docs by llms.txt section. limit/offset paginate (offset skips leading matches); `total` counts all lexical matches or estimates the pool size for vector and hybrid modes. Pass full=true to get each truncated hit's complete `body` inline (no follow-up `get_record`); otherwise, if a hit's `truncated` is true, call `get_record` with its url. With full=true, max_chars caps each fetched body (capped hits keep truncated=true).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "minLength": 1, "description": "Full-text query" },
                    "site": optional_site(),
                    "task": slug(),
                    "rerank":rerank(),
                    "hierarchical":hierarchical(),
                    "kind": { "type": "string", "enum": ["code", "doc"], "description": "Scope to code symbols or doc records" },
                    "category": { "type": "string", "description": "llms.txt section grouping (docs only)" },
                    "mode": { "type": "string", "enum": ["hybrid", "lexical", "vector"], "default": "hybrid", "description": "Ranking: BM25 + vectors fused, BM25 only, or vectors only" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 5, "description": "Max results" },
                    "offset": { "type": "integer", "minimum": 0, "default": 0, "description": "Leading matches to skip (page start)" },
                    "full": { "type": "boolean", "default": false, "description": "Resolve each truncated hit's full body inline in the same search" },
                    "max_chars": { "type": "integer", "minimum": 1, "description": "With full=true, cap each hydrated body to this many chars" }
                },
                "required": ["query"]
            }
        },
        {
            "name": "get_record",
            "description": "Fetch the complete body of a record by its exact url (from a search hit).",
            "inputSchema": {
                "type": "object",
                "properties": { "url": { "type": "string", "minLength": 1, "description": "Resolvable record URL / file#Lstart-Lend handle" } },
                "required": ["url"]
            }
        },
        {
            "name": "fetch_doc_page",
            "description": "Live-fetch the current text of a doc page, but ONLY a url that is already a record in the index (an indexed doc-set page). Use to refresh a record whose stored body is truncated or stale; the live page is cleaned to text. Refuses any url that is not an indexed doc record and any non-public/internal address. Not for discovering new pages: pass a url taken verbatim from a search_index/get_record hit.",
            "inputSchema": {
                "type": "object",
                "properties": { "url": { "type": "string", "minLength": 1, "description": "Exact doc-record url (from a search/get hit) to re-fetch live" } },
                "required": ["url"]
            }
        },
        {
            "name": "goto_definition",
            "description": "Go to a symbol's definition(s) by exact name.",
            "inputSchema": {
                "type": "object",
                "properties": { "name": { "type": "string", "minLength": 1, "description": "Exact symbol name" } },
                "required": ["name"]
            }
        },
        {
            "name": "find_references",
            "description": "Find exact symbol references, optionally scoped to one repo. With limit, truncated indicates more results. context=true reads only returned source lines.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "minLength": 1, "description": "Exact symbol name" },
                    "site": optional_site(),
                    "limit": { "type": "integer", "minimum": 1, "maximum": u32::MAX, "description": "Maximum references to return. Omit for all." },
                    "context": { "type": "boolean", "default": false, "description": "Read each call-site's source line into `text`" }
                },
                "required": ["name"]
            }
        },
        {
            "name": "explore_symbol",
            "description": "Trace a symbol in one call: its definition(s) with full body (kind preserved) plus references (what goto_definition + get_record-per-def + find_references would give). site scopes the reference search. Prefer this over calling goto_definition then find_references separately. max_refs caps returned references (total_references always reports the true count); null = all. context=true reads each reference's call-site source line into `text`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "minLength": 1, "description": "Exact symbol name" },
                    "site": optional_site(),
                    "max_refs": { "type": ["integer", "null"], "minimum": 0, "default": 50, "description": "Cap on returned references; null = all" },
                    "context": { "type": "boolean", "default": false, "description": "Read each reference's call-site source line into `text`" }
                },
                "required": ["name"]
            }
        },
        {
            "name": "get_records",
            "description": "Fetch the complete bodies of several records by url in one call; returns one results envelope with every fetched record. max_chars caps each body (longer bodies truncated with a marker); omit for no cap.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "urls": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 100, "description": "Record urls to fetch full bodies for" },
                    "max_chars": { "type": "integer", "minimum": 1, "description": "Cap each body to this many chars" }
                },
                "required": ["urls"]
            }
        },
        {
            "name": "grep_source",
            "description": "Regex search over raw source text (literal patterns, not indexed symbols); lang and site narrow the scope. For symbol or full-text lookup use search_index instead.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "minLength": 1, "description": "Regex pattern (raw source search)" },
                    "lang": { "type": "string", "description": "Language filter (rust|python|typescript|javascript|go|…)" },
                    "site": optional_site()
                },
                "required": ["pattern"]
            }
        },
        {
            "name": "ast_query",
            "description": "Tree-sitter structural search over raw source. lang is required (python|rust|typescript|javascript|go).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "minLength": 1, "description": "Tree-sitter structural query" },
                    "lang": { "type": "string", "description": "Language (python|rust|typescript|javascript|go)" },
                    "site": optional_site()
                },
                "required": ["query", "lang"]
            }
        },
        {
            "name": "list_repos",
            "description": "List indexed code repos with their symbol counts.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "list_sources",
            "description": "List indexed sources. kind='doc' lists doc sets, 'code' lists repos; omit for all.",
            "inputSchema": {
                "type": "object",
                "properties": { "kind": { "type": "string", "enum": ["code", "doc"], "description": "Filter to doc sets or code repos" } }
            }
        },
        {
            "name": "inspect_schema",
            "description": "Inspect the dq store: tables, views, and their columns.",
            "inputSchema": { "type": "object", "properties": {} }
        }
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_marks_and_caps_by_chars() {
        let out = truncate("abcdef", 3);
        assert!(out.starts_with("abc"));
        assert!(out.contains("truncated to 3 chars"));
    }

    #[test]
    fn definitions_expose_all_tools_with_schemas() {
        let defs = definitions();
        let tools = defs.as_array().expect("definitions is an array");
        assert_eq!(tools.len(), 19);
        for tool in tools {
            assert!(tool.get("name").and_then(Value::as_str).is_some());
            assert!(tool.get("description").and_then(Value::as_str).is_some());
            assert_eq!(tool["inputSchema"]["type"], "object");
            if reader_tool(tool["name"].as_str().unwrap()) {
                assert_eq!(tool["outputSchema"]["type"], "object");
                assert!(tool["outputSchema"]["required"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty()));
            }
        }
    }

    #[test]
    fn reject_invalid_full_limit() {
        assert!(tool_search(&json!({"query":"item","full":true,"max_chars":0})).is_err());
    }

    #[test]
    fn reject_invalid_search_tasks_before_dispatch() {
        for task in [
            json!("--"),
            json!("bad label"),
            json!(4),
            json!("x".repeat(65)),
        ] {
            assert!(tool_search(&json!({"query":"example","task":task})).is_err());
        }
    }

    #[test]
    fn reject_invalid_batches_before_dispatch() {
        assert!(call("recall_records", &json!([]))
            .unwrap_err()
            .0
            .contains("object"));
        let oversized = json!({"queries":["x".repeat(128 * 1024)]});
        assert!(call("scan_index", &oversized)
            .unwrap_err()
            .0
            .contains("128 KiB"));
    }

    #[test]
    fn unknown_tool_is_an_error() {
        assert!(call("nope", &json!({})).is_err());
    }

    #[test]
    fn required_arg_missing_is_an_error() {
        // `get_record` needs a url; absent → error before any engine call.
        assert!(call("get_record", &json!({})).is_err());
    }
}
