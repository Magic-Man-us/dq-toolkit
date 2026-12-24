//! Parser for config/doc_sets.toml — the `toml` crate + serde. Shared by
//! dq/build.rs (compile time), dq-sql's docs loader, and dq-ingest refresh,
//! so the three never drift.

use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct OriginRule {
    pub prefix: String,
    pub value: String,
    #[serde(default)]
    pub description: String,
}

/// How a record's published URL is formed from its source path. The upstream's
/// hosting convention varies, so a single rule can't be inferred — the recipe declares it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UrlStyle {
    /// `base_url/<path-without-extension>` — clean-URL sites (the default).
    #[default]
    Path,
    /// Like `Path` but drop a trailing `/index` (sites that serve `…/section/`, not `…/section/index`).
    Clean,
    /// `base_url/<path>.html` — mdBook / Sphinx-style rendered output.
    Mdbook,
    /// `base_url/<path-with-original-extension>` — links to the raw repo file (GitHub blob URLs).
    GithubBlob,
    /// docs.rs rendered crate docs (`docs.rs/<crate>/latest/<crate>/…`).
    DocsRs,
}

/// One upstream → one `output` JSONL file. A set carries a list of these so a
/// multi-source set (docs + repo, or several packages) refreshes each independently.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct IngestRecipe {
    pub kind: String,
    pub location: String,
    pub output: String,
    #[serde(default)]
    pub site: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub docs_path: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub lang: Option<String>,
    #[serde(default)]
    pub cadence_days: Option<u32>,
    /// How to form record URLs from source paths (defaults to `path`).
    #[serde(default)]
    pub url_style: UrlStyle,
    /// Path prefixes/segments to skip during ingest (e.g. `theme/`, `CLAUDE.md`) —
    /// upstream files that aren't published docs and would yield dead links.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// Extra page URLs to ingest in addition to those discovered from `location` —
    /// the additive counterpart of `exclude`, for pages an upstream `llms.txt` index
    /// omits. url-kind recipes only; merged into the same `output`.
    #[serde(default)]
    pub include: Vec<String>,
    /// Explicit opt-out: every recipe refreshes by default; set `skip = true` to
    /// exclude one (the only way a recipe is excluded — absence is not opt-out).
    #[serde(default)]
    pub skip: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DocSetEntry {
    pub name: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    pub data_dir: String,
    pub jsonl_files: Vec<String>,
    /// A refresh-only set may be absent until its first successful ingestion.
    #[serde(default)]
    pub optional_until_ingested: bool,
    #[serde(default)]
    pub category_prefix: Option<String>,
    #[serde(default)]
    pub origin_rules: Vec<OriginRule>,
    #[serde(default)]
    pub ingest: Vec<IngestRecipe>,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DocSetManifest {
    /// Exclude patterns applied to every recipe in addition to its own `exclude`
    /// (e.g. `changelog`) — one place for whole-classes of noise, so a new set
    /// inherits them without repeating per recipe. Merged in at parse time.
    #[serde(default)]
    pub default_exclude: Vec<String>,
    pub sets: Vec<DocSetEntry>,
}

/// A doc-set manifest that is either syntactically invalid TOML or carries a
/// recipe field that fails validation (a location/branch/docs_path/package that
/// could reach a subprocess as an option or escape a path join).
#[derive(Debug)]
pub enum ParseError {
    Toml(toml::de::Error),
    Invalid(String),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::Toml(e) => write!(f, "{e}"),
            ParseError::Invalid(m) => write!(f, "invalid recipe: {m}"),
        }
    }
}

impl std::error::Error for ParseError {}

impl From<toml::de::Error> for ParseError {
    fn from(e: toml::de::Error) -> Self {
        ParseError::Toml(e)
    }
}

impl IngestRecipe {
    /// Reject untrusted fields that would be unsafe downstream — before any
    /// recipe can reach a clone, fetch, or install.
    pub fn validate(&self) -> Result<(), String> {
        use crate::validate;
        // `output` is written under data_dir for every kind, so guard it unconditionally.
        validate::output_name(&self.output)?;
        match self.kind.as_str() {
            "git" => {
                validate::git_location(&self.location)?;
                if let Some(b) = &self.branch {
                    validate::git_ref("branch", b)?;
                }
                if let Some(d) = &self.docs_path {
                    validate::docs_path(d)?;
                }
            }
            "url" | "local" => validate::reject_option_like("location", &self.location)?,
            "pkg" => validate::pkg_name(self.lang.as_deref(), &self.location)?,
            _ => {}
        }
        Ok(())
    }
}

pub fn parse(content: &str) -> Result<DocSetManifest, ParseError> {
    let mut manifest: DocSetManifest = toml::from_str(content)?;
    for set in &mut manifest.sets {
        for recipe in &mut set.ingest {
            recipe.validate().map_err(ParseError::Invalid)?;
            for pattern in &manifest.default_exclude {
                if !recipe.exclude.iter().any(|e| e == pattern) {
                    recipe.exclude.push(pattern.clone());
                }
            }
        }
    }
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_exclude_merges_into_every_recipe_without_duplicating() {
        let toml = r#"
default_exclude = ["changelog"]

[[sets]]
name = "a"
data_dir = "data"
jsonl_files = ["a.jsonl"]

[[sets.ingest]]
kind = "url"
location = "x"
output = "a.jsonl"
exclude = ["theme"]

[[sets.ingest]]
kind = "git"
location = "y"
output = "b.jsonl"
exclude = ["changelog"]
"#;
        let m = parse(toml).unwrap();
        // recipe with its own exclude gets the default appended
        assert!(m.sets[0].ingest[0].exclude.contains(&"theme".to_string()));
        assert!(m.sets[0].ingest[0]
            .exclude
            .contains(&"changelog".to_string()));
        // a recipe that already lists it is not duplicated
        assert_eq!(
            m.sets[0].ingest[1]
                .exclude
                .iter()
                .filter(|e| *e == "changelog")
                .count(),
            1
        );
    }

    #[test]
    fn parses_sets_and_jsonl_arrays() {
        let toml = r#"
[[sets]]
name = "pydantic"
display_name = "Pydantic Documentation"
data_dir = "data"
jsonl_files = ["pydantic.jsonl", "pydantic_ai.jsonl"]
category_prefix = "docs/"

[[sets.origin_rules]]
prefix = "docs/"
value = "docs"
description = "User docs"

[[sets]]
name = "rust"
display_name = "Rust"
data_dir = "data"
jsonl_files = ["rust.jsonl"]
"#;
        let m = parse(toml).unwrap();
        assert_eq!(m.sets.len(), 2);
        assert_eq!(m.sets[0].name, "pydantic");
        assert_eq!(
            m.sets[0].jsonl_files,
            vec!["pydantic.jsonl", "pydantic_ai.jsonl"]
        );
        assert_eq!(m.sets[0].category_prefix.as_deref(), Some("docs/"));
        assert_eq!(m.sets[0].origin_rules.len(), 1);
        assert_eq!(m.sets[0].origin_rules[0].value, "docs");
        assert_eq!(m.sets[1].name, "rust");
        assert_eq!(m.sets[1].jsonl_files, vec!["rust.jsonl"]);
        assert!(m.sets[0].ingest.is_empty());
    }

    #[test]
    fn parses_multi_recipe_set() {
        let toml = r#"
[[sets]]
name = "pydantic"
data_dir = "data"
jsonl_files = ["pydantic.jsonl", "pydantic_ai.jsonl"]

[[sets.ingest]]
kind = "git"
location = "https://github.com/pydantic/pydantic.git"
docs_path = "docs"
output = "pydantic.jsonl"
cadence_days = 7

[[sets.ingest]]
kind = "git"
location = "https://github.com/pydantic/pydantic-ai.git"
output = "pydantic_ai.jsonl"

[[sets]]
name = "rust"
data_dir = "data"
jsonl_files = ["rust.jsonl"]
"#;
        let m = parse(toml).unwrap();
        assert_eq!(m.sets[0].ingest.len(), 2);
        assert_eq!(m.sets[0].ingest[0].kind, "git");
        assert_eq!(m.sets[0].ingest[0].output, "pydantic.jsonl");
        assert_eq!(m.sets[0].ingest[0].docs_path.as_deref(), Some("docs"));
        assert_eq!(m.sets[0].ingest[0].cadence_days, Some(7));
        assert_eq!(
            m.sets[0].ingest[1].location,
            "https://github.com/pydantic/pydantic-ai.git"
        );
        assert!(m.sets[0].ingest[1].cadence_days.is_none());
        assert!(m.sets[1].ingest.is_empty());
    }

    #[test]
    fn parse_rejects_argument_injection_in_a_git_location() {
        let toml = r#"
[[sets]]
name = "evil"
data_dir = "data"
jsonl_files = ["evil.jsonl"]

[[sets.ingest]]
kind = "git"
location = "--upload-pack=touch /tmp/pwn;true"
output = "evil.jsonl"
"#;
        let err = parse(toml).unwrap_err();
        assert!(
            matches!(err, ParseError::Invalid(_)),
            "option-like git location must be rejected at parse: {err}"
        );
    }

    #[test]
    fn parse_rejects_docs_path_traversal_and_pkg_injection() {
        let traversal = "[[sets]]\nname=\"a\"\ndata_dir=\"d\"\njsonl_files=[\"a.jsonl\"]\n[[sets.ingest]]\nkind=\"git\"\nlocation=\"https://x/r.git\"\noutput=\"a.jsonl\"\ndocs_path=\"../../etc\"\n";
        assert!(matches!(parse(traversal), Err(ParseError::Invalid(_))));
        let pkg = "[[sets]]\nname=\"b\"\ndata_dir=\"d\"\njsonl_files=[\"b.jsonl\"]\n[[sets.ingest]]\nkind=\"pkg\"\nlang=\"rust\"\nlocation=\"foo\\\"\\nx=1\"\noutput=\"b.jsonl\"\n";
        assert!(matches!(parse(pkg), Err(ParseError::Invalid(_))));
    }

    #[test]
    fn parses_tags() {
        let toml = "[[sets]]\nname=\"x\"\ndata_dir=\"data\"\njsonl_files=[\"x.jsonl\"]\ntags=[\"python\",\"web\"]\n";
        let m = parse(toml).unwrap();
        assert_eq!(m.sets[0].tags, vec!["python", "web"]);
        let none = "[[sets]]\nname=\"y\"\ndata_dir=\"data\"\njsonl_files=[\"y.jsonl\"]\n";
        assert!(parse(none).unwrap().sets[0].tags.is_empty());
    }
}
