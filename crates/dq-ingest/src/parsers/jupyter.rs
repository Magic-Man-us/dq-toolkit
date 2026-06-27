use dq_engine::DocRecord;

use super::Parser;

/// Parses Jupyter notebooks (.ipynb) — extracts markdown cells and code cells
/// with their outputs as searchable documentation.
pub struct JupyterParser;

impl Parser for JupyterParser {
    fn extensions(&self) -> &[&str] {
        &["ipynb"]
    }

    fn parse(&self, content: &str, page_name: &str, site: &str, base_url: &str) -> Vec<DocRecord> {
        let notebook: serde_json::Value = match serde_json::from_str(content) {
            Ok(v) => v,
            Err(_) => return Vec::new(),
        };

        let cells = match notebook.get("cells").and_then(|c| c.as_array()) {
            Some(c) => c,
            None => return Vec::new(),
        };

        // Concatenate all markdown cells into one document, preserving code cells as fenced blocks
        let mut combined = String::new();
        for cell in cells {
            let cell_type = cell.get("cell_type").and_then(|t| t.as_str()).unwrap_or("");
            let source = cell
                .get("source")
                .and_then(|s| s.as_array())
                .map(|lines| {
                    lines
                        .iter()
                        .filter_map(|l| l.as_str())
                        .collect::<Vec<_>>()
                        .join("")
                })
                .unwrap_or_default();

            match cell_type {
                "markdown" => {
                    combined.push_str(&source);
                    combined.push_str("\n\n");
                }
                "code" if !source.trim().is_empty() => {
                    combined.push_str("```python\n");
                    combined.push_str(&source);
                    combined.push_str("\n```\n\n");
                }
                _ => {}
            }
        }

        crate::splitter::split_markdown(&combined, page_name, site, base_url)
    }
}
