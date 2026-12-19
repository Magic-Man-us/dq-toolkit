//! Thin wrapper over the `dq-sql` engine binary. Every tool runs
//! `dq-sql <op> <args> --json`, so the engine stays the single source of query
//! truth and this server is just the typed MCP surface over it.

use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// Refuse to parse stdout past this size rather than buffering a runaway result
/// set (e.g. an unbounded grep/refs/ast) and doubling it as a JSON tree.
const MAX_OUTPUT_BYTES: usize = 8_000_000;

/// A failed engine call, carrying a message suitable for an MCP tool error.
pub struct EngineError(pub String);

/// Resolve the `dq-sql` binary: `$DQ_DQ_SQL_BIN`, then the `dq-sql` built alongside this
/// server, then the plugin's data and root `bin/` dirs, then PATH. The binaries are always
/// built and installed together, so the sibling covers every layout: a marketplace install
/// builds into `$CLAUDE_PLUGIN_DATA/bin`, while `make deploy` and a checkout use `bin/`.
fn dq_sql_bin() -> String {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let sibling = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("dq-sql")));
    resolve_dq_sql(
        env("DQ_DQ_SQL_BIN"),
        sibling,
        env("CLAUDE_PLUGIN_DATA"),
        env("CLAUDE_PLUGIN_ROOT"),
        |p| p.is_file(),
    )
}

/// The first existing candidate, in [`dq_sql_bin`]'s order. An explicit override is used
/// as given; the rest must exist, so a missing dir falls through instead of failing.
fn resolve_dq_sql(
    explicit: Option<String>,
    sibling: Option<PathBuf>,
    data: Option<String>,
    root: Option<String>,
    exists: impl Fn(&Path) -> bool,
) -> String {
    if let Some(path) = explicit {
        return path;
    }
    let dirs = [data, root]
        .into_iter()
        .flatten()
        .map(|d| Path::new(&d).join("bin").join("dq-sql"));
    sibling
        .into_iter()
        .chain(dirs)
        .find(|p| exists(p))
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "dq-sql".to_string())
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
        .map_err(|e| {
            EngineError(format!(
                "dq-sql not found ({bin}): {e} — build it with `make plugin`"
            ))
        })?;

    decode_output(op, output)
}

/// Structured arguments stay off the command line. The engine validates its
/// request contract and includes any freshness note in its response budget.
pub fn run_json(op: &str, args: &Value) -> Result<Value, EngineError> {
    if !args.is_object() {
        return Err(EngineError("expected an arguments object".into()));
    }
    let input = serde_json::to_vec(args).map_err(|e| EngineError(e.to_string()))?;
    if input.len() > 128 * 1024 {
        return Err(EngineError("request exceeds 128 KiB".into()));
    }
    let mut child = Command::new(dq_sql_bin())
        .args([op, "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| EngineError(format!("cannot start dq-sql {op}: {e}")))?;
    let sent = child.stdin.take().expect("piped stdin").write_all(&input);
    let output = child
        .wait_with_output()
        .map_err(|e| EngineError(format!("dq-sql {op}: {e}")))?;
    let (value, _) = decode_output(op, output)?;
    sent.map_err(|e| EngineError(format!("dq-sql {op} input: {e}")))?;
    Ok(value)
}

fn decode_output(op: &str, output: Output) -> Result<(Value, Option<String>), EngineError> {
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let code = output.status.code().unwrap_or(-1);
        return Err(EngineError(format!(
            "dq-sql {op} failed ({code}): {}",
            stderr.trim()
        )));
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
        serde_json::from_str(text).map_err(|e| {
            EngineError(format!(
                "dq-sql {op}: output did not match expected schema: {e}"
            ))
        })?
    };
    let note = note_from_stderr(&String::from_utf8_lossy(&output.stderr));
    Ok((value, note))
}

/// Run a query and attach the freshness `note` into the result envelope, matching
/// the shape the Python server emitted (`Results.note`).
pub fn run_with_note(op: &str, args: &[String]) -> Result<Value, EngineError> {
    let (mut value, note) = run(op, args)?;
    if let Value::Object(map) = &mut value {
        map.insert(
            "note".to_string(),
            note.map(Value::String).unwrap_or(Value::Null),
        );
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only<'a>(existing: &'a [&'a str]) -> impl Fn(&Path) -> bool + 'a {
        move |p| existing.iter().any(|e| Path::new(e) == p)
    }

    #[test]
    fn a_marketplace_install_finds_dq_sql_in_the_data_dir_not_the_root() {
        // Root bin/ is gitignored, so a marketplace copy has none; the build is in DATA/bin.
        let bin = resolve_dq_sql(
            None,
            Some(PathBuf::from("/data/bin/dq-sql")),
            Some("/data".into()),
            Some("/root".into()),
            only(&["/data/bin/dq-sql"]),
        );
        assert_eq!(bin, "/data/bin/dq-sql");
        // Even if this server ran from somewhere else, the data dir still wins over a missing root.
        let bin = resolve_dq_sql(
            None,
            None,
            Some("/data".into()),
            Some("/root".into()),
            only(&["/data/bin/dq-sql"]),
        );
        assert_eq!(bin, "/data/bin/dq-sql");
    }

    #[test]
    fn the_sibling_binary_comes_first_and_an_override_beats_everything() {
        let all = only(&["/here/dq-sql", "/data/bin/dq-sql", "/root/bin/dq-sql"]);
        let pick = |explicit: Option<String>| {
            resolve_dq_sql(
                explicit,
                Some(PathBuf::from("/here/dq-sql")),
                Some("/data".into()),
                Some("/root".into()),
                &all,
            )
        };
        assert_eq!(pick(None), "/here/dq-sql");
        assert_eq!(pick(Some("/custom/dq-sql".into())), "/custom/dq-sql");
    }

    #[test]
    fn a_checkout_uses_root_bin_and_nothing_found_falls_back_to_path() {
        let bin = resolve_dq_sql(
            None,
            None,
            None,
            Some("/root".into()),
            only(&["/root/bin/dq-sql"]),
        );
        assert_eq!(bin, "/root/bin/dq-sql");
        assert_eq!(resolve_dq_sql(None, None, None, None, only(&[])), "dq-sql");
    }
}
