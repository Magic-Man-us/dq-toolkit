use super::Parser;
use dq_engine::DocRecord;

/// Handles XML-based doc formats (Javadoc XML, DITA, DocBook, generic XML).
/// Converts to HTML first, then uses the HTML parser pipeline.
pub struct XmlParser;

impl Parser for XmlParser {
    fn extensions(&self) -> &[&str] {
        &["xml", "dita", "docbook"]
    }

    fn parse(&self, content: &str, page_name: &str, site: &str, base_url: &str) -> Vec<DocRecord> {
        // XML docs are structurally similar to HTML — strip XML prologs and namespaces,
        // then feed through the HTML converter
        let cleaned = content
            .lines()
            .filter(|l| !l.trim().starts_with("<?xml"))
            .filter(|l| !l.trim().starts_with("<!DOCTYPE"))
            .collect::<Vec<_>>()
            .join("\n");

        let converted = dq_engine::html::html_to_text(&cleaned);
        crate::splitter::split_markdown(&converted, page_name, site, base_url)
    }
}
