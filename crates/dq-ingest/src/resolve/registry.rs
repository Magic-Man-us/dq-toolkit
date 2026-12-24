/// (repo_url, doc_homepage) from a registry JSON body, per ecosystem. Either may be None.
/// Verified field paths (2026-05-24): PyPI info.project_urls.{Repository|Source} + .{Documentation|Homepage}/home_page;
/// npm repository.url + homepage; crates.io crate.repository + crate.homepage.
pub fn from_registry_json(ecosystem: &str, body: &str) -> (Option<String>, Option<String>) {
    let v: serde_json::Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(_) => return (None, None),
    };
    match ecosystem {
        "python" => {
            let info = &v["info"];
            let urls = &info["project_urls"];
            let repo = ["Repository", "Source", "Source Code"]
                .iter()
                .find_map(|k| urls.get(*k).and_then(|x| x.as_str()))
                .map(str::to_string);
            let home = ["Documentation", "Docs", "Homepage"]
                .iter()
                .find_map(|k| urls.get(*k).and_then(|x| x.as_str()))
                .or_else(|| info["home_page"].as_str())
                .map(str::to_string);
            (repo, home)
        }
        "node" => {
            let repo = v["repository"]
                .as_str()
                .map(str::to_string)
                .or_else(|| v["repository"]["url"].as_str().map(str::to_string));
            (repo, v["homepage"].as_str().map(str::to_string))
        }
        "rust" => {
            let c = &v["crate"];
            (
                c["repository"].as_str().map(str::to_string),
                c["homepage"].as_str().map(str::to_string),
            )
        }
        _ => (None, None),
    }
}

pub fn registry_url(ecosystem: &str, name: &str) -> Option<String> {
    match ecosystem {
        "python" => Some(format!("https://pypi.org/pypi/{name}/json")),
        "node" => Some(format!("https://registry.npmjs.org/{name}")),
        "rust" => Some(format!("https://crates.io/api/v1/crates/{name}")),
        _ => None,
    }
}

/// Fetch the registry JSON (network). Used by the orchestrator; not unit-tested.
pub fn fetch(ecosystem: &str, name: &str) -> Option<String> {
    let url = registry_url(ecosystem, name)?;
    let resp = dq_engine::fetch::http_client()
        .get(&url)
        .header("User-Agent", "dq-toolkit-resolve")
        .send()
        .ok()?;
    resp.status()
        .is_success()
        .then(|| resp.text().ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extracts_repo_and_home_per_ecosystem() {
        let py = r#"{"info":{"home_page":null,"project_urls":{"Repository":"https://github.com/fastapi/fastapi","Documentation":"https://fastapi.tiangolo.com/"}}}"#;
        assert_eq!(
            from_registry_json("python", py),
            (
                Some("https://github.com/fastapi/fastapi".into()),
                Some("https://fastapi.tiangolo.com/".into())
            )
        );
        let node = r#"{"repository":{"url":"git+https://github.com/facebook/react.git"},"homepage":"https://react.dev/"}"#;
        assert_eq!(
            from_registry_json("node", node),
            (
                Some("git+https://github.com/facebook/react.git".into()),
                Some("https://react.dev/".into())
            )
        );
        let rust = r#"{"crate":{"repository":"https://github.com/serde-rs/serde","homepage":"https://serde.rs"}}"#;
        assert_eq!(
            from_registry_json("rust", rust),
            (
                Some("https://github.com/serde-rs/serde".into()),
                Some("https://serde.rs".into())
            )
        );
    }
}
