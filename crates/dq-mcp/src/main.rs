//! dq MCP server — a stdio JSON-RPC surface over the `dq-sql` engine.
//!
//! Reads newline-delimited JSON-RPC messages on stdin, dispatches `initialize` /
//! `tools/list` / `tools/call` (+ `ping`), and writes responses on stdout.
//! The tools invoke `dq-sql` for local retrieval, citation and feedback.
//! Only `fetch_doc_page` requests content from an indexed public URL.

mod dq;
mod hints;
mod output;
mod resources;
mod tools;

use dq::EngineError;
use dq_sql::session::Session;
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};

/// MCP protocol version we default to when the client doesn't pin one.
const PROTOCOL_VERSION: &str = "2024-11-05";

const INSTRUCTIONS: &str = "dq is a local code+docs index. Use `scan_index` for several queries, \
`resolve_records` for selected IDs and `get_citations` for sources. After reviewing evidence, \
`annotate_records` saves local ratings and labels. `recall_records` finds them again. \
`search_index` fuses BM25 full-text with \
semantic vectors over docs (mode='lexical' for exact names; kind='code'|'doc' to scope, site=<repo/set> to filter); `get_record` fetches a \
record's full body by url; `fetch_doc_page` re-fetches a doc record's live page (only a url already in \
the index, for a truncated or stale stored body); `goto_definition`/`find_references` are go-to-definition and \
find-references; `grep_source`/`ast_query` are regex and tree-sitter search over raw source; \
`list_repos`/`list_sources` list indexed repos and doc sets; `inspect_schema` inspects the store. Every \
result carries a `note` when a queried source is stale — relay it.";

fn main() {
    if std::env::args_os().skip(1).eq(["--version"]) {
        println!("{} {}", env!("CARGO_BIN_NAME"), env!("CARGO_PKG_VERSION"));
        return;
    }
    if std::env::var_os("DQ_MCP_PROFILE").is_some() && !tools::reader_mode() {
        eprintln!("dq-mcp: unsupported DQ_MCP_PROFILE");
        std::process::exit(2);
    }
    let mut session = Session::default();
    let mut hints = tools::reader_mode().then(hints::Hints::local);
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => {
                write_message(&mut out, &error(Value::Null, -32700, "parse error"));
                continue;
            }
        };
        if let Some(response) = guard(&message, |msg| handle(msg, &mut session, hints.as_mut())) {
            write_message(&mut out, &response);
            if let Some(hints) = &mut hints {
                hints.flush_due();
            }
        }
    }
    if let Some(hints) = &mut hints {
        hints.flush();
    }
}

/// Run `dispatch` under a panic backstop: a panic anywhere in handling one message
/// must not unwind out of the read loop and kill this long-lived server (silencing
/// every later request) — convert it to a JSON-RPC internal error keyed to the
/// request id instead.
fn guard(message: &Value, dispatch: impl FnOnce(&Value) -> Option<Value>) -> Option<Value> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| dispatch(message))) {
        Ok(response) => response,
        Err(_) => {
            let id = message.get("id").cloned().unwrap_or(Value::Null);
            Some(error(id, -32603, "internal error"))
        }
    }
}

fn write_message(out: &mut impl Write, message: &Value) {
    if let Ok(text) = serde_json::to_string(message) {
        let _ = writeln!(out, "{text}");
        let _ = out.flush();
    }
}

/// Dispatch one JSON-RPC message. Returns the response, or `None` for
/// notifications (no `id`) and anything we intentionally don't answer.
fn handle(
    message: &Value,
    session: &mut Session,
    hints: Option<&mut hints::Hints>,
) -> Option<Value> {
    let method = message.get("method").and_then(Value::as_str)?;
    let id = message.get("id").cloned();
    let params = message.get("params").cloned().unwrap_or_else(|| json!({}));

    match method {
        "initialize" => Some(success(id.unwrap_or(Value::Null), initialize(&params))),
        "ping" => Some(success(id.unwrap_or(Value::Null), json!({}))),
        "resources/list" => Some(success(id?, resources::list())),
        "resources/templates/list" => Some(success(id?, resources::templates())),
        "resources/read" => Some(resources::read(id?, &params, session)),
        "tools/list" => Some(success(
            id.unwrap_or(Value::Null),
            json!({ "tools": tools::definitions() }),
        )),
        "tools/call" => Some(tools_call(
            id.unwrap_or(Value::Null),
            &params,
            session,
            hints,
        )),
        // Notifications (initialized, cancelled, …) and unknown notifications: ignore.
        _ if id.is_none() => None,
        other => Some(error(
            id.unwrap_or(Value::Null),
            -32601,
            &format!("method not found: {other}"),
        )),
    }
}

fn initialize(params: &Value) -> Value {
    let version = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or(PROTOCOL_VERSION);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": {}, "resources": {} },
        "serverInfo": { "name": "dq", "version": env!("CARGO_PKG_VERSION") },
        "instructions": if tools::reader_mode() {
            "Search the shared index with search_index, search_pydantic and scan_pydantic. Follow section URLs with get_records and relay freshness notes."
        } else { INSTRUCTIONS },
    })
}

fn tools_call(
    id: Value,
    params: &Value,
    session: &mut Session,
    hints: Option<&mut hints::Hints>,
) -> Value {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return error(id, -32602, "tools/call: missing tool name");
    };
    let empty = json!({});
    let args = params.get("arguments").unwrap_or(&empty);

    // Per MCP, a tool's own failure is a result with isError=true, not a
    // protocol-level error — the model sees the message and can adapt.
    let start = std::time::Instant::now();
    let reply = tools::dispatch(session, name, args).and_then(|result| {
        let structured = tools::reader_tool(name);
        if structured && !result.is_object() {
            return Err(EngineError(format!("{name}: expected a result object")));
        }
        let text = tools::encode(&result)?;
        if let Some(hints) = hints {
            hints.record(name, &result);
        }
        Ok((text, structured.then_some(result)))
    });
    match reply {
        Ok((text, structured)) => {
            let mut reply = json!({
                "content": [{ "type": "text" }],
                "isError": false,
                "_meta":{"dq_worker_us":start.elapsed().as_micros() as u64,
                         "dq_cache_hit":name=="search_index" && session.cache_hit()},
            });
            // Move both representations into the reply without cloning large bodies.
            reply["content"][0]["text"] = Value::String(text);
            if let Some(value) = structured {
                reply["structuredContent"] = value;
            }
            success(id, reply)
        }
        Err(EngineError(message)) => success(
            id,
            json!({
                "content": [{ "type": "text", "text": message }],
                "isError": true,
            }),
        ),
    }
}

fn success(id: Value, result: Value) -> Value {
    let mut response = json!({ "jsonrpc": "2.0", "id": id });
    response["result"] = result;
    response
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn handle(message: &Value) -> Option<Value> {
        super::handle(message, &mut Session::default(), None)
    }

    #[test]
    fn initialize_echoes_protocol_and_advertises_tools() {
        let req = json!({"jsonrpc":"2.0","id":1,"method":"initialize",
            "params":{"protocolVersion":"2025-06-18"}});
        let resp = handle(&req).expect("initialize responds");
        assert_eq!(resp["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(resp["result"]["serverInfo"]["name"], "dq");
        assert!(resp["result"]["capabilities"]["tools"].is_object());
    }

    #[test]
    fn tools_list_returns_the_full_set() {
        let resp = handle(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})).unwrap();
        assert_eq!(resp["result"]["tools"].as_array().unwrap().len(), 19);
    }

    #[test]
    fn notifications_get_no_response() {
        // No id → notification → silently consumed.
        assert!(handle(&json!({"jsonrpc":"2.0","method":"notifications/initialized"})).is_none());
    }

    #[test]
    fn unknown_method_with_id_is_a_jsonrpc_error() {
        let resp = handle(&json!({"jsonrpc":"2.0","id":9,"method":"bogus"})).unwrap();
        assert_eq!(resp["error"]["code"], -32601);
    }

    #[test]
    fn guard_turns_a_dispatch_panic_into_an_internal_error_not_a_crash() {
        let msg = json!({"jsonrpc":"2.0","id":7,"method":"x"});
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {})); // keep the expected panic out of test output
        let resp = guard(&msg, |_| panic!("boom")).expect("a panic yields a response");
        std::panic::set_hook(prev);
        assert_eq!(resp["error"]["code"], -32603);
        assert_eq!(resp["id"], 7, "the error is keyed to the request id");
    }
}
