//! Validation for untrusted recipe fields that flow into subprocess argv, path
//! joins, or network requests. The parse boundary and every command site call
//! these, so the same rules hold in depth even on inputs that skip parsing (CLI).

/// A leading `-` lets git/pip/npm/cargo read the value as an option (e.g.
/// `--upload-pack=…` → arbitrary command); refuse it wherever a recipe value
/// becomes a subprocess positional argument.
pub(crate) fn reject_option_like(field: &str, value: &str) -> Result<(), String> {
    if value.is_empty() {
        Err(format!("{field} must not be empty"))
    } else if value.starts_with('-') {
        Err(format!("{field} must not start with '-': {value:?}"))
    } else {
        Ok(())
    }
}

const GIT_SCHEMES: &[&str] = &["https://", "http://", "ssh://", "git://", "file://"];

/// A git clone/ls-remote target: an allowlisted URL scheme, scp-style
/// `user@host:path`, or a bare local path — never an option (`-…`) nor a git
/// remote-helper transport (`ext::`, `fd::`, …) that resolves to a command.
pub fn git_location(loc: &str) -> Result<(), String> {
    reject_option_like("location", loc)?;
    if loc.contains("://") {
        if GIT_SCHEMES.iter().any(|s| loc.starts_with(s)) {
            Ok(())
        } else {
            Err(format!("location uses a disallowed URL scheme: {loc:?}"))
        }
    } else if has_remote_helper_prefix(loc) {
        Err(format!(
            "location uses a git remote-helper transport: {loc:?}"
        ))
    } else {
        Ok(()) // scp-like `git@host:path` or a bare local path
    }
}

/// `transport::address` — git resolves the `transport` part to `git-remote-<transport>`,
/// so `ext::sh -c …` runs a command. A scp target (`git@host:path`) has a single `:`.
fn has_remote_helper_prefix(loc: &str) -> bool {
    match loc.find("::") {
        Some(i) if i > 0 => loc[..i]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')),
        _ => false,
    }
}

/// A git ref (branch/tag) that becomes a subprocess argument — only the
/// option-injection guard applies.
pub fn git_ref(field: &str, name: &str) -> Result<(), String> {
    reject_option_like(field, name)
}

/// A repo-relative subdirectory: no option prefix, no absolute root, no `..`
/// escape — so `clone_root.join(docs_path)` can never leave the checkout.
pub fn docs_path(path: &str) -> Result<(), String> {
    reject_option_like("docs_path", path)?;
    if path.starts_with('/') || path.starts_with('\\') {
        return Err(format!("docs_path must be relative: {path:?}"));
    }
    if path.split(['/', '\\']).any(|seg| seg == "..") {
        return Err(format!("docs_path must not contain '..': {path:?}"));
    }
    Ok(())
}

/// A recipe's `output` JSONL name: a bare filename written under `data_dir`. Reject
/// any path separator, `.`/`..`, or option prefix so `data_dir.join(output)` (and its
/// `.{output}.tmp` sibling) can never escape the data dir or overwrite an arbitrary file.
pub(crate) fn output_name(name: &str) -> Result<(), String> {
    reject_option_like("output", name)?;
    if name.contains('/') || name.contains('\\') || name == "." || name == ".." {
        return Err(format!("output must be a bare filename: {name:?}"));
    }
    Ok(())
}

/// The installer and registry lookup must resolve the same ecosystem.
pub fn package_language(lang: Option<&str>, name: &str) -> Result<&'static str, String> {
    match lang {
        Some("python" | "py") => Ok("python"),
        Some("rust" | "rs") => Ok("rust"),
        Some("node" | "js" | "ts" | "typescript" | "javascript") => Ok("node"),
        Some("go") => Ok("go"),
        Some(other) => Err(format!("Unsupported package language: {other}")),
        None if name.starts_with('@') => Ok("node"),
        None if name.contains('/') => Ok("go"),
        None => Ok("python"),
    }
}

/// A package name for pip, npm, Cargo or Go: rejects option-like names and
/// any character outside the ecosystem's legal set, so a name can neither become a
/// flag nor break out of the generated `Cargo.toml`/argv.
pub fn pkg_name(lang: Option<&str>, name: &str) -> Result<(), String> {
    reject_option_like("package", name)?;
    let extra = match package_language(lang, name)? {
        "python" => "._-[],",
        "rust" => "_-",
        "node" => {
            let valid = |part: &str| {
                !part.is_empty()
                    && !part.starts_with(['.', '-', '_'])
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            };
            let ok = match name.strip_prefix('@') {
                Some(scoped) => scoped
                    .split_once('/')
                    .is_some_and(|(scope, pkg)| valid(scope) && valid(pkg)),
                None => valid(name),
            };
            return ok
                .then_some(())
                .ok_or_else(|| "Expected a package or @scope/package".to_string());
        }
        "go" => {
            let host = name.split('/').next().unwrap_or_default();
            if !host.contains('.')
                || !host
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-".contains(&b))
                || name
                    .split('/')
                    .any(|p| p.is_empty() || p.starts_with('.') || p.ends_with('.'))
            {
                return Err("Expected a Go module path".to_string());
            }
            "._-/~"
        }
        _ => unreachable!(),
    };
    if name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
    {
        Ok(())
    } else {
        Err(format!(
            "package name has characters illegal for lang {lang:?}: {name:?}"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_name_rejects_traversal_and_separators_keeps_bare_names() {
        assert!(output_name("pydantic.jsonl").is_ok());
        assert!(output_name("a_b-1.jsonl").is_ok());
        for bad in [
            "",
            "..",
            ".",
            "../x.jsonl",
            "../../home/u/.bashrc",
            "/etc/passwd",
            "sub/dir.jsonl",
            "a\\b.jsonl",
            "-rf.jsonl",
        ] {
            assert!(output_name(bad).is_err(), "must reject output {bad:?}");
        }
    }

    #[test]
    fn git_location_blocks_option_and_remote_helper_keeps_real_targets() {
        assert!(git_location("--upload-pack=touch x").is_err());
        assert!(git_location("ext::sh -c 'id'").is_err());
        assert!(git_location("fd::17/3").is_err());
        assert!(git_location("ftp://evil/x").is_err());
        // legitimate targets
        assert!(git_location("https://github.com/pydantic/pydantic.git").is_ok());
        assert!(git_location("git@github.com:o/r.git").is_ok());
        assert!(git_location("/tmp/local/checkout").is_ok());
        assert!(git_location("file:///tmp/local").is_ok());
    }

    #[test]
    fn docs_path_blocks_traversal_and_absolute() {
        assert!(docs_path("../../etc").is_err());
        assert!(docs_path("docs/../../secret").is_err());
        assert!(docs_path("/etc/passwd").is_err());
        assert!(docs_path("-rf").is_err());
        // legitimate
        assert!(docs_path("docs").is_ok());
        assert!(docs_path(".").is_ok());
        assert!(docs_path("doc/build").is_ok());
    }

    #[test]
    fn pkg_name_rejects_injection_keeps_real_names() {
        // cargo-toml / python -c injection payloads
        assert!(pkg_name(Some("rust"), "foo\"\n[build-dependencies]\nx = \"1").is_err());
        assert!(pkg_name(Some("python"), "'+str(__import__(\"os\"))+'").is_err());
        assert!(pkg_name(Some("python"), "--index-url=http://evil").is_err());
        assert!(pkg_name(Some("rust"), "foo::bar").is_err());
        // legitimate names
        assert!(pkg_name(Some("python"), "fastapi").is_ok());
        assert!(pkg_name(Some("python"), "uvicorn[standard]").is_ok());
        assert!(pkg_name(Some("rust"), "rusqlite").is_ok());
        assert!(pkg_name(Some("node"), "@scope/pkg").is_ok());
        assert_eq!(package_language(None, "example.org/tea").unwrap(), "go");
        assert_eq!(package_language(None, "@scope/gui").unwrap(), "node");
        assert!(pkg_name(Some("go"), "example.org/tea/v2").is_ok());
        assert!(pkg_name(Some("go"), "example.org/../tea").is_err());
    }
}
