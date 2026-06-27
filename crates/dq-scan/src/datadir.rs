use std::path::PathBuf;

/// Where cloned repos are cached for scanning. See [`dq_engine::paths`] for the
/// cross-platform (Linux/macOS) layout this resolves to.
pub fn repo_cache_dir() -> PathBuf {
    dq_engine::paths::repo_cache_dir()
}
