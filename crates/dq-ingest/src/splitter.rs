//! Split cleaned markdown into DocRecord sections by heading boundaries.

use crate::common;
use dq_engine::DocRecord;
use regex::Regex;
use std::sync::LazyLock;

static HEADING_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(#{1,3})\s+(.+)").expect("HEADING_RE regex"));

pub fn split_markdown(
    raw_content: &str,
    page_name: &str,
    source_site: &str,
    base_url: &str,
) -> Vec<DocRecord> {
    let content = crate::mdx::clean_mdx(raw_content);
    let mut records: Vec<DocRecord> = Vec::new();

    let mut current_title = page_name
        .replace('-', " ")
        .split_whitespace()
        .map(common::capitalize)
        .collect::<Vec<_>>()
        .join(" ");

    let mut current_level: i32 = 1;
    let mut current_anchor: Option<String> = None;
    let mut current_lines: Vec<&str> = Vec::new();

    for line in content.lines() {
        if let Some(caps) = HEADING_RE.captures(line) {
            let body = current_lines.join("\n").trim().to_string();
            common::flush_section(
                &mut records,
                &current_title,
                current_level,
                &current_anchor,
                &body,
                page_name,
                source_site,
                common::build_url,
                base_url,
            );

            current_level = caps[1].len() as i32;
            current_title = caps[2].trim().to_string();
            current_anchor = Some(common::slugify(&current_title));
            current_lines = Vec::new();
        } else {
            current_lines.push(line);
        }
    }

    let body = current_lines.join("\n").trim().to_string();
    common::flush_section(
        &mut records,
        &current_title,
        current_level,
        &current_anchor,
        &body,
        page_name,
        source_site,
        common::build_url,
        base_url,
    );

    records
}
