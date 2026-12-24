//! Local SQLite index, search sessions and citation storage shared by the CLI and MCP server.
pub use dq_store::{db, io, vectors};
pub mod docs;
pub mod index;
pub mod query;
pub mod records;
mod rerank;
pub mod scan;
pub mod session;

#[cfg(test)]
mod dump_tests;
