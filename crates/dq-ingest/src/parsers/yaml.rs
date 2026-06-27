use crate::common;
use dq_engine::DocRecord;
use regex::Regex;
use std::sync::LazyLock;

use super::Parser;

// YAML comment lines used as documentation
static COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^#\s?(.*)").unwrap());

/// Parses YAML/TOML config files that contain documentation in comments.
/// Useful for OpenAPI specs, Kubernetes manifests, Helm charts, etc.
pub struct YamlParser;

impl Parser for YamlParser {
    fn extensions(&self) -> &[&str] {
        &["yaml", "yml", "toml"]
    }

    fn parse(&self, content: &str, page_name: &str, site: &str, base_url: &str) -> Vec<DocRecord> {
        let mut records: Vec<DocRecord> = Vec::new();
        let mut current_title = page_name.to_string();
        let mut current_anchor: Option<String> = None;
        let mut doc_lines: Vec<String> = Vec::new();
        let mut in_doc_block = false;

        for line in content.lines() {
            if let Some(caps) = COMMENT.captures(line) {
                let comment = caps[1].to_string();
                // Detect heading-like comments: # === Section Name === or # Section Name
                if comment.starts_with("===") || comment.starts_with("---") {
                    // Flush previous
                    let body = doc_lines.join("\n").trim().to_string();
                    common::flush_section(
                        &mut records,
                        &current_title,
                        1,
                        &current_anchor,
                        &body,
                        page_name,
                        site,
                        common::build_url,
                        base_url,
                    );

                    current_title = comment.trim_matches(&['=', '-', ' '][..]).to_string();
                    current_anchor = Some(common::slugify(&current_title));
                    doc_lines = Vec::new();
                } else {
                    doc_lines.push(comment);
                }
                in_doc_block = true;
            } else if in_doc_block && line.trim().is_empty() {
                doc_lines.push(String::new());
            } else {
                in_doc_block = false;
            }
        }

        let body = doc_lines.join("\n").trim().to_string();
        common::flush_section(
            &mut records,
            &current_title,
            1,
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
