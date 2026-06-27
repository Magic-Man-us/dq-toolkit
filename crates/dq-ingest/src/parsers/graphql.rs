use crate::common;
use dq_engine::DocRecord;
use regex::Regex;
use std::sync::LazyLock;

use super::Parser;

// Type definitions: type User {, input CreateUserInput {, interface Node {, enum Status {, union SearchResult =
static TYPE_DEF: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"^(type|input|interface|enum|union|scalar)\s+(\w+)"#).unwrap());

// Field: name: String!, items: [Item!]!, user(id: ID!): User
static FIELD_DEF: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"^\s+(\w+)(\([^)]*\))?\s*:\s*(.+)"#).unwrap());

// Enum value: ACTIVE, PENDING
static ENUM_VALUE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"^\s+([A-Z_][A-Z0-9_]*)\s*$"#).unwrap());

// Description string: "text" or """multiline"""
static DESC_SINGLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^\s*"([^"]+)"\s*$"#).unwrap());

// Triple-quote start: """
static DESC_TRIPLE_START: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^\s*""""#).unwrap());

// Directive definition: directive @cacheControl on FIELD_DEFINITION
static DIRECTIVE_DEF: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"^directive\s+@(\w+)"#).unwrap());

// Comment: # text
static COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^\s*#\s?(.*)"#).unwrap());

pub struct GraphqlParser;

impl Parser for GraphqlParser {
    fn extensions(&self) -> &[&str] {
        &["graphql", "gql"]
    }

    fn parse(&self, content: &str, page_name: &str, site: &str, base_url: &str) -> Vec<DocRecord> {
        let mut records: Vec<DocRecord> = Vec::new();
        let mut current_type: Option<(String, String)> = None; // (kind, name)
        let mut current_doc: Vec<String> = Vec::new();
        let mut current_fields: Vec<String> = Vec::new();
        let mut pending_desc: Vec<String> = Vec::new();
        let mut in_triple_quote = false;
        let mut brace_depth: i32 = 0;

        let lines: Vec<&str> = content.lines().collect();
        let mut i = 0;

        while i < lines.len() {
            let line = lines[i];
            let stripped = line.trim();

            // Triple-quote description block
            if in_triple_quote {
                if stripped.contains("\"\"\"") {
                    in_triple_quote = false;
                    let after_close = stripped.split("\"\"\"").next().unwrap_or("").trim();
                    if !after_close.is_empty() {
                        pending_desc.push(after_close.to_string());
                    }
                } else {
                    pending_desc.push(stripped.to_string());
                }
                i += 1;
                continue;
            }

            if DESC_TRIPLE_START.is_match(stripped) {
                // Check if it's a single-line triple quote: """text"""
                let rest = stripped.trim_start_matches('"');
                if rest.contains("\"\"\"") {
                    let text = rest.trim_end_matches('"').trim();
                    pending_desc.push(text.to_string());
                } else {
                    in_triple_quote = true;
                    let after = stripped.split("\"\"\"").nth(1).unwrap_or("").trim();
                    if !after.is_empty() {
                        pending_desc.push(after.to_string());
                    }
                }
                i += 1;
                continue;
            }

            // Single-line description
            if let Some(caps) = DESC_SINGLE.captures(stripped) {
                pending_desc.push(caps[1].to_string());
                i += 1;
                continue;
            }

            // Comment
            if let Some(caps) = COMMENT.captures(stripped) {
                pending_desc.push(caps[1].to_string());
                i += 1;
                continue;
            }

            if stripped.is_empty() {
                if current_type.is_none() {
                    pending_desc.clear();
                }
                i += 1;
                continue;
            }

            // Type/input/interface/enum/union definition
            if let Some(caps) = TYPE_DEF.captures(stripped) {
                flush_type(
                    &mut records,
                    &current_type,
                    &current_doc,
                    &current_fields,
                    page_name,
                    site,
                    base_url,
                );
                let kind = caps[1].to_string();
                let name = caps[2].to_string();
                current_doc = std::mem::take(&mut pending_desc);
                current_type = Some((kind, name));
                current_fields = Vec::new();
                brace_depth =
                    stripped.matches('{').count() as i32 - stripped.matches('}').count() as i32;
                i += 1;
                continue;
            }

            // Directive definition
            if let Some(caps) = DIRECTIVE_DEF.captures(stripped) {
                flush_type(
                    &mut records,
                    &current_type,
                    &current_doc,
                    &current_fields,
                    page_name,
                    site,
                    base_url,
                );
                let name = format!("@{}", &caps[1]);
                let doc = std::mem::take(&mut pending_desc).join("\n");
                let body = format!("**Directive:** `{name}`\n\n{doc}");
                let anchor = Some(common::slugify(&name));
                common::flush_section(
                    &mut records,
                    &name,
                    2,
                    &anchor,
                    body.trim(),
                    page_name,
                    site,
                    common::build_url,
                    base_url,
                );
                current_type = None;
                current_doc = Vec::new();
                current_fields = Vec::new();
                i += 1;
                continue;
            }

            // Inside a type definition
            if current_type.is_some() && brace_depth > 0 {
                // Field with description
                if let Some(caps) = FIELD_DEF.captures(stripped) {
                    let fname = &caps[1];
                    let args = caps.get(2).map(|m| m.as_str()).unwrap_or("");
                    let ftype = caps[3].trim().trim_end_matches(',');
                    let desc = if !pending_desc.is_empty() {
                        format!(" — {}", pending_desc.join(" "))
                    } else {
                        String::new()
                    };
                    current_fields.push(format!("- `{fname}{args}: {ftype}`{desc}"));
                    pending_desc.clear();
                } else if let Some(caps) = ENUM_VALUE.captures(stripped) {
                    let desc = if !pending_desc.is_empty() {
                        format!(" — {}", pending_desc.join(" "))
                    } else {
                        String::new()
                    };
                    current_fields.push(format!("- `{}`{desc}", &caps[1]));
                    pending_desc.clear();
                }

                brace_depth += stripped.matches('{').count() as i32;
                brace_depth -= stripped.matches('}').count() as i32;

                if brace_depth <= 0 {
                    flush_type(
                        &mut records,
                        &current_type,
                        &current_doc,
                        &current_fields,
                        page_name,
                        site,
                        base_url,
                    );
                    current_type = None;
                    current_doc = Vec::new();
                    current_fields = Vec::new();
                    pending_desc.clear();
                }
            }

            i += 1;
        }

        flush_type(
            &mut records,
            &current_type,
            &current_doc,
            &current_fields,
            page_name,
            site,
            base_url,
        );

        records
    }
}

fn flush_type(
    records: &mut Vec<DocRecord>,
    type_def: &Option<(String, String)>,
    doc: &[String],
    fields: &[String],
    page_name: &str,
    site: &str,
    base_url: &str,
) {
    let (kind, name) = match type_def {
        Some((k, n)) => (k.clone(), n.clone()),
        None => return,
    };

    let title = format!("{kind} {name}");
    let mut body = String::new();

    if !doc.is_empty() {
        body.push_str(&doc.join("\n"));
        body.push_str("\n\n");
    }
    if !fields.is_empty() {
        body.push_str(&fields.join("\n"));
    }

    let body = body.trim().to_string();
    let anchor = Some(common::slugify(&name));
    common::flush_section(
        records,
        &title,
        1,
        &anchor,
        &body,
        page_name,
        site,
        common::build_url,
        base_url,
    );
}
