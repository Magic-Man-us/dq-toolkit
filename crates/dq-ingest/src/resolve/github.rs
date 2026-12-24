use dq_engine::doc_sets::IngestRecipe;

/// Normalize any repository URL to ("owner","repo") if it's a GitHub URL.
pub fn github_owner_repo(url: &str) -> Option<(String, String)> {
    let u = url.trim().trim_start_matches("git+");
    let rest = if let Some(r) = u.strip_prefix("github:") {
        r
    } else {
        u.split("github.com").nth(1)?.trim_start_matches([':', '/'])
    };
    let mut parts = rest.split('/');
    let owner = parts.next()?.to_string();
    let repo = parts.next()?.trim_end_matches(".git").to_string();
    (!owner.is_empty() && !repo.is_empty()).then_some((owner, repo))
}

/// Network probes the resolver needs; a test impl returns canned answers.
pub trait Probe {
    /// Some(llms_url) if `<homepage>/llms.txt` exists.
    fn url_has_llms(&self, homepage: &str) -> Option<String>;
    /// Some(default_branch) if the GitHub repo has a `docs/` dir; None otherwise.
    fn repo_docs(&self, owner: &str, repo: &str) -> Option<String>;
}

/// Pick the ingest recipe for a candidate. Priority: llms.txt > docs/ > pkg.
pub fn select_recipe(
    p: &impl Probe,
    name: &str,
    ecosystem: &str,
    repo: Option<&str>,
    homepage: Option<&str>,
    output: &str,
) -> IngestRecipe {
    if let Some(hp) = homepage {
        if let Some(llms) = p.url_has_llms(hp) {
            return recipe(
                "url",
                &llms,
                output,
                name,
                Some(hp.trim_end_matches('/')),
                None,
                None,
                None,
            );
        }
    }
    if let Some(r) = repo {
        if let Some((owner, rp)) = github_owner_repo(r) {
            if let Some(branch) = p.repo_docs(&owner, &rp) {
                let loc = format!("https://github.com/{owner}/{rp}.git");
                let base = homepage.map(|h| h.trim_end_matches('/').to_string());
                return recipe(
                    "git",
                    &loc,
                    output,
                    name,
                    base.as_deref(),
                    Some("docs"),
                    Some(&branch),
                    None,
                );
            }
        }
    }
    recipe(
        "pkg",
        name,
        output,
        name,
        homepage.map(|h| h.trim_end_matches('/')),
        None,
        None,
        Some(ecosystem),
    )
}

#[allow(clippy::too_many_arguments)]
fn recipe(
    kind: &str,
    location: &str,
    output: &str,
    site: &str,
    base_url: Option<&str>,
    docs_path: Option<&str>,
    branch: Option<&str>,
    lang: Option<&str>,
) -> IngestRecipe {
    IngestRecipe {
        kind: kind.into(),
        location: location.into(),
        output: output.into(),
        site: Some(site.into()),
        base_url: base_url.map(str::to_string),
        docs_path: docs_path.map(str::to_string),
        branch: branch.map(str::to_string),
        lang: lang.map(str::to_string),
        cadence_days: None,
        url_style: dq_engine::doc_sets::UrlStyle::default(),
        exclude: Vec::new(),
        include: Vec::new(),
        skip: false,
    }
}

/// Live network probe: HEAD the homepage's llms.txt; query the GitHub API for the
/// repo's default branch + a docs/ dir. Uses a gh/GITHUB_TOKEN token when available.
pub struct LiveProbe;

impl Probe for LiveProbe {
    fn url_has_llms(&self, homepage: &str) -> Option<String> {
        let url = format!("{}/llms.txt", homepage.trim_end_matches('/'));
        let ok = dq_engine::fetch::http_client()
            .get(&url)
            .send()
            .map(|r| r.status().is_success())
            .unwrap_or(false);
        ok.then_some(url)
    }

    fn repo_docs(&self, owner: &str, repo: &str) -> Option<String> {
        let token = std::process::Command::new("gh")
            .args(["auth", "token"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|t| !t.is_empty())
            .or_else(|| std::env::var("GITHUB_TOKEN").ok());

        let get = |url: &str| {
            let mut req = dq_engine::fetch::http_client()
                .get(url)
                .header("User-Agent", "dq-toolkit-resolve");
            if let Some(t) = &token {
                req = req.header("Authorization", format!("Bearer {t}"));
            }
            req.send()
        };

        let resp = get(&format!("https://api.github.com/repos/{owner}/{repo}")).ok()?;
        let body = dq_engine::fetch::read_capped(resp).ok()?;
        let v: serde_json::Value = serde_json::from_str(&body).ok()?;
        let branch = v["default_branch"].as_str()?.to_string();
        let ok = get(&format!(
            "https://api.github.com/repos/{owner}/{repo}/contents/docs?ref={branch}"
        ))
        .map(|r| r.status().is_success())
        .unwrap_or(false);
        ok.then_some(branch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct T {
        llms: bool,
        docs: bool,
    }

    impl Probe for T {
        fn url_has_llms(&self, hp: &str) -> Option<String> {
            self.llms
                .then(|| format!("{}/llms.txt", hp.trim_end_matches('/')))
        }
        fn repo_docs(&self, _o: &str, _r: &str) -> Option<String> {
            self.docs.then(|| "main".to_string())
        }
    }

    #[test]
    fn normalizes_github_urls() {
        assert_eq!(
            github_owner_repo("git+https://github.com/facebook/react.git"),
            Some(("facebook".into(), "react".into()))
        );
        assert_eq!(
            github_owner_repo("https://github.com/serde-rs/serde"),
            Some(("serde-rs".into(), "serde".into()))
        );
        assert_eq!(github_owner_repo("https://gitlab.com/x/y"), None);
        assert_eq!(
            github_owner_repo("github:babel/babel"),
            Some(("babel".into(), "babel".into()))
        );
    }

    #[test]
    fn kind_priority_llms_then_docs_then_pkg() {
        let r = select_recipe(
            &T {
                llms: true,
                docs: true,
            },
            "fastapi",
            "python",
            Some("https://github.com/fastapi/fastapi"),
            Some("https://fastapi.tiangolo.com/"),
            "fastapi.jsonl",
        );
        assert_eq!(r.kind, "url");
        assert!(r.location.ends_with("/llms.txt"));

        let r = select_recipe(
            &T {
                llms: false,
                docs: true,
            },
            "serde",
            "rust",
            Some("https://github.com/serde-rs/serde"),
            Some("https://serde.rs"),
            "serde.jsonl",
        );
        assert_eq!(r.kind, "git");
        assert_eq!(r.docs_path.as_deref(), Some("docs"));

        let r = select_recipe(
            &T {
                llms: false,
                docs: false,
            },
            "lonelypkg",
            "python",
            None,
            None,
            "lonelypkg.jsonl",
        );
        assert_eq!(r.kind, "pkg");
        assert_eq!(r.lang.as_deref(), Some("python"));
    }
}
