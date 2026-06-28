//! Source fetching — URLs (llms.txt), local files, and git repos.

use crate::status;
use regex::Regex;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::time::Duration;

static DOC_URL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(https?://[^\s)]+\.(?:md|html?|rst|txt))\b").expect("DOC_URL_RE regex")
});

const MAX_WALK_DEPTH: usize = 20;
const MAX_RETRIES: u32 = 3;
const GIT_TIMEOUT_SECS: &str = "120";

/// The SSRF-guarded HTTP client, body cap, and URL validator now live in `dq-engine`
/// so the query-side `fetch` op shares the exact same outbound guard. Re-exported so
/// this module's call sites (`crate::source::*`) stay unchanged.
pub use dq_engine::fetch::{http_client, read_capped, validate_outbound_url};

pub fn fetch_url(url: &str) -> Result<String, String> {
    validate_outbound_url(url)?;
    let client = http_client();

    for attempt in 0..MAX_RETRIES {
        let response = client.get(url).send();

        match response {
            Ok(resp) => {
                let status = resp.status();
                if status.is_success() {
                    return read_capped(resp);
                }
                if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
                    if attempt < MAX_RETRIES - 1 {
                        let delay = Duration::from_millis(500 * 2u64.pow(attempt));
                        status!("  HTTP {status} — retrying in {}ms...", delay.as_millis());
                        std::thread::sleep(delay);
                        continue;
                    }
                    return Err(format!("HTTP {status} after {MAX_RETRIES} attempts: {url}"));
                }
                return Err(format!("HTTP {status}: {url}"));
            }
            Err(e) if e.is_timeout() && attempt < MAX_RETRIES - 1 => {
                let delay = Duration::from_millis(500 * 2u64.pow(attempt));
                status!("  Timeout — retrying in {}ms...", delay.as_millis());
                std::thread::sleep(delay);
                continue;
            }
            Err(e) => return Err(format!("HTTP error: {e}")),
        }
    }

    Err(format!("Failed after {MAX_RETRIES} attempts: {url}"))
}

/// Read an index (llms.txt): a local path is read directly, anything else is
/// fetched over HTTP. Lets a recipe patch in pages an upstream llms.txt omits.
fn index_body(index_url: &str) -> Result<String, String> {
    if index_url.starts_with("http://") || index_url.starts_with("https://") {
        fetch_url(index_url)
    } else {
        std::fs::read_to_string(index_url)
            .map_err(|e| format!("Cannot read local index {index_url}: {e}"))
    }
}

pub fn fetch_doc_urls(index_url: &str) -> Result<Vec<String>, String> {
    let body = index_body(index_url)?;
    Ok(DOC_URL_RE
        .find_iter(&body)
        .map(|m| m.as_str().to_string())
        .collect())
}

/// Like [`fetch_doc_urls`], but pairs each URL with the `## Section` heading it
/// falls under in the index (the llms.txt grouping), or `None` if it precedes the
/// first section. A `# ` top-level heading resets the section.
pub fn fetch_doc_url_sections(index_url: &str) -> Result<Vec<(String, Option<String>)>, String> {
    let body = index_body(index_url)?;
    let mut section: Option<String> = None;
    let mut out: Vec<(String, Option<String>)> = Vec::new();
    for line in body.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            section = Some(rest.trim().to_string());
        } else if line.starts_with("# ") {
            section = None;
        }
        for m in DOC_URL_RE.find_iter(line) {
            out.push((m.as_str().to_string(), section.clone()));
        }
    }
    Ok(out)
}

pub fn find_local_files(dir: &Path, pattern: &str, exclude: &[String]) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = Vec::new();
    let exts = parse_extensions(pattern);

    if pattern.contains("**") {
        walk_recursive(dir, dir, &exts, exclude, &mut files, 0);
    } else if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            // Skip symlinks — see walk_recursive: an untrusted repo could link a doc
            // file at a host path and have its target ingested.
            if entry.file_type().map(|t| t.is_symlink()).unwrap_or(true) {
                continue;
            }
            if path.is_file() && has_ext(&path, &exts) && !is_excluded(&path, dir, exclude) {
                files.push(path);
            }
        }
    }

    files.sort();
    files
}

fn is_excluded(path: &Path, base: &Path, exclude: &[String]) -> bool {
    if exclude.is_empty() {
        return false;
    }
    let rel = path.strip_prefix(base).unwrap_or(path);
    let rel_str = rel.to_string_lossy().to_lowercase();
    exclude.iter().any(|pattern| {
        let pattern = pattern.to_lowercase();
        rel_str.starts_with(&pattern)
            || rel_str.contains(&format!("/{pattern}"))
            || rel
                .components()
                .any(|c| c.as_os_str().to_string_lossy().to_lowercase() == pattern)
    })
}

fn parse_extensions(pattern: &str) -> Vec<String> {
    let ext_part = pattern.rsplit('.').next().unwrap_or("md");
    if ext_part.starts_with('{') && ext_part.ends_with('}') {
        ext_part[1..ext_part.len() - 1]
            .split(',')
            .map(|s| s.trim().to_string())
            .collect()
    } else {
        vec![ext_part.to_string()]
    }
}

fn has_ext(path: &Path, exts: &[String]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| exts.iter().any(|ext| ext == e))
}

const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    ".git",
    ".venv",
    "__pycache__",
    "dist",
    "build",
    ".next",
    ".nuxt",
];

static CLONE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn clone_repo(url: &str, branch: Option<&str>, docs_path: &str) -> Result<PathBuf, String> {
    dq_engine::validate::git_location(url)?;
    if let Some(b) = branch {
        dq_engine::validate::git_ref("branch", b)?;
    }
    dq_engine::validate::docs_path(docs_path)?;
    // Unique per call (pid + atomic counter) so concurrent clones — parallel tests or
    // a multi-recipe refresh — don't share, and clobber, one checkout directory.
    let seq = CLONE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = std::env::temp_dir().join(format!("dq-ingest-{}-{}", std::process::id(), seq));
    if tmp.exists() {
        let _ = std::fs::remove_dir_all(&tmp);
    }

    // We only ever read `docs_path`, so a sparse + partial clone fetches just that
    // subtree's blobs instead of the whole repo (e.g. sqlalchemy doc/build: 34MB ->
    // 8MB). Skip it when the docs path is the repo root (nothing to narrow) and fall
    // back to a full shallow clone if sparse setup fails, so ingest never breaks on it.
    let narrow = docs_path != "." && !docs_path.trim_matches('/').is_empty();
    if narrow {
        match sparse_clone(url, branch, docs_path, &tmp) {
            Ok(()) => return Ok(tmp),
            Err(e) => {
                status!("  sparse clone failed ({e}); falling back to full clone");
                let _ = std::fs::remove_dir_all(&tmp);
            }
        }
    }
    if let Err(e) = full_clone(url, branch, &tmp) {
        // git clone can leave a partial dir behind — clean up like the sparse path does.
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    Ok(tmp)
}

/// Apply the shared shallow-clone env (slow-connection abort) to a `git clone`.
fn clone_cmd(branch: Option<&str>) -> Command {
    let mut cmd = Command::new("git");
    cmd.args(["clone", "--depth", "1"]);
    cmd.env("GIT_HTTP_LOW_SPEED_LIMIT", "1000");
    cmd.env("GIT_HTTP_LOW_SPEED_TIME", GIT_TIMEOUT_SECS);
    if let Some(b) = branch {
        cmd.args(["--branch", b]);
    }
    cmd
}

/// Blobless, sparse shallow clone that checks out only `docs_path` — the bytes we
/// actually ingest. Errs (so the caller falls back to a full clone) if the clone,
/// the sparse-checkout, or the resulting path is missing.
fn sparse_clone(url: &str, branch: Option<&str>, docs_path: &str, tmp: &Path) -> Result<(), String> {
    let mut cmd = clone_cmd(branch);
    cmd.args(["--filter=blob:none", "--sparse"]);
    // `--` ends option parsing so an attacker-controlled `url` can't be read as a flag.
    cmd.arg("--").arg(url).arg(tmp);
    let out = cmd.output().map_err(|e| format!("git not found: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let sc = Command::new("git")
        .args(["-C", &tmp.to_string_lossy()])
        .args(["sparse-checkout", "set", "--", docs_path])
        .output()
        .map_err(|e| format!("git sparse-checkout: {e}"))?;
    if !sc.status.success() {
        return Err(String::from_utf8_lossy(&sc.stderr).trim().to_string());
    }
    if !tmp.join(docs_path).is_dir() {
        return Err(format!("docs path '{docs_path}' absent after sparse checkout"));
    }
    Ok(())
}

/// Full shallow clone (every file at HEAD) — used for repo-root docs paths and as
/// the sparse-clone fallback.
fn full_clone(url: &str, branch: Option<&str>, tmp: &Path) -> Result<(), String> {
    let mut cmd = clone_cmd(branch);
    cmd.arg("--").arg(url).arg(tmp);
    let output = cmd.output().map_err(|e| format!("git not found: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "git clone failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(())
}

pub fn cleanup_repo(path: &Path) {
    let _ = std::fs::remove_dir_all(path);
}

fn walk_recursive(
    dir: &Path,
    base: &Path,
    exts: &[String],
    exclude: &[String],
    files: &mut Vec<PathBuf>,
    depth: usize,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }

    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };

    for entry in entries.flatten() {
        let path = entry.path();
        // Skip symlinks. A cloned repo's contents are untrusted; a symlink under
        // docs_path (e.g. `docs/leak.md -> /etc/passwd`, or a dir link to `/`) would
        // otherwise be followed by the is_dir/is_file stat below and its target read
        // into the index. entry.file_type() is lstat-based, so it sees the link itself.
        if entry.file_type().map(|t| t.is_symlink()).unwrap_or(true) {
            continue;
        }
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            if name.starts_with('.') || SKIP_DIRS.contains(&name) {
                continue;
            }
        }
        // Path-relative exclude (e.g. "errors/generic", "shebang") — matches the same
        // way run_local's is_excluded does, against the path relative to `base`, so a
        // pattern prunes the right file/subtree rather than every same-named basename.
        if is_excluded(&path, base, exclude) {
            continue;
        }

        if path.is_dir() {
            walk_recursive(&path, base, exts, exclude, files, depth + 1);
        } else if path.is_file() && has_ext(&path, exts) {
            files.push(path);
        }
    }
}

#[cfg(test)]
mod doc_url_tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn find_local_files_skips_symlinks_to_outside_targets() {
        use std::os::unix::fs::symlink;
        let dir = std::env::temp_dir().join(format!("dq_symtest_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("real.md"), "# real\nbody text").unwrap();
        // A symlink pointing at a file outside the tree — the host-disclosure vector.
        let secret = std::env::temp_dir().join(format!("dq_secret_{}.md", std::process::id()));
        std::fs::write(&secret, "TOP SECRET").unwrap();
        symlink(&secret, dir.join("leak.md")).unwrap();

        let names: Vec<String> = find_local_files(&dir, "**/*.md", &[])
            .iter()
            .filter_map(|p| p.file_name().and_then(|n| n.to_str()).map(String::from))
            .collect();
        assert!(names.contains(&"real.md".to_string()), "real file is ingested");
        assert!(
            !names.contains(&"leak.md".to_string()),
            "symlink to an outside target must be skipped, not followed"
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_file(&secret);
    }

    #[test]
    fn exclude_matches_changelog_in_any_case_or_shape() {
        let base = Path::new("/repo");
        let pat = vec!["changelog".to_string()];
        // Root CHANGELOG.md, nested file, and a changelog/ dir component — any casing.
        for p in ["/repo/CHANGELOG.md", "/repo/docs/CHANGELOG.rst", "/repo/changelog/migration_20.html", "/repo/doc/build/Changelog/index.rst"] {
            assert!(is_excluded(Path::new(p), base, &pat), "should exclude {p}");
        }
        // A real doc that merely mentions the word elsewhere is kept.
        assert!(!is_excluded(Path::new("/repo/docs/logging.md"), base, &pat));
    }

    #[test]
    fn outbound_url_blocks_internal_and_nonhttp_targets() {
        // loopback / link-local / private / unspecified — IP literals, so no DNS.
        for u in [
            "http://127.0.0.1/secret",
            "http://[::1]/secret",
            "http://169.254.169.254/latest/meta-data/",
            "http://10.0.0.5/",
            "http://192.168.1.1/",
            "http://0.0.0.0/",
        ] {
            assert!(validate_outbound_url(u).is_err(), "should block {u}");
        }
        // non-http schemes are refused outright
        assert!(validate_outbound_url("file:///etc/passwd").is_err());
        assert!(validate_outbound_url("ftp://example.com/x").is_err());
        // a public IP literal is allowed (no name lookup needed)
        assert!(validate_outbound_url("https://1.1.1.1/").is_ok());
    }

    #[test]
    fn reads_doc_urls_from_a_local_index_file() {
        let p = std::env::temp_dir().join(format!("dq_idx_{}.txt", std::process::id()));
        std::fs::write(
            &p,
            "# index\n- [A](https://x.dev/docs/a/index.md)\n- [B](https://x.dev/docs/b/index.md): note\n",
        )
        .unwrap();
        let urls = fetch_doc_urls(p.to_str().unwrap()).unwrap();
        assert_eq!(
            urls,
            vec![
                "https://x.dev/docs/a/index.md".to_string(),
                "https://x.dev/docs/b/index.md".to_string()
            ]
        );
        let _ = std::fs::remove_file(&p);
    }
}
