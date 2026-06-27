use super::Dep;

/// Strip version specifiers/extras/markers: "fastapi>=0.1", "fastapi[all]==1",
/// "fastapi ; python_version<'3'", "pkg@1" -> "fastapi"/"pkg". None for blank/comment lines.
fn norm_name(raw: &str) -> Option<String> {
    let n = raw.trim();
    if n.starts_with("http://") || n.starts_with("https://") {
        return None;
    }
    let n = n.split([';', '@']).next().unwrap_or(n);
    let cut = n
        .find(|c: char| "<>=!~ [(".contains(c))
        .map(|i| &n[..i])
        .unwrap_or(n);
    let n = cut.trim();
    (!n.is_empty() && !n.starts_with('#') && !n.starts_with('-')).then(|| n.to_string())
}

pub fn detect(root: &std::path::Path) -> Vec<Dep> {
    let mut deps: Vec<Dep> = Vec::new();
    detect_python(root, &mut deps);
    detect_rust(root, &mut deps);
    detect_node(root, &mut deps);
    deps.sort_by(|a, b| (&a.ecosystem, &a.name).cmp(&(&b.ecosystem, &b.name)));
    deps.dedup_by(|a, b| a.name == b.name && a.ecosystem == b.ecosystem);
    deps
}

fn detect_python(root: &std::path::Path, out: &mut Vec<Dep>) {
    if let Ok(txt) = std::fs::read_to_string(root.join("pyproject.toml")) {
        if let Ok(v) = toml::from_str::<toml::Value>(&txt) {
            if let Some(arr) = v
                .get("project")
                .and_then(|p| p.get("dependencies"))
                .and_then(|d| d.as_array())
            {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        if let Some(n) = norm_name(s) {
                            out.push(Dep {
                                name: n,
                                ecosystem: "python".into(),
                            });
                        }
                    }
                }
            }
            if let Some(tbl) = v
                .get("tool")
                .and_then(|t| t.get("poetry"))
                .and_then(|p| p.get("dependencies"))
                .and_then(|d| d.as_table())
            {
                for k in tbl.keys() {
                    if k != "python" {
                        if let Some(n) = norm_name(k) {
                            out.push(Dep {
                                name: n,
                                ecosystem: "python".into(),
                            });
                        }
                    }
                }
            }
        }
    }
    if let Ok(txt) = std::fs::read_to_string(root.join("requirements.txt")) {
        for line in txt.lines() {
            if let Some(n) = norm_name(line) {
                out.push(Dep {
                    name: n,
                    ecosystem: "python".into(),
                });
            }
        }
    }
}

fn detect_rust(root: &std::path::Path, out: &mut Vec<Dep>) {
    if let Ok(txt) = std::fs::read_to_string(root.join("Cargo.toml")) {
        if let Ok(v) = toml::from_str::<toml::Value>(&txt) {
            for section in ["dependencies", "dev-dependencies"] {
                if let Some(tbl) = v.get(section).and_then(|d| d.as_table()) {
                    for k in tbl.keys() {
                        out.push(Dep {
                            name: k.clone(),
                            ecosystem: "rust".into(),
                        });
                    }
                }
            }
        }
    }
}

fn detect_node(root: &std::path::Path, out: &mut Vec<Dep>) {
    if let Ok(txt) = std::fs::read_to_string(root.join("package.json")) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) {
            for section in ["dependencies", "devDependencies"] {
                if let Some(obj) = v.get(section).and_then(|d| d.as_object()) {
                    for k in obj.keys() {
                        out.push(Dep {
                            name: k.clone(),
                            ecosystem: "node".into(),
                        });
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_across_ecosystems_and_normalizes() {
        let d = std::env::temp_dir().join(format!("dqdet_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("pyproject.toml"),
            "[project]\ndependencies = [\"fastapi>=0.1\", \"pydantic[all]==2\"]\n",
        )
        .unwrap();
        std::fs::write(
            d.join("Cargo.toml"),
            "[dependencies]\nserde = \"1\"\n[dev-dependencies]\ntokio = \"1\"\n",
        )
        .unwrap();
        std::fs::write(
            d.join("package.json"),
            "{\"dependencies\":{\"react\":\"^18\"},\"devDependencies\":{\"vite\":\"^5\"}}",
        )
        .unwrap();
        let deps = detect(&d);
        let names: Vec<(&str, &str)> = deps
            .iter()
            .map(|x| (x.name.as_str(), x.ecosystem.as_str()))
            .collect();
        assert!(names.contains(&("fastapi", "python")) && names.contains(&("pydantic", "python")));
        assert!(names.contains(&("serde", "rust")) && names.contains(&("tokio", "rust")));
        assert!(names.contains(&("react", "node")) && names.contains(&("vite", "node")));
        let _ = std::fs::remove_dir_all(&d);
    }
}
