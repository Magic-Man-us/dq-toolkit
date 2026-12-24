//! Local SQLite index, search sessions and citation storage shared by the CLI and MCP server.
pub mod db;
pub mod docs;
mod embedding;
pub mod index;
pub mod io;
pub mod query;
pub mod records;
mod rerank;
pub mod scan;
pub mod session;
pub mod vectors;
