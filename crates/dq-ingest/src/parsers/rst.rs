use super::Parser;
use dq_engine::DocRecord;

pub struct RstParser;

impl Parser for RstParser {
    fn extensions(&self) -> &[&str] {
        &["rst"]
    }

    fn parse(&self, content: &str, page_name: &str, site: &str, base_url: &str) -> Vec<DocRecord> {
        crate::rst::split_rst(content, page_name, site, base_url)
    }
}
