use super::Parser;
use dq_engine::DocRecord;

pub struct HtmlParser;

impl Parser for HtmlParser {
    fn extensions(&self) -> &[&str] {
        &["html", "htm"]
    }

    fn parse(&self, content: &str, page_name: &str, site: &str, base_url: &str) -> Vec<DocRecord> {
        let converted = dq_engine::html::html_to_text(content);
        crate::splitter::split_markdown(&converted, page_name, site, base_url)
    }
}
