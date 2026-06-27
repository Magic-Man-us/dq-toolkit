use crate::common;
use dq_engine::DocRecord;
use regex::Regex;
use std::sync::LazyLock;

use super::Parser;

// Man page section heading: .SH NAME, .SH SYNOPSIS, etc. (groff/troff)
static SH_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^\.SH\s+"?([^"]+)"?"#).unwrap());

// Subsection: .SS "title"
static SS_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^\.SS\s+"?([^"]+)"?"#).unwrap());

// Troff macros to strip
static TROFF_MACRO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\.(?:TH|PP|TP|IP|LP|br|sp|nf|fi|RE|RS|PD|ad|na|nh|hy|ft)\b.*").unwrap()
});

// Bold/italic: \fBtext\fR, \fItext\fR
static FONT_ESCAPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\f[BIR]").unwrap());

// Backslash escapes: \-, \(aq, etc.
static ESCAPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\[-(]..?").unwrap());

pub struct ManPageParser;

impl Parser for ManPageParser {
    fn extensions(&self) -> &[&str] {
        &["1", "2", "3", "4", "5", "6", "7", "8", "man"]
    }

    fn parse(&self, content: &str, page_name: &str, site: &str, base_url: &str) -> Vec<DocRecord> {
        let mut records: Vec<DocRecord> = Vec::new();
        let mut current_title = page_name.to_string();
        let mut current_level: i32 = 1;
        let mut current_anchor: Option<String> = None;
        let mut current_lines: Vec<String> = Vec::new();

        for line in content.lines() {
            if let Some(caps) = SH_RE.captures(line) {
                let body = clean_troff(&current_lines);
                common::flush_section(
                    &mut records,
                    &current_title,
                    current_level,
                    &current_anchor,
                    &body,
                    page_name,
                    site,
                    common::build_url,
                    base_url,
                );

                current_title = caps[1].trim().to_string();
                current_level = 1;
                current_anchor = Some(common::slugify(&current_title));
                current_lines = Vec::new();
            } else if let Some(caps) = SS_RE.captures(line) {
                let body = clean_troff(&current_lines);
                common::flush_section(
                    &mut records,
                    &current_title,
                    current_level,
                    &current_anchor,
                    &body,
                    page_name,
                    site,
                    common::build_url,
                    base_url,
                );

                current_title = caps[1].trim().to_string();
                current_level = 2;
                current_anchor = Some(common::slugify(&current_title));
                current_lines = Vec::new();
            } else if TROFF_MACRO.is_match(line) {
                // Skip structural macros
                continue;
            } else if let Some(rest) = line.strip_prefix(".B ") {
                current_lines.push(format!("**{rest}**"));
            } else if let Some(rest) = line.strip_prefix(".I ") {
                current_lines.push(format!("*{rest}*"));
            } else if line.starts_with(".BI ")
                || line.starts_with(".BR ")
                || line.starts_with(".IR ")
            {
                let cleaned = clean_troff_line(line);
                current_lines.push(cleaned);
            } else if line.starts_with('.') {
                // Skip unknown macros
                continue;
            } else {
                current_lines.push(clean_troff_line(line));
            }
        }

        let body = clean_troff(&current_lines);
        common::flush_section(
            &mut records,
            &current_title,
            current_level,
            &current_anchor,
            &body,
            page_name,
            site,
            common::build_url,
            base_url,
        );

        records
    }
}

fn clean_troff_line(line: &str) -> String {
    let s = FONT_ESCAPE.replace_all(line, "").to_string();
    let s = ESCAPE.replace_all(&s, "-").to_string();
    s.replace("\\&", "").replace("\\e", "\\")
}

fn clean_troff(lines: &[String]) -> String {
    lines.join("\n").trim().to_string()
}
