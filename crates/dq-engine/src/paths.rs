//! Cross-platform resolution of dq's on-disk locations.
//!
//! dq follows the XDG base-directory convention on every supported platform:
//!   - data  → `$XDG_DATA_HOME`  or `~/.local/share`, then `dq/`
//!   - cache → `$XDG_CACHE_HOME` or `~/.cache`,        then `dq/`
//!
//! `~/.local/share` and `~/.cache` are equally valid on Linux and macOS, so a
//! single layout serves both hosts — the index and clone cache land in one
//! known place regardless of OS. Every crate routes through these helpers
//! rather than re-deriving the paths, so the layout is defined exactly once.
//!
//! Paths are built from `$HOME` / the XDG vars via `*_os` lookups, so they
//! tolerate non-UTF-8 components (legal on both platforms) and never panic.

use std::ffi::OsString;
use std::path::PathBuf;

/// `$HOME`, or `.` (current dir) when unset/empty — keeps resolution infallible.
fn home() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Resolve `env_value` (an XDG var) to a base dir, falling back to `~/<default_rel>`.
fn base_from(env_value: Option<OsString>, default_rel: &str) -> PathBuf {
    match env_value.filter(|v| !v.is_empty()) {
        Some(v) => PathBuf::from(v),
        None => home().join(default_rel),
    }
}

/// dq's data root: `$XDG_DATA_HOME/dq` or `~/.local/share/dq`.
pub fn data_dir() -> PathBuf {
    base_from(std::env::var_os("XDG_DATA_HOME"), ".local/share").join("dq")
}

/// dq's cache root: `$XDG_CACHE_HOME/dq` or `~/.cache/dq`.
pub fn cache_dir() -> PathBuf {
    base_from(std::env::var_os("XDG_CACHE_HOME"), ".cache").join("dq")
}

/// The unified code+docs SQLite store: `<data_dir>/code.db`.
pub fn db_path() -> PathBuf {
    data_dir().join("code.db")
}

/// Cloned repos cached for scanning: `<cache_dir>/repos`.
pub fn repo_cache_dir() -> PathBuf {
    cache_dir().join("repos")
}

#[cfg(test)]
mod tests {
    use super::*;

    // Suffix assertions hold no matter what HOME/XDG_* are set to in the
    // environment, so these stay deterministic even under parallel test runs.
    #[test]
    fn well_known_files_live_under_dq() {
        assert!(db_path().ends_with("dq/code.db"));
        assert!(repo_cache_dir().ends_with("dq/repos"));
        assert!(data_dir().ends_with("dq"));
        assert!(cache_dir().ends_with("dq"));
    }

    #[test]
    fn xdg_value_overrides_home_fallback() {
        let explicit = base_from(Some(OsString::from("/tmp/xdg-data")), ".local/share");
        assert_eq!(explicit, PathBuf::from("/tmp/xdg-data"));
    }

    #[test]
    fn empty_xdg_value_falls_back_to_home() {
        // Empty string must be treated as unset (the fallback is relative to HOME).
        let fell_back = base_from(Some(OsString::new()), ".local/share");
        assert!(fell_back.ends_with(".local/share"));
    }
}
