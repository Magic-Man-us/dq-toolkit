use crate::status;
use dq_engine::doc_sets::UrlStyle;
use dq_engine::DocRecord;
use std::path::PathBuf;

static PKG_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A per-call temp dir (pid + atomic counter), so two concurrent `pkg` ingests
/// — e.g. a multi-recipe refresh — never share and `remove_dir_all` each other's
/// working directory. Mirrors `source::clone_repo`'s uniqueness scheme.
fn pkg_tmp(prefix: &str) -> PathBuf {
    let seq = PKG_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!("{prefix}-{}-{}", std::process::id(), seq))
}

/// Install a package in a temp env and extract its docstrings/API docs. `lang`
/// is auto-detected from `package` when `None`. Errs if nothing was extracted.
pub(crate) fn run_pkg(
    package: &str,
    lang: Option<&str>,
    name: &str,
    site: &str,
    base_url: &str,
) -> Result<super::ingest::Ingested, String> {
    let lang = lang.unwrap_or_else(|| {
        if package.contains("::") || package.starts_with("https://crates.io") {
            "rust"
        } else if package.starts_with('@') || package.contains('/') && !package.contains("://") {
            "node"
        } else {
            "python"
        }
    });

    // The package name reaches pip/npm/cargo argv and a generated Cargo.toml; reject
    // anything that isn't a legal name for the resolved ecosystem before installing.
    dq_engine::validate::pkg_name(Some(lang), package)?;

    status!("Extracting docs for '{package}' (lang={lang})...");

    let records = match lang {
        "python" | "py" => pkg_python(package, name, site, base_url),
        "rust" | "rs" => pkg_rust(package, name, site, base_url),
        "node" | "js" | "ts" => pkg_node(package, name, site, base_url),
        other => {
            return Err(format!(
                "Unsupported language: {other}. Use python, rust, or node."
            ))
        }
    };

    if records.is_empty() {
        return Err(format!("No records extracted for '{package}'"));
    }
    // pkg sources (generated HTML / docstrings) have no clean per-page source to
    // diff for coverage; the corpus spot-checks (bodies, urls, collisions) still apply.
    Ok(super::ingest::Ingested {
        records,
        pages: vec![],
        ..Default::default()
    })
}

pub(crate) fn cmd_pkg(args: &[String]) {
    let mut package: Option<&str> = None;
    let mut lang: Option<&str> = None;
    let mut name: Option<&str> = None;
    let mut site: Option<&str> = None;
    let mut base_url: Option<&str> = None;
    let mut output: Option<&str> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--lang" => {
                i += 1;
                lang = args.get(i).map(|s| s.as_str());
            }
            "--name" => {
                i += 1;
                name = args.get(i).map(|s| s.as_str());
            }
            "--site" => {
                i += 1;
                site = args.get(i).map(|s| s.as_str());
            }
            "--base-url" => {
                i += 1;
                base_url = args.get(i).map(|s| s.as_str());
            }
            "-o" | "--output" => {
                i += 1;
                output = args.get(i).map(|s| s.as_str());
            }
            other => {
                package = Some(other);
            }
        }
        i += 1;
    }

    let package = match package {
        Some(p) => p,
        None => {
            eprintln!("Usage: dq-ingest pkg <package> [--lang python|rust|node] [--name <name>] [--site <site>]");
            eprintln!();
            eprintln!(
                "Installs a package in a temp environment, extracts all docstrings/API docs,"
            );
            eprintln!("and produces JSONL records.");
            eprintln!();
            eprintln!("  --lang <lang>   Force language (auto-detected if omitted)");
            eprintln!("  --name <name>   Doc set name (default: package name)");
            eprintln!("  --site <site>   source_site identifier");
            eprintln!("  --base-url <u>  Base URL for doc links");
            eprintln!("  -o <path>       Output JSONL path");
            std::process::exit(1);
        }
    };

    let pkg_name = name.unwrap_or(
        package
            .split(&['/', '@', '['][..])
            .next()
            .unwrap_or(package),
    );
    let site = site.unwrap_or(pkg_name);
    let base_url = base_url.unwrap_or("");

    match run_pkg(package, lang, pkg_name, site, base_url) {
        Ok(ing) => super::ingest::finish_ingest(ing, output, pkg_name),
        Err(e) => {
            eprintln!("ERROR: {e}");
            std::process::exit(1);
        }
    }
}

fn pkg_python(package: &str, _name: &str, site: &str, base_url: &str) -> Vec<DocRecord> {
    let tmp = pkg_tmp("dq-pkg-py");
    let _ = std::fs::remove_dir_all(&tmp);

    // Create venv and install package
    status!("  Creating venv...");
    let venv_ok = std::process::Command::new("python3")
        .args(["-m", "venv", &tmp.to_string_lossy()])
        .output();

    if venv_ok.is_err() || !venv_ok.unwrap().status.success() {
        eprintln!("ERROR: Failed to create Python venv. Is python3 installed?");
        return Vec::new();
    }

    // Check if it's a stdlib module using sys.stdlib_module_names (Python 3.10+)
    // Check both the package name and the import name
    let mod_name = package.replace('-', "_");
    // Pass the module name as argv (sys.argv[1]) rather than format!-ing it into the
    // -c source — a name containing a quote would otherwise break out of the string
    // literal and run arbitrary Python.
    let check_script =
        "import sys; sys.exit(0 if sys.argv[1] in sys.stdlib_module_names else 1)";
    let is_stdlib = std::process::Command::new("python3")
        .args(["-c", check_script, &mod_name])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    let python = if is_stdlib {
        status!("  Stdlib module detected, skipping install");
        PathBuf::from("python3")
    } else {
        let pip = tmp.join("bin/pip");
        status!("  Installing {package}...");
        let install = std::process::Command::new(&pip)
            .args(["install", "--quiet", package])
            .output();

        if install.is_err() || !install.as_ref().unwrap().status.success() {
            let stderr = install
                .map(|o| String::from_utf8_lossy(&o.stderr).to_string())
                .unwrap_or_default();
            eprintln!("ERROR: pip install failed: {stderr}");
            let _ = std::fs::remove_dir_all(&tmp);
            return Vec::new();
        }
        tmp.join("bin/python3")
    };

    let extract_script = include_str!("../../scripts/extract_docstrings.py");

    status!("  Extracting docstrings...");
    let output = std::process::Command::new(&python)
        .args(["-c", extract_script, &mod_name, site, base_url])
        .output();

    let _ = std::fs::remove_dir_all(&tmp);

    match output {
        Ok(out) if out.status.success() => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            match serde_json::from_str::<Vec<DocRecord>>(&stdout) {
                Ok(records) => {
                    status!("  Extracted {} records", records.len());
                    records
                }
                Err(e) => {
                    eprintln!("ERROR: Failed to parse extraction output: {e}");
                    Vec::new()
                }
            }
        }
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            eprintln!("ERROR: Extraction script failed: {stderr}");
            Vec::new()
        }
        Err(e) => {
            eprintln!("ERROR: Failed to run python: {e}");
            Vec::new()
        }
    }
}

fn pkg_rust(package: &str, _name: &str, site: &str, base_url: &str) -> Vec<DocRecord> {
    let tmp = pkg_tmp("dq-pkg-rs");
    let _ = std::fs::remove_dir_all(&tmp);
    let _ = std::fs::create_dir_all(&tmp);

    // Create a temporary Cargo project that depends on the crate
    // For crates that need bundled C deps, detect common cases
    let dep_spec = if package == "rusqlite" {
        format!("{package} = {{ version = \"*\", features = [\"bundled\"] }}")
    } else {
        format!("{package} = \"*\"")
    };

    let cargo_toml = format!(
        r#"[package]
name = "dq-doc-extract"
version = "0.1.0"
edition = "2021"

[dependencies]
{dep_spec}
"#
    );
    let _ = std::fs::create_dir_all(tmp.join("src"));
    let _ = std::fs::write(tmp.join("Cargo.toml"), &cargo_toml);
    let _ = std::fs::write(tmp.join("src/lib.rs"), "");

    status!("  Running cargo doc for {package}...");
    let output = std::process::Command::new("cargo")
        .arg("doc")
        .current_dir(&tmp)
        .output();

    match output {
        Ok(out) if out.status.success() => {
            let doc_base = tmp.join("target/doc");
            let crate_name = package.replace('-', "_");
            let doc_dir = doc_base.join(&crate_name);
            if !doc_dir.exists() {
                // Try to find it by listing directories
                if let Ok(entries) = std::fs::read_dir(&doc_base) {
                    let dirs: Vec<String> = entries
                        .flatten()
                        .filter(|e| e.path().is_dir())
                        .filter_map(|e| e.file_name().into_string().ok())
                        .filter(|n| !["src", "static.files"].contains(&n.as_str()))
                        .collect();
                    eprintln!("  Available doc dirs: {}", dirs.join(", "));
                }
                eprintln!("  Doc dir not found at {}", doc_dir.display());
                let _ = std::fs::remove_dir_all(&tmp);
                return Vec::new();
            }

            let files = crate::source::find_local_files(&doc_dir, "**/*.html", &[]);
            status!("  Found {} HTML doc pages", files.len());

            // cargo doc → rustdoc HTML, served at docs.rs/<crate>/latest/<crate>/<path>.html;
            // DocsRs appends the .html the rendered pages actually have.
            let records =
                super::ingest::ingest_files(&files, &doc_dir, site, base_url, UrlStyle::DocsRs)
                    .records;
            status!("  Extracted {} records", records.len());
            let _ = std::fs::remove_dir_all(&tmp);
            records
        }
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            eprintln!(
                "ERROR: cargo doc failed: {}",
                stderr.lines().last().unwrap_or("")
            );
            let _ = std::fs::remove_dir_all(&tmp);
            Vec::new()
        }
        Err(e) => {
            eprintln!("ERROR: Failed to run cargo: {e}");
            let _ = std::fs::remove_dir_all(&tmp);
            Vec::new()
        }
    }
}

fn pkg_node(package: &str, name: &str, site: &str, base_url: &str) -> Vec<DocRecord> {
    let tmp = pkg_tmp("dq-pkg-node");
    let _ = std::fs::remove_dir_all(&tmp);
    let _ = std::fs::create_dir_all(&tmp);

    // Init and install
    status!("  Installing {package}...");
    let _ = std::process::Command::new("npm")
        .args(["init", "-y"])
        .current_dir(&tmp)
        .output();

    // `--ignore-scripts` disables the installed package's pre/post-install lifecycle
    // hooks — arbitrary code an untrusted recipe must never get to run.
    let install = std::process::Command::new("npm")
        .args(["install", "--save", "--ignore-scripts", package])
        .current_dir(&tmp)
        .output();

    if install.is_err() || !install.as_ref().unwrap().status.success() {
        let stderr = install
            .map(|o| String::from_utf8_lossy(&o.stderr).to_string())
            .unwrap_or_default();
        eprintln!("ERROR: npm install failed: {stderr}");
        let _ = std::fs::remove_dir_all(&tmp);
        return Vec::new();
    }

    // Find all .md, .ts, .js files in the installed package for doc extraction
    let pkg_dir = tmp.join("node_modules").join(name);
    if !pkg_dir.exists() {
        eprintln!("  Package dir not found at {}", pkg_dir.display());
        let _ = std::fs::remove_dir_all(&tmp);
        return Vec::new();
    }

    // First check for markdown docs in the package
    let md_files =
        crate::source::find_local_files(&pkg_dir, "**/*.md", &["node_modules".to_string()]);
    status!("  Found {} markdown files in package", md_files.len());

    let mut records =
        super::ingest::ingest_files(&md_files, &pkg_dir, site, base_url, UrlStyle::Path).records;

    // Also extract JSDoc from .d.ts files if available
    let dts_files =
        crate::source::find_local_files(&pkg_dir, "**/*.d.ts", &["node_modules".to_string()]);
    if !dts_files.is_empty() {
        status!("  Found {} .d.ts type definition files", dts_files.len());
        for file in &dts_files {
            if let Ok(content) = std::fs::read_to_string(file) {
                let rel = file.strip_prefix(&pkg_dir).unwrap_or(file);
                let page_name = rel
                    .to_string_lossy()
                    .replace(".d.ts", "")
                    .replace('\\', "/");
                let jsdoc_records = extract_jsdoc(&content, &page_name, site, base_url);
                records.extend(jsdoc_records);
            }
        }
    }

    status!("  Extracted {} total records", records.len());
    let _ = std::fs::remove_dir_all(&tmp);
    records
}

fn extract_jsdoc(content: &str, page_name: &str, site: &str, base_url: &str) -> Vec<DocRecord> {
    use regex::Regex;
    use std::sync::LazyLock;

    static JSDOC_BLOCK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s)/\*\*\s*(.*?)\*/\s*(?:export\s+)?(?:declare\s+)?(?:(?:function|class|interface|type|const|let|var|enum)\s+(\w+))")
            .expect("JSDOC_BLOCK regex")
    });

    let mut records = Vec::new();

    for caps in JSDOC_BLOCK.captures_iter(content) {
        let doc = caps[1]
            .lines()
            .map(|l| l.trim().trim_start_matches('*').trim())
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string();

        let name_match = &caps[2];

        if doc.len() > 20 {
            records.push(DocRecord {
                title: name_match.to_string(),
                anchor: Some(name_match.to_lowercase()),
                heading_level: 2,
                md_text: doc,
                url: if base_url.is_empty() {
                    format!("{page_name}#{}", name_match.to_lowercase())
                } else {
                    format!(
                        "{}/{page_name}#{}",
                        base_url.trim_end_matches('/'),
                        name_match.to_lowercase()
                    )
                },
                page: format!("docs/{page_name}"),
                source_site: site.to_string(),
                category: None,
            });
        }
    }

    records
}
