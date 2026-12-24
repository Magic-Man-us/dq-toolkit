use std::process::Command;

fn git(repo: &std::path::Path, args: &[&str]) {
    // Hermetic: ignore the host's global git config (e.g. commit.gpgsign=true,
    // common on Linux and macOS dev boxes) so commits always succeed in tests.
    Command::new("git")
        .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
}

#[test]
fn end_to_end_index_then_query() {
    let base = std::env::temp_dir().join(format!("dqsql_e2e_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let cache = base.join("repos");
    let repo = cache.join("widget");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::write(repo.join("src/lib.rs"), "pub fn alpha_beta() -> u8 { 1 }\n").unwrap();
    std::fs::write(
        repo.join("src/main.rs"),
        "fn main() { let _ = alpha_beta(); }\n",
    )
    .unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "one"]);
    let data = base.join("share");

    let run = |args: &[&str]| -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_dq-sql"))
            .env("XDG_DATA_HOME", &data)
            .env("XDG_CACHE_HOME", base.join("cache"))
            .args(args)
            .output()
            .expect("run dq-sql")
    };

    // index the cache explicitly via --root
    let idx = Command::new(env!("CARGO_BIN_EXE_dq-sql"))
        .env("XDG_DATA_HOME", &data)
        .args(["index", "--root", cache.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        idx.status.success(),
        "{}",
        String::from_utf8_lossy(&idx.stderr)
    );

    let def = run(&["def", "alpha_beta", "--json"]);
    assert!(
        String::from_utf8_lossy(&def.stdout).contains("src/lib.rs"),
        "def: {}",
        String::from_utf8_lossy(&def.stdout)
    );

    let search = run(&["search", "alpha_beta", "--json"]);
    assert!(
        String::from_utf8_lossy(&search.stdout).contains("widget"),
        "search: {}",
        String::from_utf8_lossy(&search.stdout)
    );

    let refs = run(&["refs", "alpha_beta", "--json"]);
    let page = run(&["refs", "alpha_beta", "--limit", "1", "--context", "--json"]);
    let limited: serde_json::Value = serde_json::from_slice(&page.stdout).unwrap();
    assert_eq!(limited["results"].as_array().unwrap().len(), 1);
    assert!(limited["results"][0]["text"]
        .as_str()
        .unwrap()
        .contains("alpha_beta"));
    assert!(!run(&["refs", "alpha_beta", "--limit"]).status.success());
    assert!(!run(&["refs", "alpha_beta", "--limit", "0"])
        .status
        .success());
    assert!(
        String::from_utf8_lossy(&refs.stdout).contains("main.rs"),
        "refs: {}",
        String::from_utf8_lossy(&refs.stdout)
    );

    let man = run(&["manifest", "--json"]);
    assert!(String::from_utf8_lossy(&man.stdout).contains("widget"));

    // flag BEFORE positional must still resolve the name correctly (review fix #2)
    let refs_flag_first = run(&["refs", "--site", "widget", "alpha_beta", "--json"]);
    assert!(
        String::from_utf8_lossy(&refs_flag_first.stdout).contains("main.rs"),
        "refs --site widget alpha_beta: {}",
        String::from_utf8_lossy(&refs_flag_first.stdout)
    );

    // `def --json <name>` (json flag before the name) must still find the def (review fix #3)
    let def_json_first = run(&["def", "--json", "alpha_beta"]);
    assert!(
        String::from_utf8_lossy(&def_json_first.stdout).contains("src/lib.rs"),
        "def --json alpha_beta: {}",
        String::from_utf8_lossy(&def_json_first.stdout)
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn enrichment_export_import_and_schema() {
    let base = std::env::temp_dir().join(format!("dqsql_enrich_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let cache = base.join("repos");
    let repo = cache.join("widget");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::write(repo.join("src/lib.rs"), "pub fn alpha_beta() -> u8 { 1 }\n").unwrap();
    std::fs::write(
        repo.join("src/main.rs"),
        "fn main() { let _ = alpha_beta(); }\n",
    )
    .unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "one"]);

    let data = base.join("share");
    let run = |home: &std::path::Path, args: &[&str]| -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_dq-sql"))
            .env("XDG_DATA_HOME", home)
            .args(args)
            .output()
            .expect("run dq-sql")
    };

    let idx = Command::new(env!("CARGO_BIN_EXE_dq-sql"))
        .env("XDG_DATA_HOME", &data)
        .args(["index", "--root", cache.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        idx.status.success(),
        "index: {}",
        String::from_utf8_lossy(&idx.stderr)
    );

    // schema lists the human views
    let schema = run(&data, &["schema", "--json"]);
    assert!(
        String::from_utf8_lossy(&schema.stdout).contains("v_symbols"),
        "schema: {}",
        String::from_utf8_lossy(&schema.stdout)
    );

    // enriched fields surface in def + search JSON
    let def = run(&data, &["def", "alpha_beta", "--json"]);
    let dout = String::from_utf8_lossy(&def.stdout);
    assert!(
        dout.contains("\"lang\"") && dout.contains("rust"),
        "def lang: {dout}"
    );
    let search = run(&data, &["search", "alpha_beta", "--json"]);
    assert!(
        String::from_utf8_lossy(&search.stdout).contains("\"url\""),
        "search url: {}",
        String::from_utf8_lossy(&search.stdout)
    );

    // export → import into a SECOND data home reproduces results
    let dump = base.join("dump.jsonl");
    let exp = run(&data, &["export", "--out", dump.to_str().unwrap()]);
    assert!(
        exp.status.success(),
        "export: {}",
        String::from_utf8_lossy(&exp.stderr)
    );
    let data2 = base.join("share2");
    let imp = run(&data2, &["import", dump.to_str().unwrap()]);
    assert!(
        imp.status.success(),
        "import: {}",
        String::from_utf8_lossy(&imp.stderr)
    );
    let def2 = run(&data2, &["def", "alpha_beta", "--json"]);
    assert!(
        String::from_utf8_lossy(&def2.stdout).contains("src/lib.rs"),
        "imported def: {}",
        String::from_utf8_lossy(&def2.stdout)
    );

    // non-JSON manifest prints an aligned table with the 'repo' header
    let man = run(&data, &["manifest"]);
    assert!(
        String::from_utf8_lossy(&man.stdout).contains("repo"),
        "manifest table: {}",
        String::from_utf8_lossy(&man.stdout)
    );

    let _ = std::fs::remove_dir_all(&base);
}
