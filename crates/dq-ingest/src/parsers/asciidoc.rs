use crate::common;
use dq_engine::DocRecord;
use regex::Regex;
use std::sync::LazyLock;

use super::Parser;

// AsciiDoc heading: = Title, == Subtitle, === Section, etc.
static HEADING_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(={1,5})\s+(.+)").unwrap());

// Block ID: [[anchor-id]]
static BLOCK_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\[\[([^\]]+)\]\]").unwrap());

// Attribute entry: :key: value
static ATTR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^:[\w-]+:.*$").unwrap());

// Include directive: include::path[]
static INCLUDE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^include::.*\[\]").unwrap());

// Admonition: NOTE: TIP: WARNING: IMPORTANT: CAUTION:
static ADMONITION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(NOTE|TIP|WARNING|IMPORTANT|CAUTION):\s*(.*)").unwrap());

pub struct AsciiDocParser;

impl Parser for AsciiDocParser {
    fn extensions(&self) -> &[&str] {
        &["adoc", "asciidoc", "asc"]
    }

    fn parse(&self, content: &str, page_name: &str, site: &str, base_url: &str) -> Vec<DocRecord> {
        let mut records: Vec<DocRecord> = Vec::new();
        let mut current_title = page_name
            .replace('-', " ")
            .split_whitespace()
            .map(common::capitalize)
            .collect::<Vec<_>>()
            .join(" ");
        let mut current_level: i32 = 1;
        let mut current_anchor: Option<String> = None;
        let mut current_lines: Vec<String> = Vec::new();
        let mut pending_anchor: Option<String> = None;

        for line in content.lines() {
            // Capture block IDs as anchors for the next heading
            if let Some(caps) = BLOCK_ID.captures(line) {
                pending_anchor = Some(caps[1].to_string());
                continue;
            }

            // Skip attribute entries and includes
            if ATTR.is_match(line) || INCLUDE.is_match(line) {
                continue;
            }

            if let Some(caps) = HEADING_RE.captures(line) {
                let body = clean_asciidoc_body(&current_lines);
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

                current_level = caps[1].len() as i32;
                current_title = caps[2].trim().to_string();
                current_anchor = pending_anchor
                    .take()
                    .or_else(|| Some(common::slugify(&current_title)));
                current_lines = Vec::new();
            } else {
                // Convert admonitions to bold labels
                if let Some(caps) = ADMONITION.captures(line) {
                    let kind = common::capitalize(&caps[1].to_lowercase());
                    current_lines.push(format!("**{}:** {}", kind, &caps[2]));
                } else {
                    current_lines.push(line.to_string());
                }
            }
        }

        let body = clean_asciidoc_body(&current_lines);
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

fn clean_asciidoc_body(lines: &[String]) -> String {
    let mut result = Vec::new();
    let mut in_block = false;

    for line in lines {
        // Toggle delimited blocks: ---- .... ==== ++++
        if line.starts_with("----")
            || line.starts_with("....")
            || line.starts_with("====")
            || line.starts_with("++++")
        {
            if in_block {
                result.push("```".to_string());
                in_block = false;
            } else {
                result.push("```".to_string());
                in_block = true;
            }
            continue;
        }

        result.push(line.clone());
    }

    if in_block {
        result.push("```".to_string());
    }

    result.join("\n").trim().to_string()
}
