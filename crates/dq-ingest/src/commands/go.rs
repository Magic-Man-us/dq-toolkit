use dq_engine::DocRecord;
use serde::Deserialize;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

struct Workspace(PathBuf);

impl Workspace {
    fn new() -> Result<Self, String> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("dq-go-{}-{id}", std::process::id()));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&dir)
            .map_err(|e| format!("Go workspace: {e}"))?;
        let workspace = Self(dir);
        // Disable telemetry only inside the disposable HOME. Otherwise a Go
        // sidecar can recreate the cache after Drop on a fast failed download.
        let telemetry = workspace
            .go()
            .args(["telemetry", "off"])
            .output()
            .map_err(|e| format!("Cannot start Go: {e}"))?;
        if !telemetry.status.success() {
            return Err(format!(
                "Go 1.23+ required for isolated telemetry: {}",
                String::from_utf8_lossy(&telemetry.stderr)
            ));
        }
        Ok(workspace)
    }

    fn go(&self) -> Command {
        let binary = std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join(".local/share/dq-toolchains/go/bin/go"))
            .filter(|file| file.is_file())
            .unwrap_or_else(|| PathBuf::from("go"));
        let mut go = Command::new(binary);
        go.current_dir(&self.0)
            .env("HOME", &self.0)
            .env("XDG_CONFIG_HOME", self.0.join("config"))
            .env("GOPATH", self.0.join("gopath"))
            .env("GOMODCACHE", self.0.join("modules"))
            .env("GOCACHE", self.0.join("cache"))
            .env("GOTMPDIR", &self.0)
            .env("GOTOOLCHAIN", "local")
            .env("GOENV", "off")
            .env("GOWORK", "off")
            .env("GOFLAGS", "-modcacherw")
            .env("CGO_ENABLED", "0");
        go
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Download {
    path: String,
    version: Option<String>,
    dir: Option<PathBuf>,
    error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Entry {
    subdir: String,
    symbol: String,
    body: String,
}

pub(super) fn extract(package: &str, site: &str, base_url: &str) -> Result<Vec<DocRecord>, String> {
    let version = match std::env::var("DQ_GO_VERSION") {
        Ok(version) => version,
        Err(std::env::VarError::NotPresent) => "latest".into(),
        Err(e) => return Err(format!("Invalid DQ_GO_VERSION: {e}")),
    };
    extract_version(package, site, base_url, &version)
}

fn is_pin(version: &str) -> bool {
    static PIN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^v(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?(?:\+incompatible)?$")
            .expect("Go version syntax")
    });
    PIN.is_match(version)
}

fn extract_version(
    package: &str,
    site: &str,
    base_url: &str,
    version: &str,
) -> Result<Vec<DocRecord>, String> {
    if version != "latest" && !is_pin(version) {
        return Err(format!(
            "Expected latest or an exact Go module version, got {version:?}"
        ));
    }
    let workspace = Workspace::new()?;
    let output = workspace
        .go()
        .args(["mod", "download", "-json", &format!("{package}@{version}")])
        .output()
        .map_err(|e| format!("Cannot run go mod download: {e}"))?;
    let module: Download = serde_json::from_slice(&output.stdout).map_err(|e| {
        format!(
            "Invalid go mod download response: {e}: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    })?;
    if let Some(error) = module.error {
        return Err(error);
    }
    if !output.status.success() || module.path != package {
        return Err(format!(
            "Go download failed for {package}: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let resolved = module
        .version
        .ok_or("Go download returned no module version")?;
    if !is_pin(&resolved) || (version != "latest" && version != resolved) {
        return Err(format!(
            "Requested {package}@{version}, Go returned {resolved}"
        ));
    }
    let dir = module
        .dir
        .ok_or("Go download returned no source directory")?;
    if !dir.starts_with(workspace.0.join("modules")) {
        return Err("Unexpected module cache path".into());
    }
    parse_module(&workspace, &dir, package, &resolved, site, base_url)
}

fn parse_module(
    workspace: &Workspace,
    dir: &Path,
    package: &str,
    version: &str,
    site: &str,
    base_url: &str,
) -> Result<Vec<DocRecord>, String> {
    fs::write(workspace.0.join("go_api.go"), include_str!("go_api.go"))
        .map_err(|e| format!("Cannot write Go documentation helper: {e}"))?;
    // The only code compiled is our fixed helper and the local standard library.
    let output = workspace
        .go()
        .env("GOPROXY", "off")
        .args(["run", "go_api.go", "--"])
        .arg(dir)
        .arg(package)
        .output()
        .map_err(|e| format!("Cannot run Go documentation helper: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "Go documentation extraction failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let base = if base_url.is_empty() {
        format!("https://pkg.go.dev/{package}")
    } else {
        base_url.trim_end_matches('/').to_owned()
    };
    let mut seen = HashSet::new();
    let mut records = Vec::new();
    for entry in serde_json::Deserializer::from_slice(&output.stdout).into_iter::<Entry>() {
        let entry = entry.map_err(|e| format!("Invalid Go documentation record: {e}"))?;
        let page = format!("{package}{}", entry.subdir);
        let mut url = format!("{base}{}", entry.subdir);
        let anchor = (!entry.symbol.is_empty()).then_some(entry.symbol);
        let title = if let Some(symbol) = &anchor {
            url.push('#');
            url.push_str(symbol);
            format!("{page}.{symbol}")
        } else {
            format!("package {page}")
        };
        if !seen.insert(url.clone()) {
            return Err(format!("Duplicate Go documentation URL: {url}"));
        }
        records.push(DocRecord {
            title,
            heading_level: if anchor.is_some() { 2 } else { 1 },
            anchor,
            // Include the import context even for short declarations. Otherwise
            // normalization silently drops e.g. single constants and empty structs.
            md_text: format!(
                "Go module {package}@{version}\nImport path: {page}\n\n{}",
                entry.body.trim()
            ),
            url,
            page,
            source_site: site.to_owned(),
            category: None,
        });
    }
    if records.is_empty() {
        return Err(format!("No Go packages found in {package}"));
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_pins_and_pseudo_versions() {
        for pin in [
            "v1.0.0",
            "v1.0.0-beta.1",
            "v0.0.0-20240630121817-012345abcdef",
            "v2.3.4+incompatible",
        ] {
            assert!(is_pin(pin), "{pin}");
        }
        for pin in [
            "",
            "master",
            "v1",
            "v1.2",
            "v01.2.3",
            "v1.2.3+meta",
            "@latest",
            "v1.0.0\n",
        ] {
            assert!(
                extract_version("example.org/tea", "tea", "", pin).is_err(),
                "{pin}"
            );
        }
    }

    #[test]
    #[ignore = "requires a Go 1.23+ toolchain in PATH"]
    fn package_docs_and_public_api_survive_normalization_without_importing_code() {
        let workspace = Workspace::new().unwrap();
        let root = workspace.0.join("fixture");
        fs::create_dir_all(root.join("other")).unwrap();
        fs::write(
            root.join("tea.go"),
            r#"// Package tea makes drinks.
package tea
func init() { panic("must not run") }
type Color int
const (
    Red Color = iota
    // Blue is cold.
    Blue
)
var ErrBad error
type Green[T any] struct { Leaves T; private int }
type Black struct{}
func NewGreen[T any]() *Green[T] { panic("must not run") }
// Taste evaluates tea.
func (g *Green[T]) Taste() string { panic("must not run") }
func (b Black) Taste() string { panic("must not run") }
func hidden() {}
"#,
        )
        .unwrap();
        fs::write(root.join("tea_test.go"), "package tea\nfunc TestMe() {}").unwrap();
        fs::write(
            root.join("ignore.go"),
            "//go:build ignore\n\npackage tea\nfunc IgnoreMe() {}",
        )
        .unwrap();
        fs::write(root.join("other/tea.go"), "package other\nfunc Taste() {}").unwrap();
        let base = "https://example.org/tea/";
        let records =
            parse_module(&workspace, &root, "example.org/tea", "v1.0.0", "tea", base).unwrap();
        let normalized = crate::common::normalize_and_dedup(records);
        let expected = [
            "",
            "#Color",
            "#Red",
            "#Blue",
            "#ErrBad",
            "#Green",
            "#Black",
            "#NewGreen",
            "#Green.Taste",
            "#Black.Taste",
            "/other",
            "/other#Taste",
        ];
        assert_eq!(normalized.len(), expected.len());
        for suffix in expected {
            let url = format!("https://example.org/tea{suffix}");
            let record = normalized
                .iter()
                .find(|r| r.url == url)
                .unwrap_or_else(|| panic!("missing {url}"));
            assert_eq!(record.source_site, "tea");
            assert!(!record.md_text.contains("must not run"));
            assert!(!record.md_text.contains("private"));
            match suffix {
                "" => assert!(record.md_text.contains("Package tea makes drinks.")),
                "#Green.Taste" => assert!(record.md_text.contains("Taste evaluates tea.")),
                "#Blue" => assert!(record.md_text.contains("Blue is cold.")),
                _ => (),
            }
        }
    }
}
