//! Explicit opt-in for deployments that supply a journal worker.
use std::path::PathBuf;
use std::process::Command;

/// Resolve the worker only when configured. An invalid installation is fatal.
pub fn command(module: &str) -> Result<Option<Command>, String> {
    let Some(root) = std::env::var_os("DQ_SYNC_ROOT") else {
        return Ok(None);
    };
    let sync = PathBuf::from(root).join("sync");
    let python = sync.join(".venv/bin/python");
    if !sync.is_absolute() || !python.is_file() || !sync.join("dq_sync/__main__.py").is_file() {
        return Err(
            "DQ_SYNC_ROOT must point to an absolute directory with an installed sync worker"
                .to_owned(),
        );
    }
    let mut cmd = Command::new(python);
    cmd.env("PYTHONPATH", sync)
        .env("PYTHONSAFEPATH", "1")
        .env("PYTHONNOUSERSITE", "1")
        .args(["-m", module]);
    Ok(Some(cmd))
}
