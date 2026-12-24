fn main() {
    if std::env::args_os().skip(1).eq(["--version"]) {
        println!("{} {}", env!("CARGO_BIN_NAME"), env!("CARGO_PKG_VERSION"));
        return;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut full = false;
    for a in &args {
        match a.as_str() {
            "refresh" => {}
            "--full" => full = true,
            "-h" | "--help" => {
                usage();
                return;
            }
            other => {
                eprintln!("dq-scan: unknown argument '{other}'");
                usage();
                std::process::exit(1);
            }
        }
    }
    if let Err(e) = dq_scan::sync::refresh(full) {
        eprintln!("dq-scan refresh failed: {e}");
        std::process::exit(1);
    }
}

fn usage() {
    eprintln!("dq-scan — sync the dq clone cache (~/.cache/dq/repos) from your GitHub repos");
    eprintln!();
    eprintln!("Usage:");
    eprintln!("  dq-scan [refresh] [--full]   Clone/pull changed repos; --full ignores state and re-pulls all");
    eprintln!();
    eprintln!("After a refresh, run `dq-sql index` to update ~/.local/share/dq/code.db.");
}
