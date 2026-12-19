use serde_json::{json, Value};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

struct Sandbox(PathBuf);

impl Drop for Sandbox {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

impl Sandbox {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("dq-feedback-{label}-{}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        let sandbox = Self(path);
        let db = sandbox.db();
        db.execute_batch("INSERT INTO sources(name,kind,revision,indexed_at) VALUES
            ('manual','doc','v1',unixepoch()),
            ('widget','code','0123456789abcdef0123456789abcdef01234567',unixepoch());
            INSERT INTO symbols(repo,path,lang,signature,body,url,kind,line,end_line) VALUES
            ('widget','src/lib.rs','rust','fn recipe()', 'fn recipe() {}','src/lib.rs#L5-L7','code',5,7);").unwrap();
        for i in 0..16 {
            db.execute(
                "INSERT INTO symbols(repo,path,lang,signature,body,url,kind)
                 VALUES('manual','docs/page','doc',?1,?2,?3,'doc')",
                rusqlite::params![
                    format!("Topic{i:02}"),
                    format!("é🦀 explanatory needle demo{i:02}"),
                    format!("https://example.org/manual/#item{i:02}")
                ],
            )
            .unwrap();
        }
        sandbox
    }

    fn db(&self) -> rusqlite::Connection {
        dq_sql::db::open(&self.0.join("dq/code.db")).unwrap()
    }

    fn run(&self, args: &[&str], input: Value) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_dq-sql"))
            .env("XDG_DATA_HOME", &self.0)
            .env("XDG_CACHE_HOME", self.0.join("cache"))
            .env("HOME", &self.0)
            .args(args)
            .arg("--json")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if !input.is_null() {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(input.to_string().as_bytes())
                .unwrap();
        }
        child.wait_with_output().unwrap()
    }

    fn call(&self, args: &[&str], input: Value) -> Value {
        let output = self.run(args, input);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn search(&self, q: &str) -> Value {
        self.call(&["search", q, "--mode", "lexical"], Value::Null)["results"].take()
    }

    fn ranked(&self, task: &str, offset: &str, limit: &str) -> Vec<Value> {
        let response = self.call(
            &[
                "search", "needle", "--mode", "lexical", "--task", task, "--offset", offset, "-k",
                limit,
            ],
            Value::Null,
        );
        assert_eq!(response["total"], 16);
        response["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["id"].clone())
            .collect()
    }
}

fn rating(row: &Value, alias: &str) -> Value {
    json!({"id":row["id"],"revision":row["revision"],"alias":alias,"tags":["guide"],"usefulness":5,"outcome":"verified"})
}

#[test]
fn citations_preserve_order_and_detect_changes_and_ambiguity() {
    let sandbox = Sandbox::new("cite");
    let doc = &sandbox.search("demo00")[0];
    let code = &sandbox.search("recipe")[0];
    assert!(doc["id"].as_str().unwrap().starts_with("dq_"));
    assert_ne!(doc["id"], code["id"]);
    let ids = json!([code["id"], doc["id"], format!("dq_{}", "0".repeat(32))]);
    let citations = sandbox.call(&["get-citations"], json!({"ids":ids}));
    let rows = &citations["results"];
    assert_eq!(rows[0]["line"], 5);
    assert_eq!(rows[0]["end_line"], 7);
    assert_eq!(
        rows[0]["commit"],
        "0123456789abcdef0123456789abcdef01234567"
    );
    assert!(rows[0]["citation"]
        .as_str()
        .unwrap()
        .contains("src/lib.rs#L5-L7"));
    assert_eq!(rows[1]["revision"], doc["revision"]);
    assert!(rows[1]["citation"]
        .as_str()
        .unwrap()
        .contains("https://example.org/manual/#item00"));
    assert!(rows[1].get("body").is_none());
    assert_eq!(rows[2]["status"], "missing");
    let resolved = sandbox.call(
        &["resolve-records"],
        json!({"ids":[doc["id"]],"max_chars":2}),
    );
    assert_eq!(resolved["results"][0]["body"], "é🦀");
    assert_eq!(resolved["results"][0]["truncated"], true);

    let batch = json!({"task":"test","records":[rating(doc,"starter")]});
    sandbox.call(&["annotate-records"], batch.clone());
    let db = sandbox.db();
    db.execute_batch("UPDATE symbols SET body='new demo00 content' WHERE signature='Topic00';")
        .unwrap();
    let revised = &sandbox.search("demo00")[0];
    assert_eq!(revised["id"], doc["id"]);
    assert_ne!(revised["revision"], doc["revision"]);
    assert!(!sandbox.run(&["annotate-records"], batch).status.success());
    let recall = || {
        sandbox.call(
            &["recall-records"],
            json!({"alias":"starter","tag":"guide"}),
        )
    };
    assert_eq!(recall()["results"][0]["status"], "changed");
    db.execute_batch(
        "INSERT INTO symbols(repo,path,signature,body,url,kind)
        SELECT repo,path,signature,body,url,kind FROM symbols WHERE signature='Topic00';",
    )
    .unwrap();
    assert_eq!(recall()["results"][0]["status"], "ambiguous");
    let current = sandbox.call(&["get-citations"], json!({"ids":[doc["id"]]}));
    assert_eq!(current["results"][0]["status"], "ambiguous");
    assert!(current["results"][0].get("citation").is_none());
    db.execute_batch("DELETE FROM symbols WHERE signature='Topic00';")
        .unwrap();
    assert_eq!(recall()["results"][0]["status"], "missing");
}

#[test]
fn alias_conflicts_roll_back_the_entire_batch() {
    let sandbox = Sandbox::new("transaction");
    let hits = sandbox.search("needle");
    let bad =
        json!({"task":"test","records":[rating(&hits[0],"shared"),rating(&hits[1],"shared")]});
    assert!(!sandbox.run(&["annotate-records"], bad).status.success());
    let recall = || sandbox.call(&["recall-records"], json!({"task":"test"}));
    assert_eq!(recall()["results"], json!([]));
    let good = json!({"task":"test","records":[rating(&hits[0],"first")]});
    for _ in 0..2 {
        sandbox.call(&["annotate-records"], good.clone());
    }
    assert_eq!(recall()["results"].as_array().unwrap().len(), 1);
    let mut forged = good;
    forged["author"] = json!("human");
    assert!(!sandbox.run(&["annotate-records"], forged).status.success());
}

#[test]
fn feedback_is_scoped_paged_and_subordinate_to_human_review() {
    let sandbox = Sandbox::new("rank");
    let baseline = sandbox.ranked("design", "0", "16");
    let third = &sandbox.search("needle")[2];
    assert_eq!(baseline[2], third["id"]);
    let mut batch = json!({"task":"design","records":[rating(third,"useful")]});
    sandbox.call(&["annotate-records"], batch.clone());
    let ranked = sandbox.ranked("design", "0", "16");
    assert_eq!(ranked[0], third["id"]);
    assert_eq!(sandbox.ranked("design", "0", "1"), ranked[..1]);
    assert_eq!(sandbox.ranked("design", "1", "15"), ranked[1..]);
    assert_eq!(sandbox.ranked("other", "0", "16"), baseline);
    let scan = sandbox.call(
        &["scan-index"],
        json!({"queries":["needle"],"task":"design","mode":"lexical"}),
    );
    assert_eq!(scan["results"][0]["id"], third["id"]);
    batch["records"][0]["outcome"] = json!("unhelpful");
    batch["records"][0]["usefulness"] = json!(1);
    sandbox.call(&["annotate-records", "--human"], batch);
    assert_ne!(sandbox.ranked("design", "0", "1")[0], third["id"]);
}

#[test]
fn scan_limits_bytes_and_keeps_indices_valid() {
    let sandbox = Sandbox::new("budget");
    let mut queries: Vec<_> = ["demo00", "demo00", "unfindabletoken", "recipe"]
        .map(str::to_owned)
        .to_vec();
    queries.extend((1..=12).map(|i| format!("demo{i:02}")));
    let out = sandbox.run(
        &["scan-index"],
        json!({"queries":queries,"max_bytes":1024,"mode":"lexical"}),
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(std::str::from_utf8(&out.stdout).unwrap().trim_end().len() <= 1024);
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let rows = report["results"].as_array().unwrap();
    let checks = report["checks"].as_array().unwrap();
    assert_eq!(checks.len(), queries.len());
    assert_eq!(checks[0]["hit"], 0);
    assert_eq!(checks[1]["hit"], 0);
    assert_eq!(checks[2]["mode"], "miss");
    assert!(checks.iter().any(|c| c["mode"] == "omitted"));
    for (i, check) in checks.iter().enumerate() {
        if let Some(index) = check["hit"].as_u64() {
            let row = &rows[index as usize];
            assert_eq!(row["id"], sandbox.search(&queries[i])[0]["id"]);
        }
    }
}

#[test]
fn ratings_ignore_ambiguity_and_expire_with_age_or_revision() {
    let s = Sandbox::new("decay");
    let base = s.ranked("guide", "0", "16");
    let third = &s.search("needle")[2];
    s.call(
        &["annotate-records"],
        json!({"task":"guide","records":[rating(third,"good")]}),
    );
    assert_eq!(s.ranked("guide", "0", "1")[0], third["id"]);
    let db = s.db();
    db.execute(
        "INSERT INTO symbols(repo,path,lang,signature,body,url,kind)
        SELECT repo,path,lang,signature,body,url,kind FROM symbols WHERE url=?",
        [third["url"].as_str().unwrap()],
    )
    .unwrap();
    assert_eq!(
        s.call(
            &["scan-index"],
            json!({"queries":["needle"],"task":"guide"})
        )["results"][0]["id"],
        base[0]
    );
    db.execute_batch("DELETE FROM symbols WHERE id=(SELECT max(id) FROM symbols)")
        .unwrap();
    let feedback = rusqlite::Connection::open(s.0.join("dq/feedback.db")).unwrap();
    feedback
        .execute_batch("UPDATE feedback SET updated=unixepoch()-365*86400")
        .unwrap();
    assert_eq!(s.ranked("guide", "0", "16"), base);
    feedback
        .execute_batch("UPDATE feedback SET updated=unixepoch()")
        .unwrap();
    db.execute(
        "UPDATE symbols SET body=replace(body,'explanatory','alternative') WHERE url=?",
        [third["url"].as_str().unwrap()],
    )
    .unwrap();
    assert_eq!(s.ranked("guide", "0", "16"), base);
}

#[test]
fn search_and_get_still_work_without_feedback_storage() {
    let s = Sandbox::new("unavailable");
    std::fs::create_dir(s.0.join("dq/feedback.db")).unwrap();
    let hit = &s.search("needle")[0];
    let get = s.call(&["get", hit["url"].as_str().unwrap()], Value::Null);
    assert_eq!(hit["id"], get["results"][0]["id"]);
    assert!(!s
        .run(&["scan-index"], json!({"queries":["needle"]}))
        .status
        .success());
}

#[test]
fn full_search_returns_the_matched_body_even_with_shared_paths() {
    let s = Sandbox::new("full");
    assert!(!s
        .run(
            &["search", "needle", "--full", "--max-chars", "0"],
            Value::Null
        )
        .status
        .success());
    assert!(!s
        .run(&["search", "needle", "--max-chars", "2"], Value::Null)
        .status
        .success());
    let db = s.db();
    for repo in ["east", "west"] {
        db.execute("INSERT INTO symbols(repo,path,signature,body,url,kind) VALUES(?1,'lib.rs','fn shared()',?2,'lib.rs#L1-L2','code')",
            rusqlite::params![repo,format!("{}{repo}","é🦀".repeat(2500))]).unwrap();
    }
    let out = s.call(
        &["search", "shared", "--full", "--mode", "lexical"],
        Value::Null,
    );
    let rows = out["results"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_ne!(rows[0]["id"], rows[1]["id"]);
    for row in rows {
        assert!(row["body"]
            .as_str()
            .unwrap()
            .ends_with(row["repo"].as_str().unwrap()));
        assert_eq!(row["truncated"], false);
    }
    let capped = s.call(
        &[
            "search",
            "shared",
            "--full",
            "--max-chars",
            "2",
            "--site",
            "west",
        ],
        Value::Null,
    );
    assert_eq!(capped["results"][0]["body"], "é🦀\n…[truncated to 2 chars]");
    assert_eq!(capped["results"][0]["truncated"], true);
}

#[test]
fn scan_preserves_filters_and_or_fallback() {
    let s = Sandbox::new("fallback");
    let report = s.call(
        &["scan-index"],
        json!({"queries":["demo01 absent","recipe","demo01"],"site":"manual","kind":"doc"}),
    );
    assert_eq!(report["checks"][0]["hit"], 0);
    assert_eq!(report["checks"][1]["mode"], "miss");
    assert_eq!(report["checks"][2]["hit"], 0);
    assert_eq!(
        report["results"][0]["id"],
        s.search("demo01 absent")[0]["id"]
    );
}
