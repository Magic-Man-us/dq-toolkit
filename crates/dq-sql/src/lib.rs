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

use std::path::PathBuf;

/// Path to the unified code+docs store. See [`dq_engine::paths`] for the layout.
pub fn db_path() -> PathBuf {
    dq_engine::paths::db_path()
}

/// Root of the cloned-repo cache that `index`/`rebuild` scan. See [`dq_engine::paths`].
pub fn cache_root() -> PathBuf {
    dq_engine::paths::repo_cache_dir()
}
