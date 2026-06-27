//! RST (reStructuredText) to DocRecord splitter.
//!
//! Handles Sphinx-style RST docs: underline headings, labels, directives,
//! code blocks, cross-references, admonitions.

use dq_engine::DocRecord;
use regex::Regex;
use std::sync::LazyLock;

// RST cross-reference roles: :class:`Foo` -> `Foo`
static RST_REF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r":(?:ref|doc|class|func|meth|attr|mod|exc|obj|term|paramref|data|const|type):`~?\.?([^`<]*?)(?:<[^>]+>)?`")
        .expect("RST_REF regex")
});

// Simple roles: :pep:`484` -> 484
static RST_ROLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r":(?:pep|rfc|issue|ticket|wikipedia):`([^`]+)`").expect("RST_ROLE regex")
});

// External links: `text <url>`_ -> [text](url)
static RST_LINK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"`([^<`]+?)\s*<([^>]+)>`_+").expect("RST_LINK regex"));

// RST inline literals: ``foo`` -> `foo`
static RST_LITERAL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"``([^`]+)``").expect("RST_LITERAL regex"));

// RST labels: .. _some-label:
static RST_LABEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\.\.\s+_([^:]+):\s*$").expect("RST_LABEL regex"));

// Directives to skip entirely (content consumed until dedent)
// NOTE: admonitions (note, warning, tip, etc.) are NOT in this list — they're handled by ADMONITION_DIRECTIVE
static SKIP_DIRECTIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\.\.\s+(sidebar|container|seealso|deprecated|versionadded|versionchanged|versionremoved|include|toctree|rst-class|index|currentmodule|automodule|autoclass|autofunction|automethod|autoattribute|autosummary|testsetup|testcleanup|testcode|doctest|only|meta|raw|role|default-role|default-domain|highlight|tabularcolumns|centered|hlist|rubric|productionlist|glossary)\b")
        .expect("SKIP_DIRECTIVE regex")
});

// Admonition directives we want to keep as bold labels
static ADMONITION_DIRECTIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\.\.\s+(note|warning|tip|important|caution|danger|error|hint|attention|admonition)::\s*(.*)?$")
        .expect("ADMONITION_DIRECTIVE regex")
});

// Code block directives
static CODE_DIRECTIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\.\.\s+(?:sourcecode|code-block|code|literalinclude)::\s*(.*)$")
        .expect("CODE_DIRECTIVE regex")
});

// Comment lines (but not labels or directives)
static RST_COMMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\.\.\s+[^_\[|]").expect("RST_COMMENT regex"));

// Substitution definitions: .. |name| ...
static RST_SUBST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\.\.\s+\|").expect("RST_SUBST regex"));

const HEADING_CHARS: &[u8] = b"=-~^`.'+#*_";

fn has_indent(line: &str, n: usize) -> bool {
    n == 0 || (line.len() >= n && line.bytes().take(n).all(|b| b == b' '))
}

struct RstContext<'a> {
    page_name: &'a str,
    source_site: &'a str,
    base_url: &'a str,
}

pub fn split_rst(
    raw_content: &str,
    page_name: &str,
    source_site: &str,
    base_url: &str,
) -> Vec<DocRecord> {
    let lines: Vec<&str> = raw_content.lines().collect();
    let ctx = RstContext {
        page_name,
        source_site,
        base_url,
    };
    let mut records: Vec<DocRecord> = Vec::new();

    let mut current_title = title_from_page(page_name);
    let mut current_level: i32 = 1;
    let mut current_anchor: Option<String> = None;
    let mut current_lines: Vec<String> = Vec::new();

    let mut pending_label: Option<String> = None;
    let mut in_skip_directive = false;
    let mut skip_indent: usize = 0;
    let mut in_code_block = false;
    let mut code_indent: usize = 0;
    let mut code_started = false;

    // Track heading char hierarchy per-file (RST heading levels are per-document)
    let mut heading_chars_seen: Vec<(char, bool)> = Vec::new(); // (char, has_overline)

    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let stripped = line.trim();

        // --- RST labels: .. _some-label: ---
        if let Some(caps) = RST_LABEL.captures(stripped) {
            pending_label = Some(caps[1].to_string());
            i += 1;
            continue;
        }

        // --- Heading detection ---
        // RST heading = text line followed by underline of same+ length
        if !stripped.is_empty()
            && !stripped.starts_with('.')
            && !stripped.starts_with(' ')
            && i + 1 < lines.len()
        {
            let next = lines[i + 1].trim_end();
            if is_underline(next, stripped.len()) {
                // Check for overline (previous line)
                let has_overline = if !current_lines.is_empty() {
                    let prev = current_lines.last().map(|l| l.trim_end().to_string());
                    if let Some(ref p) = prev {
                        if is_underline(p, stripped.len()) && p.trim() == next.trim() {
                            current_lines.pop(); // remove overline from content
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    false
                };

                // Flush previous section
                let body = current_lines.join("\n").trim().to_string();
                crate::common::flush_section(
                    &mut records,
                    &current_title,
                    current_level,
                    &current_anchor,
                    &body,
                    ctx.page_name,
                    ctx.source_site,
                    crate::common::build_url_html,
                    ctx.base_url,
                );

                let underline_char = next.chars().next().unwrap();
                current_level =
                    resolve_heading_level(&mut heading_chars_seen, underline_char, has_overline);
                current_title = stripped.to_string();
                current_anchor = pending_label.take().or_else(|| Some(slugify(stripped)));
                current_lines = Vec::new();
                in_skip_directive = false;
                in_code_block = false;

                i += 2; // skip title + underline
                continue;
            }
        }

        // --- Inside code block ---
        if in_code_block {
            if stripped.is_empty() && !code_started {
                // skip blank lines before code content starts
                i += 1;
                continue;
            }
            if !stripped.is_empty() && !code_started {
                code_indent = line.len() - line.trim_start().len();
                code_started = true;
            }
            if code_started && !stripped.is_empty() && !has_indent(line, code_indent) {
                // Dedented — end code block
                current_lines.push("```".to_string());
                in_code_block = false;
                // Fall through to process this line normally
            } else {
                let code_line = if line.len() > code_indent {
                    &line[code_indent..]
                } else {
                    stripped
                };
                current_lines.push(code_line.to_string());
                i += 1;
                continue;
            }
        }

        // --- Code block directive ---
        if let Some(caps) = CODE_DIRECTIVE.captures(stripped) {
            let lang_raw = caps[1].trim().to_string();
            let lang = lang_raw.split('+').next().unwrap_or("").trim();
            let lang = if lang.is_empty() { "python" } else { lang };
            current_lines.push(format!("```{lang}"));
            in_code_block = true;
            code_indent = 0;
            code_started = false;
            i += 1;
            continue;
        }

        // --- Admonitions we keep (check BEFORE skip directives) ---
        if let Some(caps) = ADMONITION_DIRECTIVE.captures(stripped) {
            let kind = capitalize(&caps[1]);
            let title = caps.get(2).map(|m| m.as_str().trim()).unwrap_or("");
            if title.is_empty() {
                current_lines.push(format!("**{kind}:**"));
            } else {
                current_lines.push(format!("**{kind}: {title}**"));
            }
            i += 1;
            continue;
        }

        // --- Skip directives ---
        if SKIP_DIRECTIVE.is_match(stripped) {
            in_skip_directive = true;
            skip_indent = line.len() - line.trim_start().len() + 3;
            i += 1;
            continue;
        }

        if in_skip_directive {
            if stripped.is_empty() || has_indent(line, skip_indent) {
                i += 1;
                continue;
            }
            in_skip_directive = false;
        }

        // --- Substitution definitions ---
        if RST_SUBST.is_match(stripped) {
            i += 1;
            continue;
        }

        // --- Comments (but not code/labels) ---
        if RST_COMMENT.is_match(stripped) && !CODE_DIRECTIVE.is_match(stripped) {
            i += 1;
            continue;
        }

        // --- Directive options (:name: value) inside directive blocks ---
        if stripped.starts_with(':') && stripped.ends_with(':') && stripped.len() > 2 {
            // Likely a field list / directive option, skip
            i += 1;
            continue;
        }

        // Clear pending label on content
        pending_label = None;

        // Clean RST markup and add to current section
        let cleaned = clean_rst_line(line);
        current_lines.push(cleaned);
        i += 1;
    }

    // Close any open code block
    if in_code_block {
        current_lines.push("```".to_string());
    }

    // Flush last section
    let body = current_lines.join("\n").trim().to_string();
    crate::common::flush_section(
        &mut records,
        &current_title,
        current_level,
        &current_anchor,
        &body,
        ctx.page_name,
        ctx.source_site,
        crate::common::build_url_html,
        ctx.base_url,
    );

    records
}

fn clean_rst_line(line: &str) -> String {
    let s = RST_REF.replace_all(line, "`$1`");
    let s = RST_ROLE.replace_all(&s, "$1");
    let s = RST_LINK.replace_all(&s, "[$1]($2)");
    RST_LITERAL.replace_all(&s, "`$1`").into_owned()
}

fn is_underline(line: &str, min_len: usize) -> bool {
    let trimmed = line.trim_end();
    if trimmed.is_empty() || trimmed.len() < min_len {
        return false;
    }
    let first = trimmed.as_bytes()[0];
    if !HEADING_CHARS.contains(&first) {
        return false;
    }
    trimmed.bytes().all(|b| b == first)
}

/// RST heading levels are per-document based on order of appearance.
/// Track which (char, overline) combos we've seen and assign levels in order.
fn resolve_heading_level(seen: &mut Vec<(char, bool)>, ch: char, has_overline: bool) -> i32 {
    let key = (ch, has_overline);
    if let Some(pos) = seen.iter().position(|&k| k == key) {
        (pos + 1) as i32
    } else {
        seen.push(key);
        seen.len() as i32
    }
}

fn title_from_page(page_name: &str) -> String {
    let last = page_name.rsplit('/').next().unwrap_or(page_name);
    last.replace(['_', '-'], " ")
        .split_whitespace()
        .map(capitalize)
        .collect::<Vec<_>>()
        .join(" ")
}

fn slugify(s: &str) -> String {
    crate::common::slugify(s)
}

fn capitalize(s: &str) -> String {
    crate::common::capitalize(s)
}
