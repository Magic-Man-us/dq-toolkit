use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;

#[derive(Debug, Clone, Deserialize)]
struct GhRepo {
    #[serde(rename = "nameWithOwner")]
    pub name_with_owner: String,
    pub name: String,
    #[serde(rename = "pushedAt")]
    pub pushed_at: Option<String>,
    #[serde(rename = "isArchived", default)]
    pub is_archived: bool,
}

#[derive(Default)]
struct SyncPlan {
    pub to_clone: Vec<GhRepo>,
    pub to_pull: Vec<GhRepo>,
    pub unchanged: Vec<String>,
    pub to_remove: Vec<String>,
}

fn diff(remote: &[GhRepo], state: &BTreeMap<String, String>) -> SyncPlan {
    let mut plan = SyncPlan::default();
    let mut present: HashSet<&str> = HashSet::new();
    for r in remote {
        if r.is_archived {
            continue;
        }
        present.insert(r.name.as_str());
        let pushed = r.pushed_at.clone().unwrap_or_default();
        match state.get(&r.name) {
            None => plan.to_clone.push(r.clone()),
            Some(prev) if *prev != pushed => plan.to_pull.push(r.clone()),
            Some(_) => plan.unchanged.push(r.name.clone()),
        }
    }
    for name in state.keys() {
        if !present.contains(name.as_str()) {
            plan.to_remove.push(name.clone());
        }
    }
    plan
}

fn state_path(cache: &Path) -> std::path::PathBuf {
    cache.join(".sync-state.json")
}

fn load_state(cache: &Path) -> BTreeMap<String, String> {
    match std::fs::read(state_path(cache)) {
        Ok(b) => serde_json::from_slice(&b).unwrap_or_default(),
        Err(_) => BTreeMap::new(),
    }
}

fn save_state(cache: &Path, state: &BTreeMap<String, String>) -> std::io::Result<()> {
    std::fs::create_dir_all(cache)?;
    let bytes = serde_json::to_vec_pretty(state).expect("serialize state");
    std::fs::write(state_path(cache), bytes)
}

fn gh_list() -> Result<Vec<GhRepo>, String> {
    let out = Command::new("gh")
        .args([
            "repo",
            "list",
            "--limit",
            "1000",
            "--json",
            "nameWithOwner,name,pushedAt,isArchived",
        ])
        .output()
        .map_err(|e| format!("failed to run gh (is it installed?): {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "gh repo list failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("parsing gh output: {e}"))
}

fn clone_or_pull(r: &GhRepo, cache: &Path) -> bool {
    // Single-owner assumption: repos are keyed/cloned by bare `name`, so two
    // repos with the same name from different owners would collide here. The
    // user's index is their own account only, so this holds (see spec).
    let dest = cache.join(&r.name);
    if dest.join(".git").exists() {
        let branch = Command::new("git")
            .arg("-C")
            .arg(&dest)
            .args(["rev-parse", "--abbrev-ref", "HEAD"])
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "HEAD".into());
        let fetched = Command::new("git")
            .arg("-C")
            .arg(&dest)
            .args(["fetch", "--depth", "1", "origin", &branch])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        let reset = fetched
            && Command::new("git")
                .arg("-C")
                .arg(&dest)
                .args(["reset", "--hard", "FETCH_HEAD"])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
        if reset {
            return true;
        }
        let _ = std::fs::remove_dir_all(&dest); // fall back to a fresh clone
    }
    Command::new("gh")
        .args(["repo", "clone", &r.name_with_owner])
        .arg(&dest)
        .args(["--", "--depth", "1", "--quiet"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn refresh(full: bool) -> Result<(), String> {
    if let Some(mut worker) = dq_engine::worker::command("dq_sync")? {
        worker
            .args(["repos", "--cache"])
            .arg(dq_engine::paths::repo_cache_dir());
        if full {
            worker.arg("--force");
        }
        let status = worker
            .status()
            .map_err(|e| format!("cannot launch repository worker: {e}"))?;
        return if status.success() {
            Ok(())
        } else {
            Err(format!("repository sync failed ({status})"))
        };
    }
    let cache = dq_engine::paths::repo_cache_dir();
    std::fs::create_dir_all(&cache)
        .map_err(|e| format!("cannot create {}: {e}", cache.display()))?;

    let remote = gh_list()?;
    let state = if full {
        BTreeMap::new()
    } else {
        load_state(&cache)
    };
    let plan = diff(&remote, &state);
    eprintln!(
        "dq-scan refresh: {} new, {} changed, {} unchanged, {} gone",
        plan.to_clone.len(),
        plan.to_pull.len(),
        plan.unchanged.len(),
        plan.to_remove.len()
    );

    // Phase A: clone/pull changed repos (network-bound → higher concurrency).
    // Track which actually succeeded — only those get their pushedAt persisted,
    // so a failed fetch/clone is retried next run instead of being silently
    // marked current and dropped from the index.
    let mut changed: Vec<GhRepo> = Vec::new();
    changed.extend(plan.to_clone.iter().cloned());
    changed.extend(plan.to_pull.iter().cloned());
    let net_workers = (crate::default_workers() * 8).min(32);
    let cache_ref = &cache;
    let succeeded: Mutex<HashSet<String>> = Mutex::new(HashSet::new());
    let succeeded_ref = &succeeded;
    crate::par_each(&changed, net_workers, |r| {
        if clone_or_pull(r, cache_ref) {
            succeeded_ref.lock().unwrap().insert(r.name.clone());
            eprintln!("  fetched {}", r.name);
        } else {
            eprintln!("  FAILED  {}", r.name);
        }
    });
    let succeeded = succeeded.into_inner().unwrap();

    // Removed repos: drop the clone dir. (`dq-sql index` prunes their code.db rows.)
    for name in &plan.to_remove {
        let _ = std::fs::remove_dir_all(cache.join(name));
        eprintln!("  removed {name}");
    }

    // Persist state: carry prior state forward, drop gone/archived repos, and
    // update pushedAt only for repos that succeeded this run. (Unchanged repos
    // already carry the correct value in `state`; failed ones keep their old
    // value — or stay absent — so they are re-detected next run.)
    let mut new_state = state.clone();
    for name in &plan.to_remove {
        new_state.remove(name);
    }
    for r in &remote {
        if r.is_archived {
            new_state.remove(&r.name);
        } else if succeeded.contains(&r.name) {
            new_state.insert(r.name.clone(), r.pushed_at.clone().unwrap_or_default());
        }
    }
    save_state(&cache, &new_state).map_err(|e| format!("saving state: {e}"))?;
    eprintln!("dq-scan refresh: synced clone cache (run `dq-sql index` to update code.db).");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn repo(name: &str, pushed: &str, archived: bool) -> GhRepo {
        GhRepo {
            name_with_owner: format!("me/{name}"),
            name: name.into(),
            pushed_at: Some(pushed.into()),
            is_archived: archived,
        }
    }

    #[test]
    fn diff_classifies_new_changed_unchanged_gone_archived() {
        let remote = vec![
            repo("a", "T2", false), // changed (state has T1)
            repo("b", "T1", false), // unchanged
            repo("c", "T1", false), // new
            repo("d", "T9", true),  // archived → treated as absent
        ];
        let mut state = BTreeMap::new();
        state.insert("a".to_string(), "T1".to_string());
        state.insert("b".to_string(), "T1".to_string());
        state.insert("z".to_string(), "T1".to_string()); // gone

        let p = diff(&remote, &state);
        assert_eq!(
            p.to_clone
                .iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>(),
            ["c"]
        );
        assert_eq!(
            p.to_pull
                .iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>(),
            ["a"]
        );
        assert_eq!(p.unchanged, ["b"]);
        let mut gone = p.to_remove.clone();
        gone.sort();
        assert_eq!(gone, ["z"]);
    }

    #[test]
    fn state_round_trips() {
        let dir = std::env::temp_dir().join(format!("dqsync_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mut m = BTreeMap::new();
        m.insert("a".to_string(), "T1".to_string());
        save_state(&dir, &m).unwrap();
        let loaded = load_state(&dir);
        assert_eq!(loaded.get("a").map(String::as_str), Some("T1"));
        assert_eq!(loaded.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
