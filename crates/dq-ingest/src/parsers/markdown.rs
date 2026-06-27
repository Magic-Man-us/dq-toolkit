use super::Parser;
use dq_engine::DocRecord;

pub struct MarkdownParser;

impl Parser for MarkdownParser {
    fn extensions(&self) -> &[&str] {
        &["md", "mdx", "txt"]
    }

    fn parse(&self, content: &str, page_name: &str, site: &str, base_url: &str) -> Vec<DocRecord> {
        crate::splitter::split_markdown(content, page_name, site, base_url)
    }
}
