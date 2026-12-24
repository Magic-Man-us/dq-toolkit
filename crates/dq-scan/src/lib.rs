//! Extract source symbols and references, build repository shards and sync checkouts.
mod extract;
mod extract_go;
mod extract_rust;
mod extract_ts;
pub mod navindex;
pub mod rawsearch;
mod refs;
mod schema;
pub mod shard;
mod slice;
pub mod sync;
mod tsutil;
mod walk;

use std::path::Path;

#[cfg(test)]
fn is_github_remote(remote: Option<&str>) -> bool {
    let Some(r) = remote else { return false };
    let after_scheme = r.split("://").last().unwrap_or(r);
    let host_part = match after_scheme.split_once(':') {
        Some((before, _)) => before,
        None => after_scheme,
    };
    let host = host_part.rsplit('@').next().unwrap_or(host_part);
    let host = host.split('/').next().unwrap_or(host);
    host == "github.com" || host.ends_with(".github.com")
}

fn default_workers() -> usize {
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    // Background SessionStart work sets DQ_MAX_THREADS to stay off the user's cores; a
    // user-initiated run leaves it unset and uses every core.
    match std::env::var("DQ_MAX_THREADS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
    {
        Some(cap) if cap >= 1 => cap.min(cores),
        _ => cores,
    }
}

fn par_each<T, F>(items: &[T], workers: usize, f: F)
where
    T: Sync,
    F: Fn(&T) + Sync,
{
    if items.is_empty() {
        return;
    }
    let workers = workers.max(1).min(items.len());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let next = &next;
    let f = &f;
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(move || loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if i >= items.len() {
                    break;
                }
                f(&items[i]);
            });
        }
    });
}

fn git_remote_of(root: &Path) -> Option<String> {
    // A linked worktree or submodule stores `.git` as a FILE (`gitdir: ...`)
    // rather than a directory, so `.git/config` won't resolve here and the repo
    // stays in the local view only. Normal clones have a real `.git/config`.
    let config = std::fs::read_to_string(root.join(".git/config")).ok()?;
    let mut in_origin = false;
    for line in config.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_origin = t.starts_with("[remote \"origin\"]");
            continue;
        }
        if in_origin {
            if let Some((key, val)) = t.split_once('=') {
                if key.trim() == "url" {
                    return Some(val.trim().to_string());
                }
            }
        }
    }
    None
}

pub fn repo_name_of(root: &Path) -> String {
    root.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("code")
        .to_string()
}

pub use walk::source_inventory;

/// Read a complete inventory once so definitions and text refer to identical bytes.
pub fn read_sources(root: &Path) -> std::io::Result<std::collections::BTreeMap<String, String>> {
    source_inventory(root)?
        .into_iter()
        .map(|file| {
            let rel = file.strip_prefix(root).map_err(std::io::Error::other)?;
            Ok((rel.display().to_string(), std::fs::read_to_string(&file)?))
        })
        .collect()
}

/// Best-effort scanner for callers that do not publish a durable index.
pub fn index_repo(root: &Path) -> shard::Shard {
    let sources = walk::list_source_files(root)
        .into_iter()
        .filter_map(|path| {
            let name = path.strip_prefix(root).ok()?.to_str()?.to_owned();
            Some((name, std::fs::read_to_string(path).ok()?))
        })
        .collect();
    index_sources(root, &sources).expect("supported files from the scanner inventory")
}

/// Extract a shard from a complete snapshot or a batch of changed source files.
pub fn index_sources(
    root: &Path,
    sources: &std::collections::BTreeMap<String, String>,
) -> std::io::Result<shard::Shard> {
    let scan = walk::scan_sources(sources)?;
    let site = repo_name_of(root);
    let mut records = Vec::new();
    let mut defs = Vec::new();
    let mut metas = Vec::new();
    let mut edges = Vec::new();
    for (rel, module) in &scan.modules {
        let source = &sources[rel];
        let slice = slice::module_to_records(source, module, rel, &site);
        records.extend(slice.records);
        defs.extend(slice.defs);
        metas.extend(slice.metas);
        edges.extend(slice.edges);
    }
    Ok(shard::Shard {
        git_remote: git_remote_of(root),
        root: root.to_path_buf(),
        records,
        defs,
        refs: scan.refs,
        metas,
        edges,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_github_remote_matches_only_real_github_hosts() {
        assert!(is_github_remote(Some("https://github.com/o/r.git")));
        assert!(is_github_remote(Some("git@github.com:o/r.git")));
        assert!(is_github_remote(Some("ssh://git@github.com/o/r")));
        assert!(!is_github_remote(Some("https://notgithub.com/o/r")));
        assert!(!is_github_remote(Some("https://github.com.evil.test/o/r")));
        assert!(!is_github_remote(Some("git@gitlab.com:o/r.git")));
        assert!(!is_github_remote(None));
    }

    #[test]
    fn par_each_visits_every_item_exactly_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let items: Vec<usize> = (0..1000).collect();
        let seen: Vec<AtomicUsize> = (0..1000).map(|_| AtomicUsize::new(0)).collect();
        par_each(&items, 8, |&i| {
            seen[i].fetch_add(1, Ordering::Relaxed);
        });
        assert!(seen.iter().all(|c| c.load(Ordering::Relaxed) == 1));
    }

    #[test]
    fn par_each_empty_is_noop() {
        let items: Vec<usize> = vec![];
        par_each(&items, 4, |_| panic!("should not run"));
    }
}
