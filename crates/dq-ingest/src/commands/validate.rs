use crate::status;
use dq_engine::DocRecord;

pub(crate) fn cmd_validate(args: &[String]) {
    let mut input_paths: Vec<&str> = Vec::new();

    for arg in args {
        input_paths.push(arg.as_str());
    }

    if input_paths.is_empty() {
        eprintln!("Error: at least one JSONL file required");
        eprintln!("Usage: dq-ingest validate <file.jsonl>...");
        std::process::exit(1);
    }

    let mut all_ok = true;

    for input_path in &input_paths {
        let content = match std::fs::read_to_string(input_path) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("ERROR: {input_path}: {e}");
                all_ok = false;
                continue;
            }
        };

        let mut total = 0;
        let mut issues: Vec<String> = Vec::new();

        for (line_num, line) in content.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            total += 1;

            match serde_json::from_str::<DocRecord>(trimmed) {
                Ok(r) => {
                    if r.title.trim().is_empty() {
                        issues.push(format!("  line {}: empty title", line_num + 1));
                    }
                    if r.md_text.trim().is_empty() {
                        issues.push(format!(
                            "  line {}: empty md_text (title: {})",
                            line_num + 1,
                            r.title
                        ));
                    }
                    if r.source_site.is_empty() {
                        issues.push(format!(
                            "  line {}: empty source_site (title: {})",
                            line_num + 1,
                            r.title
                        ));
                    }
                    if r.url.is_empty() {
                        issues.push(format!(
                            "  line {}: empty url (title: {})",
                            line_num + 1,
                            r.title
                        ));
                    }
                    if r.anchor.is_none() || r.anchor.as_deref() == Some("") {
                        issues.push(format!(
                            "  line {}: missing anchor (title: {})",
                            line_num + 1,
                            r.title
                        ));
                    }
                }
                Err(e) => {
                    issues.push(format!("  line {}: parse error: {e}", line_num + 1));
                }
            }
        }

        if issues.is_empty() {
            status!("{input_path}: OK ({total} records)");
        } else {
            eprintln!("{input_path}: {total} records, {} issues:", issues.len());
            for issue in &issues {
                eprintln!("{issue}");
            }
            all_ok = false;
        }
    }

    if !all_ok {
        std::process::exit(1);
    }
}
