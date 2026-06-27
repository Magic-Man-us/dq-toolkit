use crate::common;
use dq_engine::DocRecord;
use regex::Regex;
use std::sync::LazyLock;

use super::Parser;

// Org heading: * Title, ** Subtitle, *** Section
static HEADING_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\*{1,6})\s+(.+)").unwrap());

// Property drawer: :PROPERTIES: ... :END:
static PROPERTY_START: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*:PROPERTIES:\s*$").unwrap());

static PROPERTY_END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*:END:\s*$").unwrap());

// In-buffer settings: #+TITLE:, #+AUTHOR:, etc.
static SETTING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^#\+(\w+):\s*(.*)").unwrap());

// Source block: #+begin_src lang ... #+end_src
static SRC_BEGIN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^#\+begin_src\s*(\w*)").unwrap());

static SRC_END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^#\+end_src").unwrap());

// Example/quote/verse blocks
static BLOCK_BEGIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^#\+begin_(\w+)").unwrap());

static BLOCK_END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^#\+end_(\w+)").unwrap());

// Comment lines: # text (but not #+setting)
static COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^#\s(.*)").unwrap());

pub struct OrgModeParser;

impl Parser for OrgModeParser {
    fn extensions(&self) -> &[&str] {
        &["org"]
    }

    fn parse(&self, content: &str, page_name: &str, site: &str, base_url: &str) -> Vec<DocRecord> {
        let mut records: Vec<DocRecord> = Vec::new();

        // Extract title from #+TITLE if present
        let mut doc_title = page_name
            .replace('-', " ")
            .split_whitespace()
            .map(common::capitalize)
            .collect::<Vec<_>>()
            .join(" ");

        for line in content.lines() {
            if let Some(caps) = SETTING.captures(line) {
                if caps[1].eq_ignore_ascii_case("TITLE") {
                    doc_title = caps[2].trim().to_string();
                    break;
                }
            }
        }

        let mut current_title = doc_title;
        let mut current_level: i32 = 1;
        let mut current_anchor: Option<String> = None;
        let mut current_lines: Vec<String> = Vec::new();
        let mut in_property_drawer = false;
        let mut in_src_block = false;

        for line in content.lines() {
            // Skip property drawers
            if PROPERTY_START.is_match(line) {
                in_property_drawer = true;
                continue;
            }
            if in_property_drawer {
                if PROPERTY_END.is_match(line) {
                    in_property_drawer = false;
                }
                continue;
            }

            // Handle source blocks — convert to fenced code
            if let Some(caps) = SRC_BEGIN.captures(line) {
                let lang = caps.get(1).map(|m| m.as_str()).unwrap_or("");
                current_lines.push(format!("```{lang}"));
                in_src_block = true;
                continue;
            }

            if in_src_block {
                if SRC_END.is_match(line) {
                    current_lines.push("```".to_string());
                    in_src_block = false;
                } else {
                    current_lines.push(line.to_string());
                }
                continue;
            }

            // Handle other blocks (example, quote, verse)
            if let Some(caps) = BLOCK_BEGIN.captures(line) {
                let kind = caps[1].to_lowercase();
                if kind == "example" {
                    current_lines.push("```".to_string());
                } else if kind == "quote" {
                    current_lines.push(String::new());
                }
                continue;
            }
            if BLOCK_END.is_match(line) {
                current_lines.push("```".to_string());
                continue;
            }

            // Skip settings and comments
            if SETTING.is_match(line) || COMMENT.is_match(line) {
                continue;
            }

            // Headings
            if let Some(caps) = HEADING_RE.captures(line) {
                let body = current_lines.join("\n").trim().to_string();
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
                // Strip TODO keywords and tags from heading
                let raw_title = caps[2].trim().to_string();
                let title = raw_title
                    .trim_start_matches("TODO ")
                    .trim_start_matches("DONE ")
                    .trim_start_matches("STARTED ")
                    .to_string();
                // Strip trailing tags like :tag1:tag2:
                let title = if let Some(pos) = title.rfind(" :") {
                    title[..pos].trim().to_string()
                } else {
                    title
                };
                current_anchor = Some(common::slugify(&title));
                current_title = title;
                current_lines = Vec::new();
            } else {
                // Convert org markup to markdown-ish:
                // *bold* -> **bold**, /italic/ -> *italic*, =code= -> `code`, ~verbatim~ -> `verbatim`
                let converted = convert_org_markup(line);
                current_lines.push(converted);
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
            site,
            common::build_url,
            base_url,
        );

        records
    }
}

fn convert_org_markup(line: &str) -> String {
    use regex::Regex;
    use std::sync::LazyLock;

    // The `regex` crate has no look-around, so the leading word-boundary guard is a
    // captured group (start-of-line or a non-word char) that the replacement re-emits.
    // The trailing guard is unnecessary: the leading guard already prevents matching a
    // marker that opens mid-word, and capturing a trailing boundary would consume the
    // separator between two adjacent emphasised spans, leaving the second unconverted.
    static ORG_BOLD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(^|\W)\*([^\s*][^*]*[^\s*])\*").unwrap());
    static ORG_ITALIC: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(^|\W)/([^\s/][^/]*[^\s/])/").unwrap());
    static ORG_CODE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(^|\W)[=~]([^\s=~][^=~]*[^\s=~])[=~]").unwrap());
    static ORG_LINK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\[\[([^\]]+)\]\[([^\]]+)\]\]").unwrap());
    static ORG_LINK_BARE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\[\[([^\]]+)\]\]").unwrap());

    let s = ORG_BOLD.replace_all(line, "${1}**${2}**").to_string();
    let s = ORG_ITALIC.replace_all(&s, "${1}*${2}*").to_string();
    let s = ORG_CODE.replace_all(&s, "${1}`${2}`").to_string();
    let s = ORG_LINK.replace_all(&s, "[$2]($1)").to_string();
    let s = ORG_LINK_BARE.replace_all(&s, "$1").to_string();
    s
}

#[cfg(test)]
mod tests {
    use super::convert_org_markup;

    #[test]
    fn converts_emphasis_markup() {
        assert_eq!(convert_org_markup("a *bold* word"), "a **bold** word");
        assert_eq!(convert_org_markup("an /italic/ word"), "an *italic* word");
        assert_eq!(convert_org_markup("use =code= here"), "use `code` here");
    }

    #[test]
    fn does_not_match_markers_mid_word() {
        assert_eq!(convert_org_markup("a/b/c path"), "a/b/c path");
        assert_eq!(convert_org_markup("foo=bar=baz"), "foo=bar=baz");
    }

    #[test]
    fn converts_adjacent_spans_separated_by_one_space() {
        assert_eq!(convert_org_markup("*one* *two*"), "**one** **two**");
    }

    #[test]
    fn converts_links() {
        assert_eq!(
            convert_org_markup("[[https://x.com][label]]"),
            "[label](https://x.com)"
        );
        assert_eq!(convert_org_markup("[[https://x.com]]"), "https://x.com");
    }
}
