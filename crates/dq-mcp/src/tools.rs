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

/// Advertise only the tools and fields supported by the active profile.
pub fn definitions() -> Vec<rmcp::model::Tool> {
    use crate::{input::*, output::*};
    use rmcp::{
        handler::server::tool::schema_for_input,
        model::{Tool, ToolAnnotations},
    };

    enum Effect {
        LocalRead,
        LiveFetch,
        FeedbackUpsert,
    }
    use Effect::*;

    fn tool<T: schemars::JsonSchema + 'static>(
        effect: Effect,
        name: &'static str,
        description: &'static str,
    ) -> Tool {
        // Reads may maintain private cache entries or refresh hints, but only
        // feedback replaces user data. Identical feedback is a no-op.
        let write = matches!(effect, FeedbackUpsert);
        let annotations = ToolAnnotations::new()
            .read_only(!write)
            .destructive(write)
            .idempotent(true)
            .open_world(matches!(effect, LiveFetch));
        Tool::new(
            name,
            description,
            schema_for_input::<T>().expect("object tool input"),
        )
        .with_annotations(annotations)
    }

    let reader = reader_mode();
    let mut tools = Vec::new();
    tools.push(
        tool::<ScanPydantic>(
            LocalRead,
            "scan_pydantic",
            "Check several Pydantic names, topics or section URLs in one local snapshot. checks \
            follows input order. hit is a zero-based index into deduplicated results. fast \
            misses mean no direct match. auto also tries hybrid search, which can suggest \
            unrelated results. omitted means budget exhausted. follow expands one fresh graph \
            target per result breadth-first. Batch selected URLs with get_records for full \
            evidence.",
        )
        .with_output_schema::<Report<'static>>(),
    );
    tools.push(
        tool::<SearchPydantic>(
            LocalRead,
            "search_pydantic",
            "Look up Pydantic AI, Graph, Harness and related docs offline. Pass a symbol or \
            question, docs/ to browse the tree, a returned branch path ending in / to descend, \
            or a section URL to open it. Auto tries topic paths, exact headings, qualified API \
            paths, then hybrid search. Results give real section-relative lines and next_url. \
            Set related=5 to predict useful next sections from the first hit. Follow \
            graph.suggestions URLs to traverse relationships. Batch missing sections with \
            get_records. Branch counts include descendants. total counts matching sections at \
            this level for browsing.",
        )
        .with_output_schema::<Lookup>(),
    );
    if !reader {
        tools.push(tool::<ScanIndex>(
            LocalRead,
            "scan_index",
            "Batch local code and docs searches. checks follows query order. Its hit indexes the \
            deduplicated results array from zero. miss means no result, omitted means the byte \
            budget was exhausted. Resolve selected IDs for evidence.",
        ));
        tools.push(tool::<ResolveRecords>(
            LocalRead,
            "resolve_records",
            "Fetch current indexed text by ID. Check status, revision and truncation before using \
            a record as evidence.",
        ));
        tools.push(tool::<GetCitations>(
            LocalRead,
            "get_citations",
            "Resolve record IDs into citations without fetching record bodies. Check the revision \
            against your evidence.",
        ));
        tools.push(tool::<AnnotateRecords>(
            FeedbackUpsert,
            "annotate_records",
            "Save local task-specific feedback after checking records. Use their exact IDs and \
            revisions. Rate usefulness from 1 (low) to 5 (high). Reserve verified for evidence \
            you tested. Never put sensitive information in labels.",
        ));
        tools.push(tool::<RecallRecords>(
            LocalRead,
            "recall_records",
            "Find local annotations by task, tag or alias. Verify current source text before \
            relying on a saved annotation.",
        ));
    }
    let search = tool::<SearchIndex>(
        LocalRead,
        "search_index",
        "Search indexed symbols and docs. Use task to apply matching local feedback. Results \
            include id and revision for citations and annotation. mode='hybrid' (default) fuses \
            BM25 with semantic vector search over doc records, so a paraphrase finds the page \
            that names it differently; 'lexical' is BM25 only (exact names and identifiers); \
            'vector' is semantic only. Code symbols are always matched lexically, and every mode \
            falls back to lexical when no vectors are stored; the result's `mode` says which \
            ran. kind='code'|'doc' scopes; site filters to one repo/doc set; category filters \
            docs by llms.txt section. limit/offset paginate (offset skips leading matches); \
            `total` counts all lexical matches or estimates the pool size for vector and hybrid \
            modes. Pass full=true to get each truncated hit's complete `body` inline (no \
            follow-up `get_record`); otherwise, if a hit's `truncated` is true, call \
            `get_record` with its url. With full=true, max_chars caps each fetched body (capped \
            hits keep truncated=true).",
    )
    .with_output_schema::<Search>();
    tools.push(if reader {
        search.with_input_schema::<ReaderSearch>()
    } else {
        search
    });
    let get_record = tool::<GetRecord>(
        LocalRead,
        "get_record",
        "Fetch the complete body of a record by its exact url (from a search hit).",
    );
    tools.push(if reader {
        get_record.with_output_schema::<Rows<FullRecord<NoHandle>>>()
    } else {
        get_record.with_output_schema::<Rows<FullRecord>>()
    });
    tools.push(
        tool::<FetchDocPage>(
            LiveFetch,
            "fetch_doc_page",
            "Live-fetch the current text of a doc page, but ONLY a url that is already a record \
            in the index (an indexed doc-set page). Use to refresh a record whose stored body is \
            truncated or stale; the live page is cleaned to text. Refuses any url that is not an \
            indexed doc record and any non-public/internal address. Not for discovering new \
            pages: pass a url taken verbatim from a search_index/get_record hit.",
        )
        .with_output_schema::<Rows<Document>>(),
    );
    tools.push(
        tool::<GotoDefinition>(
            LocalRead,
            "goto_definition",
            "Go to a symbol's definition(s) by exact name.",
        )
        .with_output_schema::<Rows<Definition>>(),
    );
    tools.push(
        tool::<FindReferences>(
            LocalRead,
            "find_references",
            "Find exact symbol references, optionally scoped to one repo. With limit, truncated \
            indicates more results. context=true reads only returned source lines.",
        )
        .with_output_schema::<References>(),
    );
    let explore_symbol = tool::<ExploreSymbol>(
        LocalRead,
        "explore_symbol",
        "Trace a symbol in one call: its definition(s) with full body (kind preserved) plus \
            references (what goto_definition + get_record-per-def + find_references would give). \
            site scopes the reference search. Prefer this over calling goto_definition then \
            find_references separately. max_refs caps returned references (total_references \
            always reports the true count); null = all. context=true reads each reference's \
            call-site source line into `text`.",
    );
    tools.push(if reader {
        explore_symbol.with_output_schema::<Explore<Definition>>()
    } else {
        explore_symbol.with_output_schema::<Explore<FullRecord>>()
    });
    let get_records = tool::<GetRecords>(
        LocalRead,
        "get_records",
        "Fetch the complete bodies of several records by url in one call; returns one results \
            envelope with every fetched record. max_chars caps each body (longer bodies \
            truncated with a marker); omit for no cap.",
    );
    tools.push(if reader {
        get_records.with_output_schema::<Rows<FullRecord<NoHandle>>>()
    } else {
        get_records.with_output_schema::<Rows<FullRecord>>()
    });
    tools.push(
        tool::<GrepSource>(
            LocalRead,
            "grep_source",
            "Regex search over raw source text (literal patterns, not indexed symbols); lang and \
            site narrow the scope. For symbol or full-text lookup use search_index instead.",
        )
        .with_output_schema::<Rows<Hit>>(),
    );
    tools.push(
        tool::<AstQuery>(
            LocalRead,
            "ast_query",
            "Tree-sitter structural search over raw source. lang is required \
            (python|rust|typescript|javascript|go).",
        )
        .with_output_schema::<Rows<Hit>>(),
    );
    tools.push(
        tool::<Empty>(
            LocalRead,
            "list_repos",
            "List indexed code repos with their symbol counts.",
        )
        .with_output_schema::<Rows<RepoInfo>>(),
    );
    let list_sources = tool::<ListSources>(
        LocalRead,
        "list_sources",
        "List indexed sources. kind='doc' lists doc sets, 'code' lists repos; omit for all.",
    );
    tools.push(if reader {
        list_sources.with_output_schema::<Rows<SourceInfo>>()
    } else {
        list_sources.with_output_schema::<Rows<RepoInfo>>()
    });
    tools.push(
        tool::<Empty>(
            LocalRead,
            "inspect_schema",
            "Inspect the dq store: tables, views, and their columns.",
        )
        .with_output_schema::<Rows<SchemaObject>>(),
    );
    tools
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
        let defs = json!(definitions());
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
