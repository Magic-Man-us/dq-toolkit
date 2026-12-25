#[path = "dq-sql/feedback.rs"]
mod feedback;
use dq_engine::paths::{db_path, repo_cache_dir};
use dq_sql::session;
use dq_sql::{db, index, query, vectors};

use std::path::PathBuf;

fn checked<T>(r: Result<T, impl std::fmt::Display>) -> T {
    r.unwrap_or_else(|e| {
        eprintln!("dq-sql: {e}");
        std::process::exit(1)
    })
}

fn main() {
    if std::env::args_os().skip(1).eq(["--version"]) {
        println!("{} {}", env!("CARGO_BIN_NAME"), env!("CARGO_PKG_VERSION"));
        return;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        usage();
        std::process::exit(1);
    }
    // `--json` is honored only before a `--`; a `--json` that arrives as a positional
    // value (after the end-of-options marker) must not flip the output mode.
    let opts_end = args.iter().position(|a| a == "--").unwrap_or(args.len());
    let json = args[..opts_end].iter().any(|a| a == "--json");

    match args[0].as_str() {
        "index" => cmd_index(&args[1..]),
        "rebuild" => cmd_rebuild(&args[1..]),
        "embed" if args[1..] == ["--projection"] => {
            checked(dq_store::projection::consume(
                &mut open_db(),
                std::io::stdin().lock(),
            ));
        }
        "embed" if args.len() == 1 => cmd_embed(),
        "embed" => {
            eprintln!("Usage: dq-sql embed [--projection]");
            std::process::exit(2);
        }
        "def" => cmd_def(&args[1..], json),
        "refs" => cmd_refs(&args[1..], json),
        op @ ("get-citations" | "resolve-records" | "annotate-records" | "recall-records"
        | "scan-index") => checked(feedback::run(op, &args[1..])),
        op @ ("pydantic" | "scan-pydantic") => {
            let mut session = session::Session::default();
            println!(
                "{}",
                checked(session.pydantic(&args[1..], op == "scan-pydantic"))
            );
        }
        "search" => cmd_search(&args[1..], json),
        "get" => cmd_get(&args[1..], json),
        "fetch" => cmd_fetch(&args[1..], json),
        "grep" => cmd_grep(&args[1..], json),
        "ast" => cmd_ast(&args[1..], json),
        "export" => cmd_export(&args[1..]),
        "import" => cmd_import(args.get(1).map(|s| s.as_str())),
        "schema" => cmd_schema(json),
        "manifest" | "info" => cmd_manifest(json),
        "sources" => cmd_sources(json, &args[1..]),
        "help" | "-h" | "--help" => usage(),
        other => {
            eprintln!("dq-sql: unknown command '{other}'");
            usage();
            std::process::exit(1);
        }
    }
}

fn open_db() -> rusqlite::Connection {
    db::open(&db_path()).unwrap_or_else(|e| {
        eprintln!("dq-sql: cannot open {}: {e}", db_path().display());
        std::process::exit(1);
    })
}

fn query_or_exit<T>(r: rusqlite::Result<T>, ctx: &str) -> T {
    r.unwrap_or_else(|e| {
        eprintln!("dq-sql {ctx}: {e}");
        std::process::exit(1);
    })
}

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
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

fn cmd_index(args: &[String]) {
    if let [flag] = args {
        if flag == "--init-snapshot-stage" {
            let path = db_path();
            if let Err(e) = std::fs::create_dir_all(dq_engine::paths::data_dir())
                .and_then(|_| std::fs::File::create_new(&path))
            {
                eprintln!("Cannot create fresh snapshot stage: {e}");
                std::process::exit(1);
            }
            let conn = query_or_exit(rusqlite::Connection::open(path), "open stage");
            query_or_exit(db::migrate(&conn), "initialize snapshot stage");
            return;
        }
    }
    if args.iter().any(|arg| {
        matches!(
            arg.as_str(),
            "--snapshot"
                | "--revision"
                | "--retire-snapshot"
                | "--cached-repo"
                | "--publish-snapshots"
                | "--init-snapshot-stage"
        )
    }) {
        let trees = || {
            std::env::var_os("DQ_SNAPSHOT_ROOT")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    eprintln!("dq-sql index: set DQ_SNAPSHOT_ROOT to the absolute trees directory");
                    std::process::exit(1);
                })
        };
        match args {
            [flag, path] if flag == "--publish-snapshots" => {
                let mut conn =
                    query_or_exit(db::open_current(&db_path()), "open snapshot destination");
                query_or_exit(
                    index::publish_snapshots(&mut conn, &trees(), path.as_ref()),
                    "index --publish-snapshots",
                );
            }
            [flag, dir] if flag == "--cached-repo" => {
                let n = query_or_exit(
                    index::index_cached_repo(&mut open_db(), dir.as_ref()),
                    "index --cached-repo",
                );
                eprintln!("dq-sql index: {dir} — {n} symbols");
            }
            [flag, dir, rev, sha] if flag == "--snapshot" && rev == "--revision" => {
                let n = query_or_exit(
                    index::index_snapshot(&mut open_db(), &trees(), dir.as_ref(), sha),
                    "index --snapshot",
                );
                eprintln!("dq-sql index: {dir} at {sha} — {n} symbols");
            }
            [flag, dir] if flag == "--retire-snapshot" => {
                query_or_exit(
                    index::retire_snapshot(&mut open_db(), &trees(), dir.as_ref()),
                    "index --retire-snapshot",
                );
                eprintln!("dq-sql index: retired {dir}");
            }
            _ => {
                eprintln!("Usage: dq-sql index --cached-repo <dir> | --snapshot <dir> --revision <sha> | --retire-snapshot <dir>");
                std::process::exit(1);
            }
        }
        return;
    }
    let mut conn = open_db();
    if let Some(dir) = flag(args, "--repo") {
        match index::index_one(&mut conn, &PathBuf::from(dir)) {
            Ok((repo, n)) => eprintln!("dq-sql index: {repo} — {n} symbols"),
            Err(e) => {
                eprintln!("dq-sql index --repo failed: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    let root = flag(args, "--root")
        .map(PathBuf::from)
        .unwrap_or_else(repo_cache_dir);
    match index::index_all(&mut conn, &root) {
        Ok(s) => eprintln!(
            "dq-sql index: {} indexed, {} unchanged, {} removed",
            s.indexed, s.skipped, s.removed
        ),
        Err(e) => {
            eprintln!("dq-sql index failed: {e}");
            std::process::exit(1);
        }
    }
}

fn cmd_rebuild(args: &[String]) {
    if let Some(mut worker) = checked(dq_engine::worker::command("dq_sync")) {
        worker.arg("rebuild");
        let docs_only = args.iter().any(|a| a == "--docs-only");
        let options: Vec<_> = args
            .iter()
            .filter(|a| *a != "--docs-only")
            .map(String::as_str)
            .collect();
        match options.as_slice() {
            [] => {
                if let Some(root) = std::env::var_os("DQ_DOCS_ROOT").filter(|p| !p.is_empty()) {
                    worker.arg("--docs-root").arg(root);
                }
            }
            ["--docs-root", root] if !root.is_empty() && !root.starts_with('-') => {
                worker.args(&options);
            }
            _ => {
                eprintln!("Usage: dq-sql rebuild [--docs-only] [--docs-root <dir>]");
                std::process::exit(2);
            }
        }
        let status = checked(worker.status().map_err(|e| format!("rebuild: {e}")));
        if !status.success() {
            std::process::exit(status.code().unwrap_or(1));
        }
        if !docs_only {
            cmd_index(&[]);
        }
        return;
    }
    let mut conn = open_db();
    let stats = if args.iter().any(|a| a == "--docs-only") {
        index::IndexStats::default()
    } else {
        query_or_exit(
            index::index_all(&mut conn, &repo_cache_dir()),
            "rebuild(code)",
        )
    };
    let root = dq_sql::docs::docs_root(flag(args, "--docs-root"));
    match dq_sql::docs::load_docsets(&mut conn, &root) {
        Ok(n) => {
            eprintln!(
                "rebuild: {} repos indexed, {} unchanged; {} standalone doc records from {}",
                stats.indexed,
                stats.skipped,
                n,
                root.display()
            );
            // Vectors are an addition to BM25, not a requirement: a model that can't
            // load leaves lexical search intact, so this warns instead of failing.
            if let Err(e) = dq_sql::docs::embed_rebuild(&mut conn, &root) {
                eprintln!("rebuild: doc vectors skipped — {e}; search stays lexical");
            }
        }
        Err(e) => {
            eprintln!(
                "rebuild: code indexed ({} repos) but docs failed: {e}",
                stats.indexed
            );
            eprintln!("  (set --docs-root <dq-toolkit checkout> or $DQ_DOCS_ROOT)");
            std::process::exit(1);
        }
    }
}

/// Give every doc record a vector (see `dq_sql::vectors::sync`) and report the counts.
fn embed_docs(conn: &mut rusqlite::Connection) -> Result<(), String> {
    let emb = vectors::Embedder::load()?;
    let s = vectors::sync(conn, emb.id(), Some(&emb)).map_err(|e| e.to_string())?;
    eprintln!(
        "embed: {} doc vectors via {} — {} embedded, {} from cache, {} already present",
        s.present + s.cached + s.embedded,
        emb.id(),
        s.embedded,
        s.cached,
        s.present
    );
    Ok(())
}

fn cmd_embed() {
    let mut conn = open_db();
    if let Err(e) = embed_docs(&mut conn) {
        eprintln!("dq-sql embed: {e}");
        std::process::exit(1);
    }
}

fn print_table(headers: &[&str], rows: &[Vec<String>]) {
    let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count()).collect();
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            if i < widths.len() {
                let w = cell.chars().count();
                if w > widths[i] {
                    widths[i] = w;
                }
            }
        }
    }
    let render = |cells: &[String]| -> String {
        cells
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let w = widths.get(i).copied().unwrap_or(0);
                let pad = w.saturating_sub(c.chars().count());
                format!("{c}{}", " ".repeat(pad))
            })
            .collect::<Vec<_>>()
            .join("  ")
    };
    let header_cells: Vec<String> = headers.iter().map(|h| (*h).to_string()).collect();
    println!("{}", render(&header_cells));
    println!(
        "{}",
        widths
            .iter()
            .map(|w| "-".repeat(*w))
            .collect::<Vec<_>>()
            .join("  ")
    );
    for row in rows {
        println!("{}", render(row));
    }
}

fn output(
    json: bool,
    headers: &[&str],
    json_rows: &[serde_json::Value],
    table_rows: &[Vec<String>],
) {
    if json {
        println!(
            "{}",
            serde_json::to_string(&serde_json::json!({"results": json_rows})).unwrap_or_default()
        );
    } else {
        print_table(headers, table_rows);
    }
}

fn cmd_def(args: &[String], json: bool) {
    let name = positional_args(args).into_iter().next().map(str::to_string);
    let name = match name {
        Some(n) => n,
        None => {
            eprintln!("usage: dq-sql def <name>");
            std::process::exit(1);
        }
    };
    let conn = open_db();
    let rows = query_or_exit(query::def(&conn, &name), "def");
    let json_rows: Vec<serde_json::Value> = rows
        .iter()
        .map(|d| {
            serde_json::json!({
                "name": name, "repo": d.repo, "path": d.path, "lang": d.lang,
                "url": format!("{}#L{}-L{}", d.path, d.line, d.end_line), "kind": d.kind,
            })
        })
        .collect();
    let table_rows: Vec<Vec<String>> = rows
        .iter()
        .map(|d| {
            vec![
                d.repo.clone(),
                d.path.clone(),
                d.lang.clone(),
                d.kind.clone(),
                format!("{}-{}", d.line, d.end_line),
            ]
        })
        .collect();
    output(
        json,
        &["repo", "path", "lang", "kind", "lines"],
        &json_rows,
        &table_rows,
    );
    let repos: Vec<String> = rows.iter().map(|d| d.repo.clone()).collect();
    if let Some(note) = query::freshness_note(&conn, &repos) {
        eprintln!("{note}");
    }
}

fn cmd_refs(args: &[String], json: bool) {
    let name = positional_args(args).into_iter().next().map(str::to_string);
    let name = match name {
        Some(n) => n,
        None => {
            eprintln!("usage: dq-sql refs <name> [--site r] [--limit n]");
            std::process::exit(1);
        }
    };
    let mut options = args.iter().take_while(|a| *a != "--");
    let context = options.clone().any(|a| a == "--context");
    let limit = if options.any(|a| a == "--limit") {
        Some(checked(
            options
                .next()
                .and_then(|s| s.parse().ok())
                .ok_or("--limit must be a positive 32-bit integer"),
        ))
    } else {
        None
    };
    let conn = open_db();
    let (rows, truncated) = query_or_exit(
        query::refs_page(&conn, &name, flag(args, "--site"), context, limit),
        "refs",
    );
    let json_rows: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            let mut obj = serde_json::json!({
                "name": name, "repo": r.repo, "path": r.path, "line": r.line, "col": r.col,
            });
            if let Some(text) = &r.text {
                obj["text"] = serde_json::Value::String(text.clone());
            }
            obj
        })
        .collect();
    let table_rows: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            vec![
                r.repo.clone(),
                r.path.clone(),
                r.line.to_string(),
                r.col.to_string(),
                r.text.clone().unwrap_or_default(),
            ]
        })
        .collect();
    if json && limit.is_some() {
        println!(
            "{}",
            serde_json::json!({"results":json_rows, "truncated":truncated})
        );
    } else {
        output(
            json,
            &["repo", "path", "line", "col", "text"],
            &json_rows,
            &table_rows,
        );
        if truncated {
            eprintln!("More references available. Increase or omit --limit to see them.");
        }
    }
    let repos: Vec<String> = rows.iter().map(|r| r.repo.clone()).collect();
    if let Some(note) = query::freshness_note(&conn, &repos) {
        eprintln!("{note}");
    }
}

fn cmd_search(args: &[String], json: bool) {
    let query_str = positional_args(args).join(" ");
    if query_str.is_empty() {
        eprintln!(
            "usage: dq-sql search <query> [--site r] [--mode lexical|hybrid|vector] [-k n] [--offset n]"
        );
        std::process::exit(1);
    }
    let opts = &args[..args.iter().position(|a| a == "--").unwrap_or(args.len())];
    let full = opts.iter().any(|a| a == "--full");
    let cap = opts.iter().any(|a| a == "--max-chars");
    if (full && !json) || (cap && !full) {
        eprintln!("dq-sql: use --json --full [--max-chars N]");
        std::process::exit(1);
    }
    let max_chars = if cap {
        Some(
            flag(opts, "--max-chars")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0),
        )
    } else {
        None
    };
    let limit = flag(args, "-k")
        .or_else(|| flag(args, "--limit"))
        .and_then(|s| s.parse().ok())
        .unwrap_or(5);
    let offset = flag(args, "--offset")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let option = |name| flag(args, name).map(str::to_owned);
    let request = session::Search {
        query: query_str,
        mode: option("--mode"),
        site: option("--site"),
        kind: option("--kind"),
        category: option("--category"),
        task: option("--task"),
        limit: Some(limit),
        offset: Some(offset),
        full,
        hierarchical: opts.iter().any(|s| s == "--hierarchical"),
        rerank: opts.iter().any(|s| s == "--rerank"),
        max_chars,
    };
    let page = checked(session::search_once(&open_db(), &request, json));
    if json {
        println!("{}", page.json());
    } else {
        let hits = &page.hits;
        let table_rows: Vec<Vec<String>> = hits
            .iter()
            .map(|h| {
                vec![
                    h.repo.clone(),
                    h.path.clone(),
                    h.lang.clone(),
                    h.signature.clone(),
                    h.snippet.clone(),
                ]
            })
            .collect();
        print_table(
            &["repo", "path", "lang", "signature", "snippet"],
            &table_rows,
        );
    }
    if let Some(note) = page.note {
        eprintln!("{note}");
    }
}

fn cmd_get(args: &[String], json: bool) {
    let url = positional_args(args)
        .into_iter()
        .next()
        .unwrap_or_default()
        .to_string();
    if url.is_empty() {
        eprintln!("usage: dq-sql get <url>");
        std::process::exit(1);
    }
    let conn = open_db();
    let recs = query_or_exit(query::get(&conn, &url), "get");
    if json {
        feedback::remember(
            recs.iter()
                .map(|h| (&h.handle, h.repo.as_str(), h.url.as_str())),
        );
    }
    let json_rows: Vec<_> = recs.iter().map(|r| serde_json::json!(r)).collect();
    let table_rows: Vec<Vec<String>> = recs
        .iter()
        .map(|r| vec![r.repo.clone(), r.path.clone(), r.body.clone()])
        .collect();
    output(json, &["repo", "path", "body"], &json_rows, &table_rows);
}

/// Live-fetch a doc page — but only a URL that is already a record in the index. A code
/// record's url is a `file#Lstart-Lend` handle, never http(s), so requiring both an
/// http(s) scheme and an exact store hit restricts fetches to indexed doc-set URLs. The
/// SSRF guard (private/loopback/link-local refusal, redirect re-validation) lives in the
/// engine fetch. Returns the live page cleaned to text, for refreshing a truncated or
/// stale indexed body.
fn cmd_fetch(args: &[String], json: bool) {
    let url = positional_args(args)
        .into_iter()
        .next()
        .unwrap_or_default()
        .to_string();
    if url.is_empty() {
        eprintln!("usage: dq-sql fetch <url>");
        std::process::exit(1);
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        eprintln!("fetch: refused — not an http(s) URL: {url}");
        std::process::exit(1);
    }
    let conn = open_db();
    let recs = query_or_exit(query::get(&conn, &url), "fetch");
    if recs.is_empty() {
        eprintln!("fetch: refused — {url} is not a record in the dq index");
        std::process::exit(1);
    }
    let body = match dq_engine::fetch::fetch_clean(&url) {
        Ok(body) => body,
        Err(e) => {
            eprintln!("fetch: {e}");
            std::process::exit(1);
        }
    };
    let json_rows = vec![serde_json::json!({ "url": url, "body": body })];
    let table_rows = vec![vec![url.clone(), body.clone()]];
    output(json, &["url", "body"], &json_rows, &table_rows);
}

// helper: is this token the VALUE of a preceding flag (so it's not part of the query)
/// The positional (non-flag) tokens. Known value-flags are consumed with their value
/// and boolean flags dropped, all by index — so a query/pattern token that starts with
/// `-` (e.g. `->`) is kept, and a query word that happens to equal a flag's value isn't
/// mistaken for that value. Unknown `-`-prefixed tokens are treated as positional.
fn positional_args(args: &[String]) -> Vec<&str> {
    const VALUE_FLAGS: &[&str] = &[
        "--site",
        "-k",
        "--limit",
        "--lang",
        "--kind",
        "--category",
        "--offset",
        "--mode",
        "--task",
        "--max-chars",
    ];
    const BOOL_FLAGS: &[&str] = &[
        "--json",
        "--context",
        "--full",
        "--rerank",
        "--hierarchical",
    ];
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

fn cmd_grep(args: &[String], json: bool) {
    let pat = positional_args(args).into_iter().next().map(str::to_string);
    let pat = match pat {
        Some(p) => p,
        None => {
            eprintln!("usage: dq-sql grep <regex> [--lang L] [--site r] [-k n]");
            std::process::exit(1);
        }
    };
    let limit = flag(args, "-k")
        .or_else(|| flag(args, "--limit"))
        .and_then(|s| s.parse().ok())
        .unwrap_or(50);
    let conn = open_db();
    let roots = query_or_exit(query::repo_roots(&conn), "grep");
    match dq_scan::rawsearch::grep(
        &roots,
        &pat,
        flag(args, "--lang"),
        flag(args, "--site"),
        limit,
    ) {
        Ok(hits) => emit_hits(json, &hits),
        Err(e) => {
            eprintln!("dq-sql: invalid regex: {e}");
            std::process::exit(1);
        }
    }
}

fn cmd_ast(args: &[String], json: bool) {
    let pat = positional_args(args).into_iter().next().map(str::to_string);
    let pat = match pat {
        Some(p) => p,
        None => {
            eprintln!("usage: dq-sql ast <ts-query> --lang L [--site r]");
            std::process::exit(1);
        }
    };
    let lang = match flag(args, "--lang") {
        Some(l) => l,
        None => {
            eprintln!("dq-sql ast requires --lang");
            std::process::exit(1);
        }
    };
    let limit = flag(args, "-k")
        .or_else(|| flag(args, "--limit"))
        .and_then(|s| s.parse().ok())
        .unwrap_or(50);
    let conn = open_db();
    let roots = query_or_exit(query::repo_roots(&conn), "ast");
    match dq_scan::rawsearch::ast(&roots, &pat, lang, flag(args, "--site"), limit) {
        Ok(hits) => emit_hits(json, &hits),
        Err(e) => {
            eprintln!("dq-sql: {e}");
            std::process::exit(1);
        }
    }
}

fn emit_hits(json: bool, hits: &[dq_scan::rawsearch::Hit]) {
    let json_rows: Vec<serde_json::Value> = hits
        .iter()
        .map(|h| {
            serde_json::json!({
                "repo": h.repo, "path": h.path, "line": h.line, "col": h.col, "text": h.text,
            })
        })
        .collect();
    let table_rows: Vec<Vec<String>> = hits
        .iter()
        .map(|h| {
            vec![
                h.repo.clone(),
                h.path.clone(),
                h.line.to_string(),
                h.col.to_string(),
                h.text.clone(),
            ]
        })
        .collect();
    output(
        json,
        &["repo", "path", "line", "col", "text"],
        &json_rows,
        &table_rows,
    );
}

fn cmd_manifest(json: bool) {
    let conn = open_db();
    let rows = query_or_exit(query::manifest(&conn), "manifest");
    let json_rows: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            serde_json::json!({
                "repo": r.repo, "symbols": r.symbol_count,
            })
        })
        .collect();
    let table_rows: Vec<Vec<String>> = rows
        .iter()
        .map(|r| vec![r.repo.clone(), r.symbol_count.to_string()])
        .collect();
    output(json, &["repo", "symbols"], &json_rows, &table_rows);
}

/// One compact line: total repos/symbols + the largest `top` repos with counts.
/// Designed for skill `!`-injection — minimal context, the `--site` orientation an
/// agent needs, with a pointer to `manifest` for the full list.
fn summarize_sources(rows: &[(String, i64)], top: usize) -> String {
    if rows.is_empty() {
        return "0 repos indexed — run `dq-scan refresh && dq-sql index`".to_string();
    }
    let n = rows.len();
    let total: i64 = rows.iter().map(|(_, c)| *c).sum();
    let shown: Vec<String> = rows
        .iter()
        .take(top)
        .map(|(name, c)| format!("{name}({c})"))
        .collect();
    let more = if n > top {
        format!(" (+{} more — `dq-sql manifest --json` for all)", n - top)
    } else {
        String::new()
    };
    format!("{n} repos · {total} symbols · {}{more}", shown.join(" "))
}

fn cmd_sources(json: bool, args: &[String]) {
    let conn = open_db();
    if let Some(kind) = flag(args, "--kind") {
        let rows = query_or_exit(query::sources(&conn, Some(kind)), "sources");
        let json_rows: Vec<serde_json::Value> = rows
            .iter()
            .map(|r| serde_json::json!({"repo": r.repo, "symbols": r.symbol_count}))
            .collect();
        let table_rows: Vec<Vec<String>> = rows
            .iter()
            .map(|r| vec![r.repo.clone(), r.symbol_count.to_string()])
            .collect();
        output(json, &["repo", "symbols"], &json_rows, &table_rows);
        return;
    }
    let rows = query_or_exit(query::manifest(&conn), "sources"); // code repos, sorted desc
    if json {
        let json_rows: Vec<serde_json::Value> = rows
            .iter()
            .map(|r| serde_json::json!({"repo": r.repo, "symbols": r.symbol_count}))
            .collect();
        println!(
            "{}",
            serde_json::to_string(&serde_json::json!({ "results": json_rows })).unwrap()
        );
        return;
    }
    let pairs: Vec<(String, i64)> = rows.into_iter().map(|r| (r.repo, r.symbol_count)).collect();
    println!("{}", summarize_sources(&pairs, 12));
}

fn cmd_export(args: &[String]) {
    let conn = open_db();
    let result = match flag(args, "--out") {
        Some(path) => match std::fs::File::create(path) {
            Ok(f) => dq_sql::io::export(&conn, std::io::BufWriter::new(f)),
            Err(e) => {
                eprintln!("dq-sql export: cannot create {path}: {e}");
                std::process::exit(1);
            }
        },
        None => {
            let stdout = std::io::stdout();
            dq_sql::io::export(&conn, stdout.lock())
        }
    };
    match result {
        Ok(n) => eprintln!("dq-sql export: {n} records"),
        Err(e) => {
            eprintln!("dq-sql export failed: {e}");
            std::process::exit(1);
        }
    }
}

fn cmd_import(path: Option<&str>) {
    let path = match path {
        Some(p) if !p.starts_with("--") => p,
        _ => {
            eprintln!("usage: dq-sql import <file>");
            std::process::exit(1);
        }
    };
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("dq-sql import: cannot open {path}: {e}");
            std::process::exit(1);
        }
    };
    let mut conn = open_db();
    match dq_sql::io::import(&mut conn, std::io::BufReader::new(file)) {
        Ok(s) => eprintln!(
            "dq-sql import: {} repos, {} symbols, {} defs, {} refs",
            s.repos, s.symbols, s.defs, s.refs
        ),
        Err(e) => {
            eprintln!("dq-sql import failed: {e}");
            std::process::exit(1);
        }
    }
}

fn cmd_schema(json: bool) {
    let conn = open_db();
    let objs = query_or_exit(query::schema(&conn), "schema");
    let json_rows: Vec<serde_json::Value> = objs
        .iter()
        .map(|o| serde_json::json!({"type": o.kind, "name": o.name, "columns": o.columns}))
        .collect();
    let table_rows: Vec<Vec<String>> = objs
        .iter()
        .map(|o| vec![o.kind.clone(), o.name.clone(), o.columns.join(", ")])
        .collect();
    output(json, &["type", "name", "columns"], &json_rows, &table_rows);
}

fn usage() {
    eprintln!("dq-sql — SQLite-backed code + docs index (reads ~/.local/share/dq/code.db)");
    eprintln!();
    eprintln!("  dq-sql pydantic <query> [--scope name] [--mode auto|exact|hybrid|lexical|vector] [--related 0..12]  JSON lookup");
    eprintln!("  dq-sql scan-pydantic [--scope name] [--max-bytes n] [--follow n] -- <query> ...  Bounded JSON checks");
    eprintln!("  dq-sql index [--root <dir>] [--repo <dir>]  Index the clone cache (default), or one working-tree repo (--repo, always rescans)");
    eprintln!("  dq-sql embed --projection  Apply a JSON array of page updates and checkpoints from stdin");
    eprintln!("  dq-sql index --cached-repo <dir>  Rescan a single cached checkout at HEAD");
    eprintln!("  dq-sql index --init-snapshot-stage | --publish-snapshots <stage.db>  Create a stage or publish a prepared catalog delta");
    eprintln!("  dq-sql index --snapshot <dir> --revision <sha>  Index an immutable tree under DQ_SNAPSHOT_ROOT");
    eprintln!("  dq-sql index --retire-snapshot <dir>  Retire only the exact published tree");
    eprintln!(
        "  dq-sql rebuild [--docs-root <dir>] [--docs-only]  Reload docs and optionally scan clones"
    );
    eprintln!(
        "  dq-sql embed                   Embed doc records into vectors (rebuild does this too)"
    );
    eprintln!("  dq-sql search <q> [--hierarchical] [--rerank] [--task slug] [--site r] [--kind code|doc] [--category c] [--mode lexical|hybrid|vector] [-k n] [--offset n] [--json]");
    eprintln!("                                 With --json, use --full [--max-chars n] for truncated matches");
    eprintln!("                                 Default mode: $DQ_SEARCH_MODE, else hybrid (lexical when no vectors)");
    eprintln!("  dq-sql scan-index | resolve-records | get-citations | annotate-records [--human] | recall-records");
    eprintln!("                                 Read a JSON request on stdin and emit JSON");
    eprintln!("  dq-sql get <url> [--json]      Fetch a record's full body by url");
    eprintln!("  dq-sql fetch <url> [--json]    Live-fetch a doc page (only a url already indexed as a doc record)");
    eprintln!("  dq-sql def <name> [--json]");
    eprintln!("  dq-sql refs <name> [--site r] [--limit n] [--context] [--json]");
    eprintln!("  dq-sql grep <regex> [--lang L] [--site r] [-k n] [--json]");
    eprintln!("  dq-sql ast <ts-query> --lang L [--site r] [-k n] [--json]");
    eprintln!("  dq-sql manifest [--json]");
    eprintln!("  dq-sql sources [--kind doc|code] [--json]  Registry summary: compact code one-liner (default), or rows filtered by kind");
    eprintln!("  dq-sql export [--out <file>]   Dump the DB to type-tagged JSONL (default stdout)");
    eprintln!(
        "  dq-sql import <file>           Load type-tagged JSONL into the DB (transactional)"
    );
    eprintln!("  dq-sql schema [--json]         List tables, views, and their columns");
}

#[cfg(test)]
mod tests {
    use super::{flag, positional_args, summarize_sources};

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn positional_args_keeps_dash_tokens_and_query_equal_to_a_flag_value() {
        // A query token starting with `-` is kept (not mistaken for a flag).
        let a = args(&["->", "Trait", "--site", "rust", "-k", "5"]);
        assert_eq!(positional_args(&a), vec!["->", "Trait"]);
        // A query word equal to a flag's value is not swallowed as that value.
        let a = args(&["--site", "foo", "foo"]);
        assert_eq!(positional_args(&a), vec!["foo"]);
        // Boolean flags drop without eating the next token.
        let a = args(&["name", "--context", "--json"]);
        assert_eq!(positional_args(&a), vec!["name"]);
        // `--mode`'s value is the mode, not a query word.
        let a = args(&["hooks", "--mode", "lexical"]);
        assert_eq!(positional_args(&a), vec!["hooks"]);
    }

    #[test]
    fn end_of_options_marker_makes_following_tokens_positional() {
        // After `--`, a token that matches a flag name is a positional value, and
        // `flag()` no longer resolves a flag that appears past the marker.
        let a = args(&["--site", "rust", "--", "--site", "-k"]);
        assert_eq!(positional_args(&a), vec!["--site", "-k"]);
        assert_eq!(flag(&a, "--site"), Some("rust"));
        // A query equal to a flag value, placed after `--`, is not swallowed.
        let a = args(&["--", "--kind"]);
        assert_eq!(positional_args(&a), vec!["--kind"]);
        assert_eq!(flag(&a, "--kind"), None);
    }

    #[test]
    fn summary_caps_at_top_and_reports_overflow() {
        let rows: Vec<(String, i64)> = (0..20)
            .map(|i| (format!("repo{i}"), 100 - i as i64))
            .collect();
        let s = summarize_sources(&rows, 12);
        assert!(s.starts_with("20 repos · "), "got: {s}");
        assert!(s.contains("repo0(100)"), "largest repo shown: {s}");
        assert!(s.contains("(+8 more"), "overflow reported: {s}");
        assert!(!s.contains("repo12("), "must cap at top 12: {s}");
    }

    #[test]
    fn summary_handles_empty() {
        assert!(summarize_sources(&[], 12).contains("dq-scan refresh"));
    }
}
