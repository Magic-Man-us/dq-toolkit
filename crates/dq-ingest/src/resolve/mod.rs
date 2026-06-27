//! Read-only dependency resolver: detect a workspace's declared deps and
//! resolve each to its docs. Proposes; never ingests or mutates.

pub mod detect;
pub mod github;
pub mod registry;

use dq_engine::doc_sets::{DocSetManifest, IngestRecipe};

#[derive(Debug, Clone, PartialEq)]
pub struct Dep {
    pub name: String,
    pub ecosystem: String, // "python" | "rust" | "node"
}

#[derive(Debug, Clone, serde::Serialize, PartialEq)]
pub enum Status {
    #[allow(dead_code)]
    Covered,
    New,
    Unresolvable,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Candidate {
    pub name: String,
    pub ecosystem: String,
    pub status: Status,
    pub recipe: Option<IngestRecipe>,
    pub tags: Vec<String>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Proposal {
    pub covered: Vec<String>,
    pub candidates: Vec<Candidate>,
}

/// A dep is "covered" if an existing set is named for it, or has a recipe whose
/// location/site mentions the dep name.
fn covered_by(manifest: &DocSetManifest, dep: &Dep) -> bool {
    let n = dep.name.to_lowercase();
    manifest.sets.iter().any(|s| {
        s.name.to_lowercase() == n
            || s.ingest.iter().any(|r| {
                r.location.to_lowercase().contains(&n)
                    || r.site
                        .as_deref()
                        .map(|x| x.to_lowercase() == n)
                        .unwrap_or(false)
            })
    })
}

/// Detect deps under `root`, classify against `manifest`, resolve candidates.
/// Read-only: no clones, no writes. A dep whose package isn't in its registry is
/// Unresolvable; otherwise it's New with a recipe (url/git/pkg via select_recipe).
pub fn resolve(
    root: &std::path::Path,
    manifest: &DocSetManifest,
    probe: &impl github::Probe,
) -> Proposal {
    let mut covered = Vec::new();
    let mut candidates = Vec::new();
    for dep in detect::detect(root) {
        if covered_by(manifest, &dep) {
            covered.push(dep.name);
            continue;
        }
        let output = format!("{}.jsonl", dep.name.replace(['-', '.', '/'], "_"));
        match registry::fetch(&dep.ecosystem, &dep.name) {
            Some(body) => {
                let (repo, home) = registry::from_registry_json(&dep.ecosystem, &body);
                let recipe = github::select_recipe(
                    probe,
                    &dep.name,
                    &dep.ecosystem,
                    repo.as_deref(),
                    home.as_deref(),
                    &output,
                );
                candidates.push(Candidate {
                    name: dep.name,
                    ecosystem: dep.ecosystem.clone(),
                    status: Status::New,
                    recipe: Some(recipe),
                    tags: vec![dep.ecosystem],
                    reason: None,
                });
            }
            None => candidates.push(Candidate {
                name: dep.name,
                ecosystem: dep.ecosystem.clone(),
                status: Status::Unresolvable,
                recipe: None,
                tags: vec![dep.ecosystem],
                reason: Some("not found in its package registry".into()),
            }),
        }
    }
    Proposal {
        covered,
        candidates,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_marks_covered_and_classifies() {
        let d = std::env::temp_dir().join(format!("dqres_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("Cargo.toml"),
            "[dependencies]\nrusqlite = \"0\"\nzzz_nonexistent_crate_xyz_99 = \"0\"\n",
        )
        .unwrap();
        let manifest = dq_engine::doc_sets::parse(
            "[[sets]]\nname=\"rusqlite\"\ndata_dir=\"data\"\njsonl_files=[\"rusqlite.jsonl\"]\n",
        )
        .unwrap();

        struct NoProbe;
        impl github::Probe for NoProbe {
            fn url_has_llms(&self, _: &str) -> Option<String> {
                None
            }
            fn repo_docs(&self, _: &str, _: &str) -> Option<String> {
                None
            }
        }

        let p = resolve(&d, &manifest, &NoProbe);
        assert!(
            p.covered.contains(&"rusqlite".to_string()),
            "rusqlite is covered by the existing set"
        );
        assert!(
            p.candidates
                .iter()
                .any(|c| c.name == "zzz_nonexistent_crate_xyz_99"),
            "the unknown crate is a candidate"
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
