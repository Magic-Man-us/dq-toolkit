//! Translate refresh scopes for an explicitly configured documentation worker.
fn worker_args(args: &[String], env_root: Option<String>) -> Result<Vec<String>, String> {
    let mut command = vec!["run".to_owned(), "--scheduled".to_owned()];
    let mut source = None;
    let mut root = None;
    let mut all = false;
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--all" => all = true,
            "--force" | "--print-changed" => command.push(flag.clone()),
            "--source" | "--docs-root" => {
                let value = args
                    .next()
                    .filter(|v| !v.is_empty() && !v.starts_with('-'))
                    .ok_or_else(|| format!("expected a value for {flag}"))?;
                let target = if flag == "--source" {
                    &mut source
                } else {
                    &mut root
                };
                if target.replace(value.clone()).is_some() {
                    return Err(format!("duplicate option {flag}"));
                }
            }
            _ => return Err(format!("unknown option {flag}")),
        }
    }
    if let Some(name) = source {
        if all {
            return Err("choose --source or --all".into());
        }
        command.extend(["--collection".into(), name]);
    }
    if let Some(path) = env_root.filter(|r| !r.is_empty()).or(root) {
        command.extend(["--docs-root".into(), path]);
    }
    Ok(command)
}

pub(crate) fn refresh(args: &[String]) -> Result<Option<i32>, String> {
    let Some(mut worker) = dq_engine::worker::command("dq_sync")? else {
        return Ok(None);
    };
    worker.args(worker_args(args, std::env::var("DQ_DOCS_ROOT").ok())?);
    if crate::common::is_quiet() {
        worker.arg("--quiet");
    }
    let status = worker
        .status()
        .map_err(|e| format!("cannot launch document worker: {e}"))?;
    Ok(Some(status.code().unwrap_or(1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(args: &[&str], root: Option<&str>) -> Result<Vec<String>, String> {
        worker_args(
            &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            root.map(str::to_owned),
        )
    }

    #[test]
    fn collection_and_output_options_reach_the_same_worker() {
        assert_eq!(options(&[], None).unwrap(), ["run", "--scheduled"]);
        assert_eq!(
            options(&["--all", "--docs-root", "/a b"], Some("")).unwrap(),
            ["run", "--scheduled", "--docs-root", "/a b"]
        );
        assert_eq!(
            options(
                &[
                    "--source",
                    "pydantic",
                    "--docs-root",
                    "/cli",
                    "--force",
                    "--print-changed"
                ],
                Some("/env")
            )
            .unwrap(),
            [
                "run",
                "--scheduled",
                "--force",
                "--print-changed",
                "--collection",
                "pydantic",
                "--docs-root",
                "/env"
            ]
        );
    }

    #[test]
    fn invalid_scopes_never_refresh_all_collections() {
        for args in [
            &["--source"][..],
            &["--soucre", "demo"],
            &["--source", "--all"],
            &["--all", "--source", "demo"],
            &["--source", "one", "--source", "two"],
            &["--docs-root", ""],
        ] {
            assert!(options(args, None).is_err(), "{args:?}");
        }
    }
}
