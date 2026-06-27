use crate::common;
use dq_engine::DocRecord;
use regex::Regex;
use std::sync::LazyLock;

use super::Parser;

// CREATE TABLE name (
static CREATE_TABLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)^\s*CREATE\s+TABLE\s+(?:IF\s+NOT\s+EXISTS\s+)?[`"]?(\w+)[`"]?"#).unwrap()
});

// CREATE INDEX name ON table
static CREATE_INDEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)^\s*CREATE\s+(?:UNIQUE\s+)?INDEX\s+(?:IF\s+NOT\s+EXISTS\s+)?[`"]?(\w+)[`"]?\s+ON\s+[`"]?(\w+)[`"]?"#).unwrap()
});

// CREATE VIEW name AS
static CREATE_VIEW: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)^\s*CREATE\s+(?:OR\s+REPLACE\s+)?VIEW\s+[`"]?(\w+)[`"]?"#).unwrap()
});

// CREATE FUNCTION/PROCEDURE name
static CREATE_FUNC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)^\s*CREATE\s+(?:OR\s+REPLACE\s+)?(?:FUNCTION|PROCEDURE)\s+[`"]?(\w+)[`"]?"#)
        .unwrap()
});

// CREATE TYPE name AS ENUM
static CREATE_TYPE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)^\s*CREATE\s+TYPE\s+[`"]?(\w+)[`"]?"#).unwrap());

// Column definition: name TYPE constraints
static COLUMN_DEF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)^\s+[`"]?(\w+)[`"]?\s+((?:SERIAL|BIGSERIAL|SMALLSERIAL|INTEGER|INT|BIGINT|SMALLINT|TEXT|VARCHAR|CHAR|BOOLEAN|BOOL|FLOAT|DOUBLE|REAL|NUMERIC|DECIMAL|DATE|TIMESTAMP|TIMESTAMPTZ|TIME|UUID|JSON|JSONB|BYTEA|BLOB|CLOB|BINARY|VARBINARY|BIT|MONEY|INET|CIDR|MACADDR|TSVECTOR|TSQUERY|XML|ARRAY|HSTORE|GEOMETRY|GEOGRAPHY)(?:\([^)]*\))?)(.*)"#).unwrap()
});

// SQL comment: -- text
static SQL_COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*--\s?(.*)").unwrap());

// Block comment start/end
static BLOCK_COMMENT_START: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/\*").unwrap());
static BLOCK_COMMENT_END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\*/").unwrap());

// COMMENT ON: COMMENT ON TABLE/COLUMN name IS 'text';
static COMMENT_ON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*COMMENT\s+ON\s+(TABLE|COLUMN|VIEW|FUNCTION|TYPE|INDEX)\s+([^\s]+)\s+IS\s+'([^']*)'").unwrap()
});

pub struct SqlParser;

impl Parser for SqlParser {
    fn extensions(&self) -> &[&str] {
        &["sql", "ddl"]
    }

    fn parse(&self, content: &str, page_name: &str, site: &str, base_url: &str) -> Vec<DocRecord> {
        let mut records: Vec<DocRecord> = Vec::new();
        let mut pending_comments: Vec<String> = Vec::new();
        let mut current_table: Option<String> = None;
        let mut current_doc: Vec<String> = Vec::new();
        let mut current_columns: Vec<String> = Vec::new();
        let mut in_block_comment = false;
        let mut block_comment_lines: Vec<String> = Vec::new();
        let mut object_comments: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();

        // First pass: collect COMMENT ON statements
        for line in content.lines() {
            if let Some(caps) = COMMENT_ON.captures(line) {
                let key = format!("{}.{}", caps[1].to_lowercase(), &caps[2]);
                object_comments.insert(key, caps[3].to_string());
            }
        }

        // Second pass: parse structure
        for line in content.lines() {
            let stripped = line.trim();

            // Block comments
            if in_block_comment {
                if BLOCK_COMMENT_END.is_match(stripped) {
                    in_block_comment = false;
                    pending_comments.append(&mut block_comment_lines);
                } else {
                    let cleaned = stripped.trim_start_matches('*').trim();
                    if !cleaned.is_empty() {
                        block_comment_lines.push(cleaned.to_string());
                    }
                }
                continue;
            }

            if BLOCK_COMMENT_START.is_match(stripped) && !BLOCK_COMMENT_END.is_match(stripped) {
                in_block_comment = true;
                block_comment_lines.clear();
                let after = stripped.split("/*").nth(1).unwrap_or("").trim();
                if !after.is_empty() {
                    block_comment_lines.push(after.to_string());
                }
                continue;
            }

            // Line comments
            if let Some(caps) = SQL_COMMENT.captures(stripped) {
                pending_comments.push(caps[1].to_string());
                continue;
            }

            if stripped.is_empty() {
                if current_table.is_none() {
                    pending_comments.clear();
                }
                continue;
            }

            // CREATE TABLE
            if let Some(caps) = CREATE_TABLE.captures(stripped) {
                flush_table(
                    &mut records,
                    &current_table,
                    &current_doc,
                    &current_columns,
                    &object_comments,
                    page_name,
                    site,
                    base_url,
                );
                let name = caps[1].to_string();
                current_doc = std::mem::take(&mut pending_comments);
                if let Some(comment) = object_comments.get(&format!("table.{name}")) {
                    current_doc.push(comment.clone());
                }
                current_table = Some(name);
                current_columns = Vec::new();
                continue;
            }

            // Column inside CREATE TABLE
            if current_table.is_some() {
                if let Some(caps) = COLUMN_DEF.captures(stripped) {
                    let col_name = &caps[1];
                    let col_type = &caps[2];
                    let rest = caps[3].trim().trim_end_matches(',');
                    let inline_comment = rest
                        .split("--")
                        .nth(1)
                        .map(|c| format!(" — {}", c.trim()))
                        .unwrap_or_default();
                    let comment_on = current_table
                        .as_ref()
                        .and_then(|t| object_comments.get(&format!("column.{t}.{col_name}")))
                        .map(|c| format!(" — {c}"))
                        .unwrap_or_default();
                    let doc = if !pending_comments.is_empty() {
                        format!(" — {}", pending_comments.join(" "))
                    } else if !inline_comment.is_empty() {
                        inline_comment
                    } else {
                        comment_on
                    };
                    current_columns.push(format!("- `{col_name}` {col_type}{doc}"));
                    pending_comments.clear();
                    continue;
                }

                // End of CREATE TABLE
                if stripped.starts_with(')') {
                    flush_table(
                        &mut records,
                        &current_table,
                        &current_doc,
                        &current_columns,
                        &object_comments,
                        page_name,
                        site,
                        base_url,
                    );
                    current_table = None;
                    current_doc = Vec::new();
                    current_columns = Vec::new();
                    pending_comments.clear();
                    continue;
                }
            }

            // CREATE VIEW
            if let Some(caps) = CREATE_VIEW.captures(stripped) {
                let name = &caps[1];
                let doc = if !pending_comments.is_empty() {
                    pending_comments.join("\n")
                } else {
                    object_comments
                        .get(&format!("view.{name}"))
                        .cloned()
                        .unwrap_or_default()
                };
                let body = format!("**View:** `{name}`\n\n{doc}");
                let anchor = Some(common::slugify(name));
                common::flush_section(
                    &mut records,
                    name,
                    2,
                    &anchor,
                    body.trim(),
                    page_name,
                    site,
                    common::build_url,
                    base_url,
                );
                pending_comments.clear();
            }

            // CREATE FUNCTION/PROCEDURE
            if let Some(caps) = CREATE_FUNC.captures(stripped) {
                let name = &caps[1];
                let doc = if !pending_comments.is_empty() {
                    pending_comments.join("\n")
                } else {
                    object_comments
                        .get(&format!("function.{name}"))
                        .cloned()
                        .unwrap_or_default()
                };
                let body = format!("**Function:** `{name}`\n\n{doc}");
                let anchor = Some(common::slugify(name));
                common::flush_section(
                    &mut records,
                    name,
                    2,
                    &anchor,
                    body.trim(),
                    page_name,
                    site,
                    common::build_url,
                    base_url,
                );
                pending_comments.clear();
            }

            // CREATE TYPE
            if let Some(caps) = CREATE_TYPE.captures(stripped) {
                let name = &caps[1];
                let doc = if !pending_comments.is_empty() {
                    pending_comments.join("\n")
                } else {
                    object_comments
                        .get(&format!("type.{name}"))
                        .cloned()
                        .unwrap_or_default()
                };
                let body = format!("**Type:** `{name}`\n\n{doc}");
                let anchor = Some(common::slugify(name));
                common::flush_section(
                    &mut records,
                    name,
                    2,
                    &anchor,
                    body.trim(),
                    page_name,
                    site,
                    common::build_url,
                    base_url,
                );
                pending_comments.clear();
            }

            // CREATE INDEX
            if let Some(caps) = CREATE_INDEX.captures(stripped) {
                let name = &caps[1];
                let table = &caps[2];
                let doc = if !pending_comments.is_empty() {
                    pending_comments.join("\n")
                } else {
                    String::new()
                };
                let body = format!("**Index:** `{name}` on `{table}`\n\n{doc}");
                let anchor = Some(common::slugify(name));
                common::flush_section(
                    &mut records,
                    name,
                    3,
                    &anchor,
                    body.trim(),
                    page_name,
                    site,
                    common::build_url,
                    base_url,
                );
                pending_comments.clear();
            }

            if current_table.is_none() {
                pending_comments.clear();
            }
        }

        flush_table(
            &mut records,
            &current_table,
            &current_doc,
            &current_columns,
            &object_comments,
            page_name,
            site,
            base_url,
        );

        records
    }
}

#[allow(clippy::too_many_arguments)] // table content + parser context passed positionally
fn flush_table(
    records: &mut Vec<DocRecord>,
    table: &Option<String>,
    doc: &[String],
    columns: &[String],
    _object_comments: &std::collections::HashMap<String, String>,
    page_name: &str,
    site: &str,
    base_url: &str,
) {
    let name = match table {
        Some(t) => t.clone(),
        None => return,
    };

    let mut body = format!("**Table:** `{name}`\n\n");
    if !doc.is_empty() {
        body.push_str(&doc.join("\n"));
        body.push_str("\n\n");
    }
    if !columns.is_empty() {
        body.push_str("**Columns:**\n");
        body.push_str(&columns.join("\n"));
    }

    let body = body.trim().to_string();
    let anchor = Some(common::slugify(&name));
    common::flush_section(
        records,
        &name,
        1,
        &anchor,
        &body,
        page_name,
        site,
        common::build_url,
        base_url,
    );
}
