//! Thin wrapper over the `dq-sql` engine binary. Every tool runs
//! `dq-sql <op> <args> --json`, so the engine stays the single source of query
//! truth and this server is just the typed MCP surface over it.

use serde_json::Value;
use std::process::Command;

/// Refuse to parse stdout past this size rather than buffering a runaway result
/// set (e.g. an unbounded grep/refs/ast) and doubling it as a JSON tree.
const MAX_OUTPUT_BYTES: usize = 8_000_000;

/// A failed engine call, carrying a message suitable for an MCP tool error.
pub struct EngineError(pub String);

/// Resolve the `dq-sql` binary: explicit override, plugin bin dir, then PATH.
fn dq_sql_bin() -> String {
    if let Ok(path) = std::env::var("DQ_DQ_SQL_BIN") {
        if !path.is_empty() {
            return path;
        }
    }
    if let Ok(root) = std::env::var("CLAUDE_PLUGIN_ROOT") {
        if !root.is_empty() {
            return format!("{root}/bin/dq-sql");
        }
    }
    "dq-sql".to_string()
}

/// dq-sql writes a `note:`-prefixed freshness nudge to stderr; forward it so the
/// recommendation reaches the agent alongside the results.
fn note_from_stderr(stderr: &str) -> Option<String> {
    stderr
        .lines()
        .find(|line| line.starts_with("note:"))
        .map(|line| line.trim().to_string())
}

/// Run `dq-sql <op> <args> --json` and parse stdout into the `{"results": [...]}`
/// envelope, returning it with the freshness note. A non-zero exit, oversize
/// output, or unparseable JSON all surface as `EngineError`.
pub fn run(op: &str, args: &[String]) -> Result<(Value, Option<String>), EngineError> {
    let bin = dq_sql_bin();
    // `--json` is program-controlled and goes before the forwarded args (which carry a
    // `--` end-of-options marker ahead of any user positional), so it is always parsed
    // as a flag and a user value can never be read as `--json`.
    let output = Command::new(&bin)
        .arg(op)
        .arg("--json")
        .args(args)
        .output()
        .map_err(|e| EngineError(format!("dq-sql not found ({bin}): {e} — build it with `make plugin`")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let code = output.status.code().unwrap_or(-1);
        return Err(EngineError(format!("dq-sql {op} failed ({code}): {}", stderr.trim())));
    }
    if output.stdout.len() > MAX_OUTPUT_BYTES {
        return Err(EngineError(format!(
            "dq-sql {op}: output too large ({} bytes > {MAX_OUTPUT_BYTES}) — narrow the query (add site/lang or a smaller limit)",
            output.stdout.len()
        )));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let text = stdout.trim();
    let value: Value = if text.is_empty() {
        serde_json::json!({ "results": [] })
    } else {
        serde_json::from_str(text)
            .map_err(|e| EngineError(format!("dq-sql {op}: output did not match expected schema: {e}")))?
    };
    let note = note_from_stderr(&String::from_utf8_lossy(&output.stderr));
    Ok((value, note))
}

/// Run a query and attach the freshness `note` into the result envelope, matching
/// the shape the Python server emitted (`Results.note`).
pub fn run_with_note(op: &str, args: &[String]) -> Result<Value, EngineError> {
    let (mut value, note) = run(op, args)?;
    if let Value::Object(map) = &mut value {
        map.insert("note".to_string(), note.map(Value::String).unwrap_or(Value::Null));
    }
    Ok(value)
}
