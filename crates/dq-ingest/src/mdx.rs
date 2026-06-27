//! Universal doc content cleaner.
//!
//! Strips JSX/MDX wrappers, MkDocs admonitions, Docusaurus tabs,
//! HTML artifacts, and style attributes — preserving inner content.

use regex::Regex;
use std::sync::LazyLock;

// --- JSX/MDX component tags ---

// Standalone opening tag on its own line: <Tab title="foo">, <div style={{...}}>
static OPEN_TAG_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?m)^\s*<([A-Z][A-Za-z]*|div|section|article|aside|main|figure|figcaption)[^>]*>\s*$",
    )
    .expect("OPEN_TAG_LINE regex")
});

// Standalone closing tag on its own line
static CLOSE_TAG_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^\s*</[A-Za-z]+>\s*$").expect("CLOSE_TAG_LINE regex"));

// Self-closing tags anywhere: <img ... />, <br />, <hr />
static SELF_CLOSING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"<(?:img|br|hr|Frame|MCPServersTable)[^>]*/\s*>").expect("SELF_CLOSING regex")
});

// <abbr title="...">text</abbr> → text
static ABBR_TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"<abbr\s+title="[^"]*">([^<]*)</abbr>"#).expect("ABBR_TAG regex")
});

// Any remaining HTML tag (opening or closing): <div>, </span>, <a href="...">, etc.
static HTML_TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"</?(?:div|span|p|br|hr|img|a|em|strong|code|pre|ul|ol|li|table|tr|td|th|thead|tbody|sup|sub|section|article|aside|main|figure|figcaption|details|summary|abbr|cite|dfn|kbd|samp|var|mark|small|del|ins|s|u|b|i|q|blockquote)(?:\s[^>]*)?>")
        .expect("HTML_TAG regex")
});

// --- JSX attributes and style blocks ---

// style={{...}} (single or multi-line, but we process per-line so catch fragments)
static STYLE_ATTR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"style=\{\{[^}]*\}\}"#).expect("STYLE_ATTR regex"));

// className="..." or class="..."
static CLASS_ATTR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?:className|class)="[^"]*""#).expect("CLASS_ATTR regex"));

// Title attribute extraction: title="Some Title"
static TITLE_ATTR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"title\s*=\s*"([^"]*)""#).expect("TITLE_ATTR regex"));

// --- Code fence decorations ---

// theme={null} or theme={...} on code fences, possibly with filename between
static CODE_THEME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"```(\w*)(?:\s+\S+)*\s+theme=\{[^}]*\}").expect("CODE_THEME regex")
});

// --- MkDocs Material / PyMdown patterns ---

// //// tab | Title  →  **Title**
static MKDOCS_TAB: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^/{3,4}\s*tab\s*\|\s*(.+)$").expect("MKDOCS_TAB regex"));

// //// (bare close of tab block)
static MKDOCS_TAB_CLOSE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^/{3,4}\s*$").expect("MKDOCS_TAB_CLOSE regex"));

// !!! note "Title" or !!! warning or ??? tip "Title"
static ADMONITION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^(!!!|\?\?\?)\s*(\w+)\s*(?:"([^"]*)")?\s*$"#).expect("ADMONITION regex")
});

// ::: docusaurus admonitions
static DOCUSAURUS_ADMON: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^:::(\w*)(.*)$").expect("DOCUSAURUS_ADMON regex"));

// --- HTML entities ---

static HTML_ENTITY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"&(\w+);").expect("HTML_ENTITY regex"));

// --- Cleanup ---

static MULTI_BLANK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\n{3,}").expect("MULTI_BLANK regex"));

// llms.txt header lines that get prepended to fetched .md files
static LLMS_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^>\s*(##\s*Documentation Index|Fetch the complete|Use this file)")
        .expect("LLMS_HEADER regex")
});

// Blockquote that's really a description (first line after llms header)
static LEADING_BLOCKQUOTE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^>\s*(.+)$").expect("LEADING_BLOCKQUOTE regex"));

// Lines that are purely JSX style fragments (indented CSS properties)
static STYLE_FRAGMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(margin|padding|fontSize|fontWeight|fontStyle|opacity|display|textDecoration|minWidth|maxWidth|background|color|width|height)\s*:").expect("STYLE_FRAGMENT regex")
});

pub fn clean_mdx(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut in_style_block = false;
    let mut skip_leading_blockquotes = true;
    // Leading YAML frontmatter: 0 = before any content (may open with ---),
    // 1 = inside the frontmatter block, 2 = past it. Only a `---` as the file's
    // first content line opens frontmatter, so later `---` horizontal rules survive.
    let mut frontmatter = 0u8;

    for line in input.lines() {
        let trimmed = line.trim();

        match frontmatter {
            0 if trimmed.is_empty() => continue,
            0 if trimmed == "---" => {
                frontmatter = 1;
                continue;
            }
            0 => frontmatter = 2,
            1 => {
                if trimmed == "---" {
                    frontmatter = 2;
                }
                continue;
            }
            _ => {}
        }

        // Skip llms.txt header
        if LLMS_HEADER.is_match(trimmed) {
            continue;
        }

        // Skip leading blockquote descriptions (common in llms.txt fetched docs)
        if skip_leading_blockquotes && trimmed.starts_with('>') && !trimmed.starts_with("> #") {
            // Convert to plain text instead of skipping
            if let Some(caps) = LEADING_BLOCKQUOTE.captures(trimmed) {
                let text = &caps[1];
                if !text.trim().is_empty() {
                    output.push_str(text.trim());
                    output.push('\n');
                }
            }
            continue;
        }
        if !trimmed.is_empty() && !trimmed.starts_with('>') {
            skip_leading_blockquotes = false;
        }

        // Track and skip multi-line style={{...}} blocks
        if trimmed.contains("style={{") {
            in_style_block = true;
            continue;
        }
        if in_style_block {
            if trimmed.contains("}}") {
                in_style_block = false;
            }
            continue;
        }

        // Skip CSS property fragments that leaked from JSX
        if STYLE_FRAGMENT.is_match(trimmed) {
            continue;
        }

        // Skip standalone opening JSX tags — extract title as subheading
        if OPEN_TAG_LINE.is_match(trimmed) {
            if let Some(cap) = TITLE_ATTR.captures(trimmed) {
                let title = &cap[1];
                if !title.is_empty() {
                    output.push_str(&format!("**{title}**\n"));
                }
            }
            continue;
        }

        // Skip standalone closing tags
        if CLOSE_TAG_LINE.is_match(trimmed) {
            continue;
        }

        // MkDocs tab markers: //// tab | Title → **Title**
        if let Some(caps) = MKDOCS_TAB.captures(trimmed) {
            let title = caps[1].trim();
            output.push_str(&format!("**{title}**\n"));
            continue;
        }

        // MkDocs tab close: ////
        if MKDOCS_TAB_CLOSE.is_match(trimmed) {
            continue;
        }

        // Admonitions: !!! note "Title" → **Note: Title**
        if let Some(caps) = ADMONITION.captures(trimmed) {
            let kind = crate::common::capitalize(&caps[2]);
            let title = caps.get(3).map(|m| m.as_str()).unwrap_or("");
            if title.is_empty() {
                output.push_str(&format!("**{kind}:**\n"));
            } else {
                output.push_str(&format!("**{kind}: {title}**\n"));
            }
            continue;
        }

        // Docusaurus ::: admonitions
        if DOCUSAURUS_ADMON.is_match(trimmed) {
            continue;
        }

        let mut line = line.to_string();

        // Decode <abbr> tags → keep inner text
        line = ABBR_TAG.replace_all(&line, "$1").to_string();

        // Strip self-closing tags
        line = SELF_CLOSING.replace_all(&line, "").to_string();

        // Strip remaining HTML tags
        line = HTML_TAG.replace_all(&line, "").to_string();

        // Clean code block theme annotations
        line = CODE_THEME.replace_all(&line, "```$1").to_string();

        // Strip style and class attributes from inline elements
        line = STYLE_ATTR.replace_all(&line, "").to_string();
        line = CLASS_ATTR.replace_all(&line, "").to_string();

        // Decode HTML entities
        line = decode_entities(&line);

        let cleaned = line.trim_end();
        output.push_str(cleaned);
        output.push('\n');
    }

    // Collapse multiple blank lines
    let output = MULTI_BLANK.replace_all(&output, "\n\n");
    output.trim().to_string()
}

fn decode_entities(s: &str) -> String {
    HTML_ENTITY
        .replace_all(s, |caps: &regex::Captures| match &caps[1] {
            "amp" => "&".to_string(),
            "lt" => "<".to_string(),
            "gt" => ">".to_string(),
            "quot" => "\"".to_string(),
            "apos" => "'".to_string(),
            "nbsp" => " ".to_string(),
            "mdash" => "\u{2014}".to_string(),
            "ndash" => "\u{2013}".to_string(),
            "hellip" => "\u{2026}".to_string(),
            other => format!("&{other};"),
        })
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_leading_yaml_frontmatter_keeps_content() {
        let src = "---\ntitle: API Reference\ndescription: stuff\n---\n\n# API Reference\n\nBody text here.\n\n---\n\nMore after a rule.\n";
        let out = clean_mdx(src);
        assert!(
            !out.contains("title: API Reference"),
            "frontmatter stripped"
        );
        assert!(!out.contains("description: stuff"), "frontmatter stripped");
        assert!(out.contains("# API Reference"), "heading kept");
        assert!(out.contains("Body text here"), "body kept");
        assert!(
            out.contains("More after a rule"),
            "content after a later --- kept"
        );
    }

    #[test]
    fn no_frontmatter_is_unaffected() {
        let src = "# Title\n\nJust content, no frontmatter.\n";
        let out = clean_mdx(src);
        assert!(out.contains("# Title") && out.contains("Just content"));
    }
}
