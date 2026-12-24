//! Shared document records, source configuration, fetching and storage paths.
pub mod doc_sets;
pub mod fetch;
pub mod html;
mod models;
pub mod paths;
pub mod validate;
pub mod worker;

pub use models::DocRecord;
