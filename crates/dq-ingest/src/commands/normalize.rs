use crate::status;
use dq_engine::DocRecord;

pub(crate) fn cmd_normalize(args: &[String]) {
    let mut input_paths: Vec<&str> = Vec::new();
    let mut in_place = false;
    let mut output: Option<&str> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--in-place" | "-i" => {
                in_place = true;
            }
            "-o" | "--output" => {
                i += 1;
                output = args.get(i).map(|s| s.as_str());
            }
            other => {
                input_paths.push(other);
            }
        }
        i += 1;
    }

    if input_paths.is_empty() {
        eprintln!("Error: at least one JSONL file required");
        eprintln!("Usage: dq-ingest normalize <file.jsonl>... [--in-place] [-o output.jsonl]");
        std::process::exit(1);
    }

    if output.is_some() && input_paths.len() > 1 {
        eprintln!("Error: -o/--output can only be used with a single input file");
        eprintln!("Use --in-place for multiple files");
        std::process::exit(1);
    }

    for input_path in &input_paths {
        let raw = read_records(input_path);
        let before = raw.len();
        let records = crate::common::normalize_records(raw);
        status!("{input_path}: {before} → {} records", records.len());

        let dest = if in_place { Some(*input_path) } else { output };
        if let Some(dest_path) = dest {
            crate::common::dedup_and_write(records, Some(dest_path), "normalized");
        } else {
            for record in &records {
                if let Ok(line) = serde_json::to_string(record) {
                    println!("{line}");
                }
            }
            status!("{} normalized records", records.len());
        }
    }
}

fn read_records(path: &str) -> Vec<DocRecord> {
    let content = std::fs::read_to_string(path).unwrap_or_else(|e| {
        eprintln!("Cannot read {path}: {e}");
        std::process::exit(1);
    });
    content
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .filter_map(|l| match serde_json::from_str::<DocRecord>(l) {
            Ok(r) => Some(r),
            Err(e) => {
                eprintln!("  skip bad line: {e}");
                None
            }
        })
        .collect()
}
