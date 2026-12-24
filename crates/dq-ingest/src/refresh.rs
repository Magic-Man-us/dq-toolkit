//! Per-source freshness: detect which upstreams changed (cheap signal), re-ingest
//! only those with a count-floor + atomic swap, and record durable state.

use dq_engine::doc_sets::{DocSetEntry, IngestRecipe};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
pub struct SourceState {
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub last_modified: Option<String>,
    #[serde(default)]
    pub checked_at: i64,
    #[serde(default)]
    pub ingested_at: i64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
pub struct RefreshState {
    #[serde(flatten)]
    pub by_output: BTreeMap<String, SourceState>,
}

pub fn state_path() -> PathBuf {
    dq_engine::paths::data_dir().join("refresh-state.json")
}

impl RefreshState {
    /// A missing or corrupt file yields an empty state (forces a re-check).
    pub fn load(path: &Path) -> RefreshState {
        match std::fs::read_to_string(path) {
            Ok(s) => serde_json::from_str(&s).unwrap_or_default(),
            Err(_) => RefreshState::default(),
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(self).unwrap())
    }
}

use std::fmt::Write as _;
use std::process::Command;

/// git change-signal: HEAD sha of `branch` (or HEAD) via `git ls-remote`.
pub fn git_head(location: &str, branch: Option<&str>) -> Result<String, String> {
    dq_engine::validate::git_location(location)?;
    if let Some(b) = branch {
        dq_engine::validate::git_ref("branch", b)?;
    }
    // `--` ends option parsing so neither `location` nor `branch` can be read as a
    // git flag (e.g. `--upload-pack=…`), even if validation is ever loosened.
    let out = Command::new("git")
        .arg("ls-remote")
        .arg("--")
        .arg(location)
        .arg(branch.unwrap_or("HEAD"))
        .output()
        .map_err(|e| format!("git ls-remote: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git ls-remote failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .filter(|s| s.len() == 40)
        .map(|s| s.to_string())
        .ok_or_else(|| format!("no ref for {location} {}", branch.unwrap_or("HEAD")))
}

/// Hash local file contents as well as names. An incomplete traversal cannot
/// certify freshness, so propagate errors rather than persisting a partial scan.
pub fn local_hash(dir: &str) -> std::io::Result<String> {
    fn walk(root: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
        for item in std::fs::read_dir(root)? {
            let entry = item?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                walk(&entry.path(), files)?;
            } else if kind.is_file() {
                files.push(entry.path());
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(Path::new(dir), &mut files)?;
    files.sort();
    let mut manifest = String::new();
    for file in files {
        use std::io::Read;
        let mut input = std::fs::File::open(&file)?;
        let mut hash = FNV_OFFSET;
        let mut buf = [0; 65536];
        loop {
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hash = extend_hash(hash, &buf[..n]);
        }
        let _ = writeln!(manifest, "{file:?}:{hash}");
    }
    Ok(fnv1a(manifest.as_bytes()))
}

/// url change-signal: prefer ETag/Last-Modified, else a hash of the index body.
/// A local-file index (a committed supplement) is hashed directly — it has no HTTP
/// headers and can't be fetched over the network.
pub fn url_signal(location: &str) -> Result<(String, Option<String>, Option<String>), String> {
    if !location.starts_with("http://") && !location.starts_with("https://") {
        let body = std::fs::read(location).map_err(|e| format!("read {location}: {e}"))?;
        return Ok((fnv1a(&body), None, None));
    }
    dq_engine::fetch::validate_outbound_url(location)?;
    let resp = dq_engine::fetch::http_client()
        .get(location)
        .send()
        .map_err(|e| format!("GET {location}: {e}"))?;
    let etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let last_mod = resp
        .headers()
        .get("last-modified")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let body = dq_engine::fetch::read_capped(resp).map_err(|e| format!("body {location}: {e}"))?;
    let rev = etag
        .clone()
        .or_else(|| last_mod.clone())
        .unwrap_or_else(|| fnv1a(body.as_bytes()));
    Ok((rev, etag, last_mod))
}

/// pkg change-signal: latest version from the registry for the recipe's lang.
pub fn pkg_version(location: &str, lang: Option<&str>) -> Result<String, String> {
    let lang = lang.unwrap_or("python");
    let url = match lang {
        "python" | "py" => format!("https://pypi.org/pypi/{location}/json"),
        "node" | "js" | "ts" => format!("https://registry.npmjs.org/{location}"),
        "rust" | "rs" => format!("https://crates.io/api/v1/crates/{location}"),
        other => return Err(format!("unknown pkg lang '{other}'")),
    };
    dq_engine::fetch::validate_outbound_url(&url)?;
    let resp = dq_engine::fetch::http_client()
        .get(&url)
        .header("User-Agent", "dq-toolkit-refresh")
        .send()
        .map_err(|e| format!("GET {url}: {e}"))?;
    let body = dq_engine::fetch::read_capped(resp).map_err(|e| format!("body {url}: {e}"))?;
    let v: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| format!("json {url}: {e}"))?;
    let ver = match lang {
        "python" | "py" => v["info"]["version"].as_str(),
        "node" | "js" | "ts" => v["dist-tags"]["latest"].as_str(),
        "rust" | "rs" => v["crate"]["max_stable_version"].as_str(),
        _ => None,
    };
    ver.map(|s| s.to_string())
        .ok_or_else(|| format!("no version in {url}"))
}

const FNV_OFFSET: u64 = 0xcbf29ce484222325;

fn fnv1a(bytes: &[u8]) -> String {
    format!("{:016x}", extend_hash(FNV_OFFSET, bytes))
}

fn extend_hash(mut h: u64, bytes: &[u8]) -> u64 {
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

type DynErr = Box<dyn std::error::Error>;

const DEFAULT_CADENCE_DAYS: i64 = 7;

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn count_lines(p: &Path) -> i64 {
    std::fs::read_to_string(p)
        .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count() as i64)
        .unwrap_or(0)
}

/// Re-ingest one recipe to `tmp` (fetch → dedup → write); returns the record count.
fn ingest_recipe(recipe: &IngestRecipe, set_name: &str, tmp: &Path) -> Result<usize, String> {
    use crate::commands::{ingest, pkg};
    let site = recipe.site.as_deref().unwrap_or(set_name);
    let base_url = recipe.base_url.as_deref().unwrap_or("");
    if !recipe.include.is_empty() && recipe.kind != "url" {
        eprintln!(
            "refresh: warning — `include` is only honored for url recipes; ignored for {} (kind '{}')",
            recipe.output, recipe.kind
        );
    }
    let ing = match recipe.kind.as_str() {
        "git" => ingest::run_git(
            &recipe.location,
            site,
            base_url,
            recipe.docs_path.as_deref().unwrap_or("docs"),
            recipe.branch.as_deref(),
            None,
            &recipe.exclude,
            recipe.url_style,
        )?,
        "url" => ingest::run_url(
            &recipe.location,
            site,
            base_url,
            recipe.url_style,
            &recipe.exclude,
            &recipe.include,
        )?,
        "local" => ingest::run_local(
            Path::new(&recipe.location),
            site,
            base_url,
            None,
            &recipe.exclude,
            recipe.url_style,
        )?,
        "pkg" => pkg::run_pkg(
            &recipe.location,
            recipe.lang.as_deref(),
            set_name,
            site,
            base_url,
        )?,
        other => return Err(format!("unknown recipe kind '{other}'")),
    };
    // coverage gate: a re-ingest that loses content or ships dead links is refused,
    // so the caller keeps the old data (the safety net for unattended refresh).
    let records = crate::common::normalize_and_dedup(ing.records);
    let mut audit = crate::audit::IngestAudit {
        pages: ing.pages,
        ..Default::default()
    };
    audit.run_spot_checks(&records);
    if !audit.passed(crate::audit::MIN_COVERAGE) {
        return Err(format!(
            "coverage gate failed: {}",
            audit.summary().lines().next().unwrap_or("")
        ));
    }
    crate::common::write_records_to(&records, tmp).map_err(|e| e.to_string())
}

/// Re-ingest changed recipes under `root` (which holds each set's `data_dir`).
/// `force` bypasses the cadence gate and the unchanged-signal short-circuit.
/// Returns the output files that were updated. Per-recipe errors are non-fatal:
/// the old data is kept and the recipe's revision is left unchanged.
pub fn refresh(
    entries: &[DocSetEntry],
    root: &Path,
    state_file: &Path,
    force: bool,
) -> Result<Vec<String>, DynErr> {
    let mut state = RefreshState::load(state_file);
    let mut changed: Vec<String> = Vec::new();
    let now = now_secs();

    for entry in entries {
        for recipe in &entry.ingest {
            if recipe.skip {
                eprintln!("refresh: {} skipped (skip = true)", recipe.output);
                continue;
            }
            let st = state.by_output.entry(recipe.output.clone()).or_default();
            let cadence = recipe
                .cadence_days
                .map(|d| d as i64)
                .unwrap_or(DEFAULT_CADENCE_DAYS)
                * 86400;
            let data_dir = root.join(&entry.data_dir);
            let dest = data_dir.join(&recipe.output);
            let can_skip = !force && dest.is_file();
            if can_skip && st.checked_at != 0 && now - st.checked_at < cadence {
                continue;
            }

            let (signal, etag, last_mod) = match recipe.kind.as_str() {
                "git" => match git_head(&recipe.location, recipe.branch.as_deref()) {
                    Ok(s) => (s, None, None),
                    Err(e) => {
                        eprintln!("refresh: {} signal failed (skipped): {e}", recipe.output);
                        continue;
                    }
                },
                "pkg" => match pkg_version(&recipe.location, recipe.lang.as_deref()) {
                    Ok(s) => (s, None, None),
                    Err(e) => {
                        eprintln!("refresh: {} signal failed (skipped): {e}", recipe.output);
                        continue;
                    }
                },
                "url" => match url_signal(&recipe.location) {
                    Ok((s, et, lm)) => (s, et, lm),
                    Err(e) => {
                        eprintln!("refresh: {} signal failed (skipped): {e}", recipe.output);
                        continue;
                    }
                },
                "local" => (local_hash(&recipe.location)?, None, None),
                other => {
                    eprintln!(
                        "refresh: {} unknown kind '{other}' (skipped)",
                        recipe.output
                    );
                    continue;
                }
            };

            let signal = if recipe.kind == "local" {
                fnv1a(format!("{}:{recipe:?}:{signal}", entry.name).as_bytes())
            } else {
                signal
            };
            st.checked_at = now;
            st.etag = etag.or_else(|| st.etag.take());
            st.last_modified = last_mod.or_else(|| st.last_modified.take());
            if can_skip && st.revision.as_deref() == Some(signal.as_str()) {
                continue;
            }

            if let Err(e) = std::fs::create_dir_all(&data_dir) {
                eprintln!(
                    "refresh: {} cannot create {}: {e}",
                    recipe.output,
                    data_dir.display()
                );
                continue;
            }
            let tmp = data_dir.join(format!(".{}.tmp", recipe.output));
            let old_count = count_lines(&dest);

            match ingest_recipe(recipe, &entry.name, &tmp) {
                Ok(n) if (n as i64) * 2 >= old_count => {
                    std::fs::rename(&tmp, &dest)?;
                    st.revision = Some(signal);
                    st.ingested_at = now;
                    changed.push(recipe.output.clone());
                }
                Ok(n) => {
                    let _ = std::fs::remove_file(&tmp);
                    eprintln!(
                        "refresh: {} ingested {n} records (< 50% of {old_count}) — kept old data",
                        recipe.output
                    );
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&tmp);
                    eprintln!(
                        "refresh: {} ingest failed (kept old data): {e}",
                        recipe.output
                    );
                }
            }
        }
    }

    state.save(state_file)?;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_signal_hashes_a_local_index_file() {
        // A committed local supplement (location is a path, not http) must hash,
        // not attempt an HTTP GET — otherwise refresh errors and skips the recipe.
        let p = std::env::temp_dir().join(format!("dqsig_{}.txt", std::process::id()));
        std::fs::write(&p, "- [A](https://x.dev/a/index.md)\n").unwrap();
        let (rev, etag, last_mod) = url_signal(p.to_str().unwrap()).expect("local index hashes");
        assert!(!rev.is_empty() && etag.is_none() && last_mod.is_none());
        // changing the file changes the signal
        std::fs::write(
            &p,
            "- [A](https://x.dev/a/index.md)\n- [B](https://x.dev/b/index.md)\n",
        )
        .unwrap();
        let (rev2, _, _) = url_signal(p.to_str().unwrap()).unwrap();
        assert_ne!(rev, rev2, "signal tracks file content changes");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn state_round_trips_and_tolerates_corruption() {
        let dir = std::env::temp_dir().join(format!("dqrefresh_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("refresh-state.json");

        let mut st = RefreshState::default();
        st.by_output.insert(
            "pydantic.jsonl".into(),
            SourceState {
                revision: Some("abc".into()),
                checked_at: 100,
                ingested_at: 90,
                ..Default::default()
            },
        );
        st.save(&p).unwrap();
        let back = RefreshState::load(&p);
        assert_eq!(
            back.by_output["pydantic.jsonl"].revision.as_deref(),
            Some("abc")
        );

        std::fs::write(&p, "{ not json").unwrap();
        assert_eq!(RefreshState::load(&p), RefreshState::default());

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn git(repo: &Path, args: &[&str]) {
        // Hermetic: pin identity and disable commit/tag signing via `-c` so the
        // helper ignores the host's global git config. Without this, a developer
        // (or CI box) with `commit.gpgsign=true` — common on both Linux and macOS
        // — would have every `git commit` here fail and leave no ref to read.
        std::process::Command::new("git")
            .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
            .arg("-C")
            .arg(repo)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
    }

    #[test]
    fn git_signal_reads_head_of_a_local_repo() {
        let dir = std::env::temp_dir().join(format!("dqsig_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = dir.join("r");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("f"), "x").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "one"]);

        let loc = repo.to_string_lossy().to_string();
        let sig1 = git_head(&loc, Some("main")).unwrap();
        assert_eq!(sig1.len(), 40);
        assert_eq!(git_head(&loc, Some("main")).unwrap(), sig1);

        std::fs::write(repo.join("g"), "y").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "two"]);
        assert_ne!(git_head(&loc, Some("main")).unwrap(), sig1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn git_head_rejects_argument_injection_location() {
        // `--upload-pack=<cmd>` runs the command before git fails — must be refused
        // before any subprocess spawns, not passed through as a positional.
        let err = git_head("--upload-pack=touch /tmp/dq_pwn;true", Some("HEAD")).unwrap_err();
        assert!(err.contains("location"), "rejected at validation: {err}");
        assert!(
            !std::path::Path::new("/tmp/dq_pwn").exists(),
            "no command should have run"
        );
    }

    #[test]
    fn local_signal_hashes_dir_contents() {
        let dir = std::env::temp_dir().join(format!("dqloc_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.md"), "hello").unwrap();
        let h1 = local_hash(&dir.to_string_lossy()).unwrap();
        std::fs::write(dir.join("b.md"), "world").unwrap();
        let h2 = local_hash(&dir.to_string_lossy()).unwrap();
        assert_ne!(h1, h2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn git_recipe(location: &str) -> IngestRecipe {
        IngestRecipe {
            kind: "git".into(),
            location: location.into(),
            output: "demo.jsonl".into(),
            site: Some("demo".into()),
            base_url: Some("https://x".into()),
            docs_path: Some("docs".into()),
            branch: Some("main".into()),
            lang: None,
            cadence_days: Some(0),
            url_style: dq_engine::doc_sets::UrlStyle::default(),
            exclude: Vec::new(),
            include: Vec::new(),
            skip: false,
        }
    }

    fn demo_entry(recipe: IngestRecipe) -> DocSetEntry {
        DocSetEntry {
            name: "demo".into(),
            display_name: "Demo".into(),
            description: String::new(),
            data_dir: "data".into(),
            optional_until_ingested: false,
            jsonl_files: vec!["demo.jsonl".into()],
            category_prefix: None,
            origin_rules: vec![],
            ingest: vec![recipe],
            tags: vec![],
        }
    }

    #[test]
    fn refresh_keeps_old_data_when_reingest_produces_nothing() {
        let root = std::env::temp_dir().join(format!("dqgate_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::write(
            root.join("data/demo.jsonl"),
            "{\"title\":\"Old\",\"anchor\":\"old\",\"heading_level\":2,\"md_text\":\"existing good content that is sufficiently long to be a real body indeed\",\"url\":\"https://x/demo#old\",\"page\":\"docs/demo\",\"source_site\":\"demo\"}\n",
        )
        .unwrap();
        let up = root.join("upstream");
        std::fs::create_dir_all(up.join("docs")).unwrap();
        git(&up, &["init", "-q", "-b", "main"]);
        // tag-soup only — no substantive content → no records produced
        std::fs::write(
            up.join("docs/intro.md"),
            "<Tabs>\n<Tab title=\"x\">\n</Tab>\n</Tabs>\n",
        )
        .unwrap();
        git(&up, &["add", "."]);
        git(&up, &["commit", "-qm", "one"]);

        let entry = demo_entry(git_recipe(&up.to_string_lossy()));
        let changed = refresh(
            std::slice::from_ref(&entry),
            &root,
            &root.join("s.json"),
            true,
        )
        .unwrap();
        assert!(changed.is_empty(), "empty re-ingest must not swap");
        assert!(
            std::fs::read_to_string(root.join("data/demo.jsonl"))
                .unwrap()
                .contains("existing good content"),
            "old data preserved"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn refresh_reingests_a_changed_git_source_and_skips_unchanged() {
        let root = std::env::temp_dir().join(format!("dqref_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let up = root.join("upstream");
        std::fs::create_dir_all(up.join("docs")).unwrap();
        git(&up, &["init", "-q", "-b", "main"]);
        std::fs::write(
            up.join("docs/intro.md"),
            "# Intro\n\nalpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu\n",
        )
        .unwrap();
        git(&up, &["add", "."]);
        git(&up, &["commit", "-qm", "one"]);

        let entry = demo_entry(git_recipe(&up.to_string_lossy()));
        let state_file = root.join("state.json");

        let changed = refresh(std::slice::from_ref(&entry), &root, &state_file, true).unwrap();
        assert_eq!(changed, vec!["demo.jsonl"]);
        assert!(data.join("demo.jsonl").exists());
        assert!(std::fs::read_to_string(data.join("demo.jsonl"))
            .unwrap()
            .contains("alpha"));

        let changed2 = refresh(std::slice::from_ref(&entry), &root, &state_file, false).unwrap();
        assert!(changed2.is_empty(), "unchanged HEAD → no re-ingest");

        std::fs::write(
            up.join("docs/intro.md"),
            "# Intro\n\nnu xi omicron pi rho sigma tau upsilon phi chi psi omega extra words here\n",
        )
        .unwrap();
        git(&up, &["add", "."]);
        git(&up, &["commit", "-qm", "two"]);
        let changed3 = refresh(std::slice::from_ref(&entry), &root, &state_file, false).unwrap();
        assert_eq!(changed3, vec!["demo.jsonl"]);
        assert!(std::fs::read_to_string(data.join("demo.jsonl"))
            .unwrap()
            .contains("omega"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
