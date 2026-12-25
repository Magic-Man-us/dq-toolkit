use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

fn initialize(input: &mut impl Write, output: &mut impl BufRead, reader: bool) {
    let request = json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}
    }});
    writeln!(input, "{request}").unwrap();
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["id"], 0);
    assert!(reply["result"]["capabilities"]["tools"].is_object());
    assert_eq!(reply["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(reply["result"]["serverInfo"]["name"], "dq");
    assert!(reply["result"]["capabilities"]["resources"].is_object());
    let ready = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    writeln!(input, "{ready}").unwrap();

    let list = json!({"jsonrpc":"2.0","id":"catalog","method":"tools/list"});
    writeln!(input, "{list}").unwrap();
    line.clear();
    output.read_line(&mut line).unwrap();
    let reply: Value = serde_json::from_str(&line).unwrap();
    let tools = reply["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), if reader { 14 } else { 19 });
    let mut writes = Vec::new();
    let mut open = Vec::new();
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        let hints = &tool["annotations"];
        assert_eq!(hints["readOnlyHint"], name != "annotate_records", "{name}");
        assert_eq!(
            hints["destructiveHint"],
            name == "annotate_records",
            "{name}"
        );
        assert_eq!(hints["idempotentHint"], true, "{name}");
        assert_eq!(hints["openWorldHint"], name == "fetch_doc_page", "{name}");
        if hints["readOnlyHint"] == false {
            writes.push(name);
        }
        if hints["openWorldHint"] == true {
            open.push(name);
        }
    }
    assert_eq!(
        writes,
        if reader {
            vec![]
        } else {
            vec!["annotate_records"]
        }
    );
    assert_eq!(open, ["fetch_doc_page"]);
}

#[test]
fn stdio_reads_commits_and_recovers_from_errors_without_a_cli_binary() {
    let dir = std::env::temp_dir().join(format!("dq-reader-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("dq/code.db");
    let mut server = Command::new(env!("CARGO_BIN_EXE_dq-mcp"))
        .env("XDG_DATA_HOME", &dir)
        .env("DQ_MCP_PROFILE", "reader")
        .env("DQ_DQ_SQL_BIN", dir.join("no-such-program"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut input = server.stdin.take().unwrap();
        let mut output = BufReader::new(server.stdout.take().unwrap());
        initialize(&mut input, &mut output, true);
        let mut id = 0;
        let last_hit = std::cell::Cell::new(false);
        let mut call = |name: &str, args: Value| {
            id += 1;
            let request = json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}});
            writeln!(input, "{request}").unwrap();
            let mut line = String::new();
            output.read_line(&mut line).unwrap();
            let reply: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(reply["id"], id);
            let text = reply["result"]["content"][0]["text"].as_str().unwrap();
            if reply["result"]["isError"] == true {
                assert!(reply["result"].get("structuredContent").is_none());
                Err(text.to_string())
            } else {
                if matches!(name, "search_index" | "get_record" | "get_records") {
                    assert!(reply["result"]["_meta"]["dq_worker_us"].is_number());
                    if name == "search_index" {
                        last_hit.set(reply["result"]["_meta"]["dq_cache_hit"].as_bool().unwrap());
                    }
                }
                let content = serde_json::from_str::<Value>(text).unwrap();
                assert_eq!(reply["result"]["structuredContent"], content);
                Ok(content)
            }
        };
        assert!(call("list_repos", json!({})).is_err());
        assert!(!path.exists());
        let db = dq_sql::db::open(&path).unwrap();
        assert_eq!(call("list_repos", json!({})).unwrap()["results"], json!([]));
        db.execute_batch("INSERT INTO sources(name,kind,record_count,meta) VALUES('widget','code',1,'{\"dq_freshness\":{\"status\":\"stale\"}}');
                          INSERT INTO symbols(repo,path,signature,body,url) VALUES('widget','src/lib.rs','fn alpha()','one','src/lib.rs#L1-L2')").unwrap();
        let read = json!({"url":"src/lib.rs#L1-L2"});
        let first = call("get_record", read.clone()).unwrap();
        assert_eq!(first["results"][0]["body"], "one");
        assert!(first["note"].as_str().unwrap().contains("widget (stale"));
        db.execute_batch(
            "INSERT INTO refs(name,repo,path,line,col) VALUES
                ('alpha','widget','b.rs',1,3), ('alpha','widget','a.rs',1,2),
                ('alpha','other','z.rs',1,1)",
        )
        .unwrap();
        let refs = |limit| json!({"name":"alpha","site":"widget","limit":limit});
        let page = call("find_references", refs(1)).unwrap();
        assert_eq!(page["truncated"], true);
        assert_eq!(page["results"].as_array().unwrap().len(), 1);
        assert_eq!(page["results"][0]["path"], "a.rs");
        assert!(page["note"].as_str().unwrap().contains("widget (stale"));
        assert_eq!(
            call("find_references", refs(2)).unwrap()["truncated"],
            false
        );
        let all = call("find_references", json!({"name":"alpha"})).unwrap();
        assert_eq!(all["results"].as_array().unwrap().len(), 3);
        assert!(all.get("truncated").is_none());
        for limit in [
            json!(0),
            json!(-1),
            json!(true),
            json!("1"),
            json!(1.5),
            json!(null),
            json!(4294967296u64),
        ] {
            assert!(call("find_references", json!({"name":"alpha","limit":limit})).is_err());
        }
        assert!(call("grep_source", json!({"pattern":"["})).is_err());
        db.execute_batch("UPDATE symbols SET body='two';").unwrap();
        let next = call("get_record", read).unwrap();
        assert_eq!(next["results"][0]["body"], "two");
        assert_eq!(
            call("list_repos", json!({})).unwrap()["results"][0]["repo"],
            "widget"
        );
        // The same file handle can appear in multiple repos. The first URL match
        // must never supply another repo's text to a ranked search result.
        let url = "src/lib.rs#L1-L2";
        let long = format!("🦀éAlpha {}", "detail ".repeat(700));
        db.execute("INSERT INTO symbols(repo,path,signature,body,url) VALUES('second','src/lib.rs','fn special()',?1,?2)",[long.as_str(),url]).unwrap();
        let full = json!({"query":"special","site":"second","mode":"lexical","full":true});
        let first = call("search_index", full.clone()).unwrap();
        assert!(!last_hit.get());
        assert_eq!(first["results"][0]["body"], long);
        assert_eq!(first["results"][0]["truncated"], false);
        assert_eq!(first, call("search_index", full.clone()).unwrap());
        assert!(last_hit.get());
        let mut preview = full.clone();
        preview["full"] = json!(false);
        let hit = call("search_index", preview).unwrap();
        assert!(!last_hit.get());
        assert!(hit["results"][0].get("body").is_none());
        assert_eq!(hit["results"][0]["truncated"], true);
        let mut capped = full.clone();
        capped["max_chars"] = json!(2);
        let hit = call("search_index", capped).unwrap();
        assert_eq!(hit["results"][0]["truncated"], true);
        assert_eq!(hit["results"][0]["body"], "🦀é\n…[truncated to 2 chars]");
        let batch = call(
            "get_records",
            json!({"urls":[url,"missing",url],"max_chars":2}),
        )
        .unwrap();
        let rows = batch["results"].as_array().unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(&rows[..2], &rows[2..]);
        assert_eq!(rows[1]["body"], hit["results"][0]["body"]);
        assert!(batch["note"].as_str().unwrap().contains("widget (stale"));
        db.execute_batch("UPDATE symbols SET body='updated' WHERE repo='second'")
            .unwrap();
        let changed = call("search_index", full.clone()).unwrap();
        assert!(!last_hit.get());
        assert_eq!(changed["results"][0]["snippet"], "updated");
        assert!(changed["results"][0].get("body").is_none());
        assert_eq!(call("search_index", full.clone()).unwrap(), changed);
        assert!(last_hit.get());
        #[cfg(unix)]
        {
            drop(db);
            std::fs::rename(dir.join("dq"), dir.join("previous")).unwrap();
            let _replacement = dq_sql::db::open(&path).unwrap();
            assert_eq!(call("search_index", full).unwrap()["results"], json!([]));
            assert!(!last_hit.get());
            assert_eq!(call("list_repos", json!({})).unwrap()["results"], json!([]));
        }
    }
    assert!(!dir.join("dq/feedback.db").exists());
    assert!(server.wait().unwrap().success());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn standalone_batch_keeps_feedback_locators_for_repeated_urls() {
    let dir = std::env::temp_dir().join(format!("dq-batch-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let db = dq_sql::db::open(&dir.join("dq/code.db")).unwrap();
    db.execute_batch("INSERT INTO symbols(repo,path,signature,body,url) VALUES('test','a.rs','fn read()','test body','a.rs#L1-L2')").unwrap();
    let mut server = Command::new(env!("CARGO_BIN_EXE_dq-mcp"))
        .env("XDG_DATA_HOME", &dir)
        .env_remove("DQ_MCP_PROFILE")
        .env_remove("DQ_DQ_SQL_BIN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
        "name":"get_records", "arguments":{"urls":["a.rs#L1-L2","missing","a.rs#L1-L2"]}
    }});
    let mut input = server.stdin.take().unwrap();
    let mut output = BufReader::new(server.stdout.take().unwrap());
    initialize(&mut input, &mut output, false);
    writeln!(input, "{request}").unwrap();
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    drop(input);
    assert!(server.wait().unwrap().success());
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["id"], 1);
    let result: Value =
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let rows = result["results"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0], rows[1]);
    let feedback = dq_sql::db::open_reader(&dir.join("dq/feedback.db")).unwrap();
    let id: String = feedback
        .query_row("SELECT id FROM locator WHERE url='a.rs#L1-L2'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(rows[0]["id"], id);
    drop(feedback);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}
