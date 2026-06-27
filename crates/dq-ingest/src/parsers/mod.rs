//! Parser registry — each format implements `Parser` and registers its extensions.
//!
//! To add a new format:
//! 1. Create `parsers/<name>.rs` implementing the `Parser` trait
//! 2. Add `mod <name>;` below
//! 3. Register in `all_parsers()`
//!
//! That's it. No other files need changing.

mod asciidoc;
mod graphql;
mod html;
mod jupyter;
mod manpage;
mod markdown;
mod orgmode;
mod protobuf;
mod rst;
mod sql;
mod xml;
mod yaml;

use dq_engine::DocRecord;

pub trait Parser: Send + Sync {
    fn extensions(&self) -> &[&str];
    fn parse(&self, content: &str, page_name: &str, site: &str, base_url: &str) -> Vec<DocRecord>;
}

static PARSERS: std::sync::LazyLock<Vec<Box<dyn Parser>>> = std::sync::LazyLock::new(all_parsers);

fn all_parsers() -> Vec<Box<dyn Parser>> {
    vec![
        Box::new(rst::RstParser),
        Box::new(html::HtmlParser),
        Box::new(asciidoc::AsciiDocParser),
        Box::new(manpage::ManPageParser),
        Box::new(jupyter::JupyterParser),
        Box::new(xml::XmlParser),
        Box::new(yaml::YamlParser),
        Box::new(protobuf::ProtobufParser),
        Box::new(sql::SqlParser),
        Box::new(graphql::GraphqlParser),
        Box::new(orgmode::OrgModeParser),
        Box::new(markdown::MarkdownParser), // last — fallback for .md, .mdx, .txt, and anything unknown
    ]
}

pub fn parse_file(
    content: &str,
    ext: &str,
    page_name: &str,
    site: &str,
    base_url: &str,
) -> Vec<DocRecord> {
    for parser in PARSERS.iter() {
        if parser.extensions().contains(&ext) {
            return parser.parse(content, page_name, site, base_url);
        }
    }
    PARSERS
        .last()
        .unwrap()
        .parse(content, page_name, site, base_url)
}

fn supported_extensions() -> Vec<&'static str> {
    PARSERS
        .iter()
        .flat_map(|p| p.extensions().iter().copied())
        .collect()
}

pub fn detect_glob(dir: &std::path::Path) -> String {
    let exts = supported_extensions();
    let found: Vec<&&str> = exts
        .iter()
        .filter(|ext| has_files_with_ext(dir, ext))
        .collect();

    if found.is_empty() {
        return format!("**/*.{{{}}}", exts.join(","));
    }
    if found.len() == 1 {
        return format!("**/*.{}", found[0]);
    }
    let ext_list: Vec<&str> = found.into_iter().copied().collect();
    format!("**/*.{{{}}}", ext_list.join(","))
}

fn has_files_with_ext(dir: &std::path::Path, ext: &str) -> bool {
    has_files_with_ext_depth(dir, ext, 0)
}

fn has_files_with_ext_depth(dir: &std::path::Path, ext: &str, depth: usize) -> bool {
    if depth > 3 {
        return false;
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some(ext) {
                return true;
            }
            if path.is_dir() && has_files_with_ext_depth(&path, ext, depth + 1) {
                return true;
            }
        }
    }
    false
}
