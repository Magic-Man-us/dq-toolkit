mod audit;
mod commands;
pub(crate) mod common;
pub(crate) mod mdx;
mod parsers;
mod refresh;
mod resolve;
pub(crate) mod rst;
mod source;
pub(crate) mod splitter;
mod tree;
mod worker;

fn main() {
    if std::env::args_os().skip(1).eq(["--version"]) {
        println!("{} {}", env!("CARGO_BIN_NAME"), env!("CARGO_PKG_VERSION"));
        return;
    }
    let all_args: Vec<String> = std::env::args().skip(1).collect();

    if all_args.iter().any(|a| a == "--quiet" || a == "-q") {
        common::QUIET.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    // --audit-json is a global flag read via std::env::args() in finish_ingest; strip
    // it here so the per-command arg parsers don't mistake it for a positional.
    let args: Vec<String> = all_args
        .into_iter()
        .filter(|a| a != "--quiet" && a != "-q" && a != "--audit-json")
        .collect();

    if args.is_empty() {
        print_usage();
        std::process::exit(1);
    }

    match args[0].as_str() {
        "url" => commands::ingest::cmd_url(&args[1..]),
        "local" => commands::ingest::cmd_local(&args[1..]),
        "git" => commands::ingest::cmd_git(&args[1..]),
        "pkg" => commands::pkg::cmd_pkg(&args[1..]),
        "normalize" => commands::normalize::cmd_normalize(&args[1..]),
        "validate" => commands::validate::cmd_validate(&args[1..]),
        "quality" => commands::quality::cmd_quality(&args[1..]),
        "tree" => commands::tree::cmd_tree(&args[1..]),
        "refresh" => run_refresh(&args[1..]),
        "resolve" => run_resolve(&args[1..]),
        "verify" => run_verify(&args[1..]),
        "help" | "--help" | "-h" => print_usage(),
        _ => {
            eprintln!("Unknown command: {}", args[0]);
            print_usage();
            std::process::exit(1);
        }
    }
}

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .map(|s| s.as_str())
}

fn run_refresh(args: &[String]) {
    if args.iter().any(|a| matches!(a.as_str(), "-h" | "--help")) {
        print_usage();
        return;
    }
    match worker::refresh(args) {
        Ok(Some(code)) => std::process::exit(code),
        Ok(None) => {}
        Err(e) => {
            eprintln!("refresh: {e}");
            std::process::exit(1);
        }
    }
    let mut flags = args.iter();
    while let Some(flag) = flags.next() {
        match flag.as_str() {
            "--force" | "--print-changed" => {}
            "--source" | "--docs-root"
                if flags
                    .next()
                    .is_some_and(|v| !v.starts_with('-') && !v.is_empty()) => {}
            _ => {
                eprintln!("refresh: invalid argument or missing value for {flag}");
                std::process::exit(2);
            }
        }
    }
    let root = std::env::var("DQ_DOCS_ROOT")
        .ok()
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| flag(args, "--docs-root").map(std::path::PathBuf::from))
        .unwrap_or_else(|| std::env::current_dir().expect("cwd"));

    let cfg = root.join("config").join("doc_sets.toml");
    let text = std::fs::read_to_string(&cfg).unwrap_or_else(|e| {
        eprintln!("refresh: cannot read {}: {e}", cfg.display());
        std::process::exit(1);
    });
    let manifest = dq_engine::doc_sets::parse(&text).unwrap_or_else(|e| {
        eprintln!("refresh: parse {}: {e}", cfg.display());
        std::process::exit(1);
    });

    let mut entries = manifest.sets;
    if let Some(only) = flag(args, "--source") {
        entries.retain(|e| e.name == only);
        if entries.is_empty() {
            eprintln!("refresh: no set named '{only}'");
            std::process::exit(1);
        }
    }
    let force = args.iter().any(|a| a == "--force");

    match refresh::refresh(&entries, &root, &refresh::state_path(), force) {
        Ok(changed) => {
            if args.iter().any(|a| a == "--print-changed") {
                for o in &changed {
                    println!("{o}");
                }
            }
            eprintln!("refresh: {} output file(s) updated", changed.len());
        }
        Err(e) => {
            eprintln!("refresh: {e}");
            std::process::exit(1);
        }
    }
}

fn run_resolve(args: &[String]) {
    let root = flag(args, "--root")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap());
    let docs_root = std::env::var("DQ_DOCS_ROOT")
        .ok()
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| flag(args, "--docs-root").map(std::path::PathBuf::from))
        .unwrap_or_else(|| std::env::current_dir().unwrap());
    let cfg =
        std::fs::read_to_string(docs_root.join("config").join("doc_sets.toml")).unwrap_or_default();
    let manifest =
        dq_engine::doc_sets::parse(&cfg).unwrap_or(dq_engine::doc_sets::DocSetManifest {
            default_exclude: vec![],
            sets: vec![],
        });
    let proposal = resolve::resolve(&root, &manifest, &resolve::github::LiveProbe);
    if args.iter().any(|a| a == "--json") {
        println!("{}", serde_json::to_string_pretty(&proposal).unwrap());
    } else {
        eprintln!(
            "covered ({}): {}",
            proposal.covered.len(),
            proposal.covered.join(", ")
        );
        for c in &proposal.candidates {
            let k = c.recipe.as_ref().map(|r| r.kind.as_str()).unwrap_or("-");
            let loc = c.recipe.as_ref().map(|r| r.location.as_str()).unwrap_or("");
            println!(
                "  [{:?}] {} ({}) {} {}",
                c.status, c.name, c.ecosystem, k, loc
            );
        }
    }
}

fn run_verify(args: &[String]) {
    let Some(source) = flag(args, "--source") else {
        eprintln!("usage: dq-ingest verify --source <file|url> (--line \"text\" | --jsonl)");
        std::process::exit(1);
    };
    let content = if source.starts_with("http://") || source.starts_with("https://") {
        crate::source::fetch_url(source).unwrap_or_else(|e| {
            eprintln!("fetch: {e}");
            std::process::exit(1);
        })
    } else {
        std::fs::read_to_string(source).unwrap_or_else(|e| {
            eprintln!("read: {e}");
            std::process::exit(1);
        })
    };
    let recs = crate::parsers::parse_file(&content, "md", "verify", "verify", "");

    if args.iter().any(|a| a == "--jsonl") {
        let cov = crate::audit::audit_page("verify", &content, &recs);
        for e in &cov.ledger {
            let status = e.found.as_deref().unwrap_or("MISSING");
            println!("{}\t{}\t{}", e.line, status, e.text);
        }
        eprintln!(
            "verify: {:.1}% of source lines captured ({} missing)",
            cov.ratio() * 100.0,
            cov.missing().count()
        );
        return;
    }

    let Some(line) = flag(args, "--line") else {
        eprintln!("verify: pass --line \"text\" or --jsonl");
        std::process::exit(1);
    };
    match crate::audit::locate_line(line, &recs) {
        Some(r) => println!("FOUND  {}\n  title: {}", r.url, r.title),
        None => {
            println!("NOT CAPTURED: {line}");
            std::process::exit(3);
        }
    }
}

fn print_usage() {
    eprintln!("dq-ingest — Extract documentation into JSONL for dq search engine");
    eprintln!();
    eprintln!("Commands:");
    eprintln!("  url <llms-txt-url>   Fetch docs from a doc index URL");
    eprintln!("  git <repo-url>       Clone a git repo and ingest its docs");
    eprintln!("  local <directory>    Ingest local files (any supported format)");
    eprintln!("  pkg <package>        Install package, extract all docstrings/API docs");
    eprintln!("  normalize <files>    Normalize JSONL: fill anchors, trim, deduplicate");
    eprintln!("  validate <files>     Validate JSONL records for required fields");
    eprintln!("  quality <files>      Score records 0-100, find/fix junk data");
    eprintln!("  refresh              Re-ingest doc sets whose upstreams changed");
    eprintln!("  resolve              Detect deps, classify covered/new/unresolvable");
    eprintln!();
    eprintln!("Refresh options:");
    eprintln!("  --all                Check every set (default)");
    eprintln!("  --source <name>      Only this set");
    eprintln!("  --force              Ignore cadence + unchanged signal");
    eprintln!("  --print-changed      Print each updated output file to stdout");
    eprintln!("  --docs-root <path>   Repo root (default: $DQ_DOCS_ROOT or cwd)");
    eprintln!();
    eprintln!("Ingest options:");
    eprintln!("  --name <name>        Doc set name (default: derived from source)");
    eprintln!("  --site <site_id>     source_site identifier for filtering");
    eprintln!("  --base-url <url>     Base URL prefix for generated links");
    eprintln!("  -o, --output <path>  Output JSONL path (default: data/<name>.jsonl)");
    eprintln!("  --docs-path <path>   Docs directory within repo (default: docs)");
    eprintln!("  --branch <branch>    Git branch to clone (default: default branch)");
    eprintln!("  --glob <pattern>     File glob pattern (default: auto-detect)");
    eprintln!("  --exclude <dir>      Exclude directory (repeatable)");
    eprintln!();
    eprintln!("Normalize options:");
    eprintln!("  -i, --in-place       Overwrite input files in place");
    eprintln!("  -o, --output <path>  Write normalized output to file");
    eprintln!();
    eprintln!("Global options:");
    eprintln!("  -q, --quiet          Suppress progress output (errors still print)");
}
