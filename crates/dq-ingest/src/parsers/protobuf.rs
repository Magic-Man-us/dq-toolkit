use crate::common;
use dq_engine::DocRecord;
use regex::Regex;
use std::sync::LazyLock;

use super::Parser;

// Service definition: service FooService {
static SERVICE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^service\s+(\w+)\s*\{").unwrap());

// Message definition: message FooRequest {
static MESSAGE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^message\s+(\w+)\s*\{").unwrap());

// Enum definition: enum Status {
static ENUM_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^enum\s+(\w+)\s*\{").unwrap());

// RPC method: rpc GetUser (GetUserRequest) returns (GetUserResponse) {
static RPC_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*rpc\s+(\w+)\s*\(([^)]*)\)\s*returns\s*\(([^)]*)\)").unwrap());

// Field: string name = 1;  or  repeated Foo items = 2;
static FIELD_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^\s*(?:optional\s+|repeated\s+|required\s+|map<[^>]+>\s+)?(\S+)\s+(\w+)\s*=\s*(\d+)",
    )
    .unwrap()
});

// Single-line comment: // text
static COMMENT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*//\s?(.*)").unwrap());

// Package declaration: package foo.bar;
static PACKAGE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^package\s+([\w.]+)\s*;").unwrap());

pub struct ProtobufParser;

impl Parser for ProtobufParser {
    fn extensions(&self) -> &[&str] {
        &["proto"]
    }

    fn parse(&self, content: &str, page_name: &str, site: &str, base_url: &str) -> Vec<DocRecord> {
        let mut records: Vec<DocRecord> = Vec::new();
        let mut package = String::new();
        let mut pending_comments: Vec<String> = Vec::new();
        let mut current_parent: Option<String> = None;
        let mut current_doc: Vec<String> = Vec::new();
        let mut current_members: Vec<String> = Vec::new();
        let mut brace_depth: i32 = 0;

        for line in content.lines() {
            let stripped = line.trim();

            // Collect package
            if let Some(caps) = PACKAGE_RE.captures(stripped) {
                package = caps[1].to_string();
                continue;
            }

            // Collect comments
            if let Some(caps) = COMMENT_RE.captures(stripped) {
                pending_comments.push(caps[1].to_string());
                continue;
            }

            // Skip empty lines (reset comment accumulator only if not adjacent to a definition)
            if stripped.is_empty() {
                if current_parent.is_none() {
                    pending_comments.clear();
                }
                continue;
            }

            // Service definition
            if let Some(caps) = SERVICE_RE.captures(stripped) {
                flush_parent(
                    &mut records,
                    &current_parent,
                    &current_doc,
                    &current_members,
                    &package,
                    page_name,
                    site,
                    base_url,
                );
                current_parent = Some(format!("service {}", &caps[1]));
                current_doc = std::mem::take(&mut pending_comments);
                current_members = Vec::new();
                brace_depth = 1;
                continue;
            }

            // Message definition
            if let Some(caps) = MESSAGE_RE.captures(stripped) {
                if brace_depth == 0 {
                    flush_parent(
                        &mut records,
                        &current_parent,
                        &current_doc,
                        &current_members,
                        &package,
                        page_name,
                        site,
                        base_url,
                    );
                    current_parent = Some(format!("message {}", &caps[1]));
                    current_doc = std::mem::take(&mut pending_comments);
                    current_members = Vec::new();
                } else {
                    // Nested message — add as member
                    let doc = if !pending_comments.is_empty() {
                        format!(" — {}", pending_comments.join(" "))
                    } else {
                        String::new()
                    };
                    current_members.push(format!("- `message {}`{}", &caps[1], doc));
                    pending_comments.clear();
                }
                brace_depth += 1;
                continue;
            }

            // Enum definition
            if let Some(caps) = ENUM_RE.captures(stripped) {
                if brace_depth == 0 {
                    flush_parent(
                        &mut records,
                        &current_parent,
                        &current_doc,
                        &current_members,
                        &package,
                        page_name,
                        site,
                        base_url,
                    );
                    current_parent = Some(format!("enum {}", &caps[1]));
                    current_doc = std::mem::take(&mut pending_comments);
                    current_members = Vec::new();
                } else {
                    let doc = if !pending_comments.is_empty() {
                        format!(" — {}", pending_comments.join(" "))
                    } else {
                        String::new()
                    };
                    current_members.push(format!("- `enum {}`{}", &caps[1], doc));
                    pending_comments.clear();
                }
                brace_depth += 1;
                continue;
            }

            // RPC method (inside service)
            if let Some(caps) = RPC_RE.captures(stripped) {
                let doc = if !pending_comments.is_empty() {
                    format!(" — {}", pending_comments.join(" "))
                } else {
                    String::new()
                };
                current_members.push(format!(
                    "- `rpc {}({}) returns ({})`{}",
                    &caps[1],
                    caps[2].trim(),
                    caps[3].trim(),
                    doc
                ));
                pending_comments.clear();
                continue;
            }

            // Field (inside message)
            if let Some(caps) = FIELD_RE.captures(stripped) {
                let doc = if !pending_comments.is_empty() {
                    format!(" — {}", pending_comments.join(" "))
                } else {
                    String::new()
                };
                current_members.push(format!(
                    "- `{} {}` = {}{}",
                    &caps[1], &caps[2], &caps[3], doc
                ));
                pending_comments.clear();
                continue;
            }

            // Track braces
            brace_depth += stripped.matches('{').count() as i32;
            brace_depth -= stripped.matches('}').count() as i32;

            if brace_depth <= 0 && current_parent.is_some() {
                flush_parent(
                    &mut records,
                    &current_parent,
                    &current_doc,
                    &current_members,
                    &package,
                    page_name,
                    site,
                    base_url,
                );
                current_parent = None;
                current_doc = Vec::new();
                current_members = Vec::new();
                brace_depth = 0;
            }

            pending_comments.clear();
        }

        flush_parent(
            &mut records,
            &current_parent,
            &current_doc,
            &current_members,
            &package,
            page_name,
            site,
            base_url,
        );

        records
    }
}

#[allow(clippy::too_many_arguments)] // parent content + parser context passed positionally
fn flush_parent(
    records: &mut Vec<DocRecord>,
    parent: &Option<String>,
    doc: &[String],
    members: &[String],
    package: &str,
    page_name: &str,
    site: &str,
    base_url: &str,
) {
    let title = match parent {
        Some(t) => t.clone(),
        None => return,
    };

    let mut body = String::new();
    if !package.is_empty() {
        body.push_str(&format!("Package: `{package}`\n\n"));
    }
    if !doc.is_empty() {
        body.push_str(&doc.join("\n"));
        body.push_str("\n\n");
    }
    if !members.is_empty() {
        body.push_str(&members.join("\n"));
    }

    let body = body.trim().to_string();
    let anchor = Some(common::slugify(&title));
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
