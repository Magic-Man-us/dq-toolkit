//! HTML-to-text conversion lives in `dq-engine` so the query side (live `fetch`)
//! cleans pages the same way ingest does. Re-exported here for the parser call sites.

pub use dq_engine::html::html_to_text;
