// Integration test: the nested-MDX fixture must ingest with high coverage and
// no bodyless records — pinning the parser against the 2026-05-24 MDX-drop class.
use std::process::Command;

#[test]
fn nested_mdx_fixture_has_high_coverage() {
    let dir = std::env::temp_dir().join(format!("dqfix_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy("tests/fixtures/nested_mdx.md", dir.join("nested_mdx.md")).unwrap();
    let out = dir.join("out.jsonl");

    let status = Command::new(env!("CARGO_BIN_EXE_dq-ingest"))
        .args([
            "local",
            dir.to_str().unwrap(),
            "--name",
            "fix",
            "--site",
            "fix",
            "--base-url",
            "https://x",
            "-o",
            out.to_str().unwrap(),
            "-q",
        ])
        .status()
        .unwrap();
    // exit 0 = passed coverage floor; exit 2 = below floor
    assert!(
        status.success(),
        "fixture ingest fell below coverage floor (exit {:?})",
        status.code()
    );

    let body = std::fs::read_to_string(&out).unwrap();
    assert!(
        body.contains("full-featured CLI") || body.contains("curl -fsSL"),
        "tab/code content must survive ingestion"
    );
    assert!(
        body.contains("VS Code extension provides"),
        "second-tab prose must survive"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
