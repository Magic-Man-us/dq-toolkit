use crate::status;
use dq_engine::DocRecord;
use std::io::Write;

pub(crate) fn cmd_quality(args: &[String]) {
    let mut input_paths: Vec<&str> = Vec::new();
    let mut threshold: u8 = 0;
    let mut fix = false;
    let mut output: Option<&str> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--threshold" | "-t" => {
                i += 1;
                threshold = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(0);
            }
            "--fix" => {
                fix = true;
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
        eprintln!(
            "Usage: dq-ingest quality <file.jsonl>... [--threshold N] [--fix [-o out.jsonl]]"
        );
        eprintln!();
        eprintln!("Scores each record 0-100 based on content quality signals.");
        eprintln!("  --threshold N   Only show records scoring below N (default: show all)");
        eprintln!("  --fix           Drop records below threshold, write cleaned output");
        eprintln!("  -o <path>       Output path for --fix (default: overwrite in place)");
        std::process::exit(1);
    }

    for input_path in &input_paths {
        let content = match std::fs::read_to_string(input_path) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("ERROR: {input_path}: {e}");
                continue;
            }
        };

        let mut records: Vec<(DocRecord, u8)> = Vec::new();
        let mut score_sum: u64 = 0;

        for (line_num, line) in content.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }

            match serde_json::from_str::<DocRecord>(trimmed) {
                Ok(r) => {
                    let score = quality_score(&r);
                    score_sum += score as u64;

                    if threshold > 0 && score < threshold {
                        status!(
                            "  [{:3}] line {:5} | {:50} | {}",
                            score,
                            line_num + 1,
                            truncate_str(&r.title, 50),
                            truncate_str(&r.md_text.replace('\n', " "), 80),
                        );
                    }

                    records.push((r, score));
                }
                Err(e) => {
                    eprintln!("  [  0] line {:5} | PARSE ERROR: {e}", line_num + 1);
                }
            }
        }

        let total = records.len();
        let avg = if total > 0 {
            score_sum / total as u64
        } else {
            0
        };
        let below = records
            .iter()
            .filter(|(_, s)| threshold > 0 && *s < threshold)
            .count();

        // Score distribution
        let mut buckets = [0u32; 10]; // 0-9, 10-19, ..., 90-100
        for (_, s) in &records {
            let idx = ((*s as usize) / 10).min(9);
            buckets[idx] += 1;
        }

        status!();
        status!("{input_path}: {total} records, avg score {avg}");
        if threshold > 0 {
            status!("  Below threshold ({threshold}): {below} records");
        }
        status!("  Distribution:");
        for (i, &count) in buckets.iter().enumerate() {
            if count > 0 {
                let lo = i * 10;
                let hi = lo + 9;
                let bar = "#".repeat((count as usize * 40) / total.max(1));
                status!("    {lo:3}-{hi:3}: {count:5} {bar}");
            }
        }

        if fix {
            let kept: Vec<&DocRecord> = records
                .iter()
                .filter(|(_, s)| *s >= threshold)
                .map(|(r, _)| r)
                .collect();
            let dropped = total - kept.len();

            let out_path = output.unwrap_or(input_path);
            let mut out =
                std::io::BufWriter::new(std::fs::File::create(out_path).unwrap_or_else(|e| {
                    eprintln!("Cannot write {out_path}: {e}");
                    std::process::exit(1);
                }));
            for r in &kept {
                if let Err(e) = serde_json::to_writer(&mut out, r) {
                    eprintln!("Write error: {e}");
                    std::process::exit(1);
                }
                if let Err(e) = writeln!(out) {
                    eprintln!("Write error: {e}");
                    std::process::exit(1);
                }
            }
            status!(
                "  Fixed: kept {}, dropped {dropped} -> {out_path}",
                kept.len()
            );
        }
    }
}

fn quality_score(r: &DocRecord) -> u8 {
    let text = &r.md_text;
    let len = text.len();

    // Length score (0-25): sweet spot is 200-4000 chars
    let length_score: f64 = if len < 30 {
        0.0
    } else if len < 80 {
        5.0
    } else if len < 200 {
        15.0
    } else if len <= 4000 {
        25.0
    } else if len <= 6000 {
        20.0
    } else {
        (15.0 - (len as f64 - 6000.0) / 1000.0).max(5.0)
    };

    // Content score (0-25): ratio of alphabetic chars to total
    let alpha_count = text.chars().filter(|c| c.is_alphabetic()).count();
    let alpha_ratio = if len > 0 {
        alpha_count as f64 / len as f64
    } else {
        0.0
    };
    let content_score: f64 = if alpha_ratio > 0.4 {
        25.0
    } else if alpha_ratio > 0.25 {
        20.0
    } else if alpha_ratio > 0.15 {
        15.0
    } else if alpha_ratio > 0.05 {
        8.0
    } else {
        2.0
    };

    // Signal score (0-25): unique word diversity
    let mut word_count: usize = 0;
    let mut unique = std::collections::HashSet::new();
    for word in text.split_whitespace() {
        word_count += 1;
        unique.insert(word);
    }
    let diversity = if word_count > 2 {
        unique.len() as f64 / word_count as f64
    } else {
        0.0
    };
    let signal_score: f64 = if word_count < 5 {
        3.0
    } else if diversity > 0.5 {
        25.0
    } else if diversity > 0.3 {
        20.0
    } else if diversity > 0.15 {
        12.0
    } else {
        5.0
    };

    // Junk penalty (0-25): detect known garbage patterns
    let mut junk_penalty: f64 = 0.0;

    // Frontmatter-only content
    if text.starts_with("---") && text.matches("---").count() >= 2 && len < 200 {
        junk_penalty += 20.0;
    }
    // Lone code fences
    if text.trim() == "```" || text.trim() == "```python" || text.trim() == "```rust" {
        junk_penalty += 25.0;
    }
    // HTML/MDX comment-only
    if text.trim().starts_with("<!--") && text.trim().ends_with("-->") {
        junk_penalty += 25.0;
    }
    // Generic/placeholder titles
    if r.title == "..." || r.title.trim().is_empty() {
        junk_penalty += 10.0;
    }
    // Very short with no real sentences (no periods, no colons)
    if len < 100 && !text.contains('.') && !text.contains(':') {
        junk_penalty += 10.0;
    }

    let raw = length_score + content_score + signal_score + (25.0 - junk_penalty.min(25.0));
    (raw.round() as u8).min(100)
}

fn truncate_str(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let end = s
            .char_indices()
            .nth(max.saturating_sub(3))
            .map(|(i, _)| i)
            .unwrap_or(s.len());
        format!("{}...", &s[..end])
    }
}
