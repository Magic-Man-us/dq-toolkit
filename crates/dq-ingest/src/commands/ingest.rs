use crate::audit::{audit_page, PageCoverage};
use crate::{status, status_inline};
use dq_engine::doc_sets::UrlStyle;
use dq_engine::DocRecord;
use std::path::{Path, PathBuf};

/// Ingest output plus per-page coverage for the quality audit.
#[derive(Default)]
pub(crate) struct Ingested {
    pub records: Vec<DocRecord>,
    pub pages: Vec<PageCoverage>,
    /// Count of URLs that failed to fetch (url-ingest only); fed into the coverage floor.
    pub fetch_failures: usize,
}

/// Page name for a fetched doc URL: its path relative to `base_url`, preserving
/// subdirectories so same-named files in different directories (e.g. `overview.md`
/// and `agent-sdk/overview.md`) get distinct names — otherwise their records share
/// a `url#anchor` key and dedup drops one page's content. Falls back to the bare
/// filename when the URL isn't under `base_url`.
fn page_name_from_url(url: &str, base_url: &str) -> String {
    if !base_url.is_empty() {
        if let Some(rel) = url.strip_prefix(base_url) {
            let rel = rel.trim_start_matches('/');
            if !rel.is_empty() {
                return crate::common::strip_extension(rel);
            }
        }
    }
    crate::common::strip_extension(url.rsplit('/').next().unwrap_or(""))
}

/// The reconciled URL list plus the counts the operator needs for diagnostics.
struct MergedUrls {
    urls: Vec<String>,
    excluded: usize,
    added: usize,
}

/// Reconcile the index-discovered URLs with the recipe's `excludes` and `includes`:
/// drop any URL containing an exclude pattern, then append each include URL that
/// isn't already present (so an index that omits a page can have it added inline,
/// the additive counterpart of `exclude`). Order: discovered-kept, then includes.
/// A URL matched by both an exclude pattern and an include is kept (include wins —
/// it's an explicit, fine-grained override of a broad exclude).
fn merge_doc_urls(discovered: Vec<String>, excludes: &[String], includes: &[String]) -> MergedUrls {
    let before = discovered.len();
    let mut urls: Vec<String> = discovered
        .into_iter()
        .filter(|u| {
            let lu = u.to_lowercase();
            !excludes.iter().any(|e| lu.contains(&e.to_lowercase()))
        })
        .collect();
    let excluded = before - urls.len();
    let mut added = 0;
    for inc in includes {
        if !urls.iter().any(|u| u == inc) {
            urls.push(inc.clone());
            added += 1;
        }
    }
    MergedUrls {
        urls,
        excluded,
        added,
    }
}

/// Fetch an llms.txt-style index and ingest every doc URL it lists. `excludes` drops
/// index entries whose URL contains any pattern — the url-ingest analogue of the
/// file-path excludes the git/local paths apply (e.g. an llms.txt entry that 404s).
/// Concurrent page fetches per `url` ingest. Bounded so a large set overlaps
/// network latency without hammering the origin (the per-request retry/backoff
/// in `fetch_url` still handles 429/5xx).
const FETCH_CONCURRENCY: usize = 8;

/// Ceiling on a single local/cloned doc file read whole into memory, mirroring the
/// HTTP body cap — a malicious repo could otherwise ship a multi-GB file to OOM ingest.
const MAX_DOC_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Cap on URLs taken from one llms.txt index — a hostile index could otherwise list
/// millions, and even with bounded per-fetch memory that's an unbounded run.
const MAX_DOC_URLS: usize = 20_000;

// Published Pydantic Markdown prepends the same machine-facing index and query
// instructions to each page. Keep the actual document (including later dividers).
fn published_markdown<'a>(url: &str, body: &'a str) -> &'a str {
    if url.starts_with("https://pydantic.dev/docs/") {
        if let Some((header, page)) = body.split_once("\n---\n") {
            if header.starts_with("> ## Documentation Index")
                && header.contains("## Querying This Documentation")
            {
                return page.trim_start();
            }
        }
    }
    body
}

pub(crate) fn run_url(
    index_url: &str,
    site: &str,
    base_url: &str,
    style: UrlStyle,
    excludes: &[String],
    includes: &[String],
) -> Result<Ingested, String> {
    status!("Fetching index: {index_url}");
    let discovered = crate::source::fetch_doc_urls(index_url)?;
    let MergedUrls {
        urls: doc_urls,
        excluded,
        added,
    } = merge_doc_urls(discovered, excludes, includes);
    if !excludes.is_empty() {
        status!("Excluded {excluded} URL(s): {}", excludes.join(", "));
    }
    if added > 0 {
        status!("Including {added} extra URL(s) omitted by the index");
    }
    let n = doc_urls.len();
    if n > MAX_DOC_URLS {
        return Err(format!(
            "index lists {n} URLs, over the {MAX_DOC_URLS} cap — refusing (a hostile llms.txt could list millions)"
        ));
    }
    let workers = FETCH_CONCURRENCY.min(n.max(1));
    status!("Found {n} doc URLs — fetching with {workers} workers");

    // Fetch concurrently over the shared blocking client and parse each page AS IT
    // ARRIVES, dropping the raw body before pulling the next. A bounded sync_channel
    // back-pressures the workers, so peak memory is the channel depth (≈workers×2
    // bodies, each ≤64MB) — not all N pages at once, which a hostile index could make
    // arbitrarily large. Records land in index-ordered buckets so output stays
    // deterministic regardless of fetch-completion order.
    let mut buckets: Vec<Vec<DocRecord>> = (0..n).map(|_| Vec::new()).collect();
    let mut page_cov: Vec<Option<PageCoverage>> = (0..n).map(|_| None).collect();
    let mut fetch_failures = 0usize;
    {
        let cursor = std::sync::atomic::AtomicUsize::new(0);
        let (tx, rx) =
            std::sync::mpsc::sync_channel::<(usize, Result<String, String>)>(workers * 2);
        std::thread::scope(|s| {
            for _ in 0..workers {
                let tx = tx.clone();
                let cursor = &cursor;
                let doc_urls = &doc_urls;
                s.spawn(move || loop {
                    let i = cursor.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= n {
                        break;
                    }
                    if tx
                        .send((i, crate::source::fetch_url(&doc_urls[i])))
                        .is_err()
                    {
                        break;
                    }
                });
            }
            drop(tx);
            // Drain + parse on this thread while the workers keep fetching.
            let mut received = 0usize;
            for (i, body) in rx {
                received += 1;
                status_inline!("\rfetched {received}/{n}");
                let url = &doc_urls[i];
                let ext = url.rsplit('.').next().unwrap_or("md");
                let raw_page = page_name_from_url(url, base_url);
                // url-ingest strips the extension; for `clean` also drop a trailing /index.
                let page_name = match style {
                    UrlStyle::Clean => raw_page
                        .strip_suffix("/index")
                        .unwrap_or(&raw_page)
                        .to_string(),
                    _ => raw_page,
                };
                match body {
                    Ok(content) => {
                        let content = published_markdown(url, &content);
                        let resolved_base = if base_url.is_empty() {
                            url.rsplit_once('/').map(|(b, _)| b).unwrap_or("")
                        } else {
                            base_url
                        };
                        let records = crate::parsers::parse_file(
                            content,
                            ext,
                            &page_name,
                            site,
                            resolved_base,
                        );
                        page_cov[i] = Some(audit_page(&page_name, content, &records));
                        buckets[i] = records;
                        // `content` (the raw body) is dropped here, before the next is pulled.
                    }
                    Err(e) => {
                        eprintln!("FAIL: [{}/{n}] {page_name}: {e}", i + 1);
                        fetch_failures += 1;
                    }
                }
            }
        });
        status!("");
    }

    let all_records: Vec<DocRecord> = buckets.into_iter().flatten().collect();
    let pages: Vec<PageCoverage> = page_cov.into_iter().flatten().collect();
    Ok(Ingested {
        records: all_records,
        pages,
        fetch_failures,
    })
}

/// Ingest every supported file under a local directory.
pub(crate) fn run_local(
    dir: &Path,
    site: &str,
    base_url: &str,
    glob: Option<&str>,
    excludes: &[String],
    style: UrlStyle,
) -> Result<Ingested, String> {
    if !dir.is_dir() {
        return Err(format!("not a directory: {}", dir.display()));
    }
    let detected = crate::parsers::detect_glob(dir);
    let glob_pattern = glob.unwrap_or(&detected);
    let files = crate::source::find_local_files(dir, glob_pattern, excludes);
    if !excludes.is_empty() {
        status!("Excluding: {}", excludes.join(", "));
    }
    status!(
        "Found {} files ({}) in {}",
        files.len(),
        glob_pattern,
        dir.display()
    );
    Ok(ingest_files(&files, dir, site, base_url, style))
}

/// Clone a git repo (shallow) and ingest the docs under `docs_path`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_git(
    repo_url: &str,
    site: &str,
    base_url: &str,
    docs_path: &str,
    branch: Option<&str>,
    glob: Option<&str>,
    excludes: &[String],
    style: UrlStyle,
) -> Result<Ingested, String> {
    status!("Cloning {repo_url}...");
    let repo_path = crate::source::clone_repo(repo_url, branch, docs_path)?;

    let docs_dir = repo_path.join(docs_path);
    // Containment: even past the syntactic docs_path check, refuse a join that
    // canonicalizes outside the clone root (e.g. a symlink in the checkout).
    if let (Ok(root_c), Ok(docs_c)) = (repo_path.canonicalize(), docs_dir.canonicalize()) {
        if !docs_c.starts_with(&root_c) {
            crate::source::cleanup_repo(&repo_path);
            return Err(format!("docs path '{docs_path}' escapes the clone root"));
        }
    }
    if !docs_dir.is_dir() {
        let available: Vec<String> = std::fs::read_dir(&repo_path)
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.path().is_dir())
                    .filter_map(|e| e.file_name().into_string().ok())
                    .filter(|n| !n.starts_with('.'))
                    .collect()
            })
            .unwrap_or_default();
        crate::source::cleanup_repo(&repo_path);
        return Err(format!(
            "docs path '{docs_path}' not found in {repo_url} (available: {})",
            available.join(", ")
        ));
    }

    let detected = crate::parsers::detect_glob(&docs_dir);
    let glob_pattern = glob.unwrap_or(&detected);
    let files = crate::source::find_local_files(&docs_dir, glob_pattern, excludes);
    if !excludes.is_empty() {
        status!("Excluding: {}", excludes.join(", "));
    }
    status!(
        "Found {} files ({}) in {docs_path}/",
        files.len(),
        glob_pattern
    );

    let records = ingest_files(&files, &docs_dir, site, base_url, style);
    crate::source::cleanup_repo(&repo_path);
    Ok(records)
}

/// Map the `--url-style` flag value to the enum (defaults to `path`).
pub(crate) fn parse_url_style(s: &str) -> UrlStyle {
    match s {
        "clean" => UrlStyle::Clean,
        "mdbook" => UrlStyle::Mdbook,
        "github_blob" => UrlStyle::GithubBlob,
        "docsrs" => UrlStyle::DocsRs,
        _ => UrlStyle::Path,
    }
}

pub(crate) fn cmd_url(args: &[String]) {
    let mut index_url: Option<&str> = None;
    let mut name: Option<&str> = None;
    let mut site: Option<&str> = None;
    let mut base_url: Option<&str> = None;
    let mut output: Option<&str> = None;
    let mut style = UrlStyle::Path;
    let mut excludes: Vec<String> = Vec::new();
    let mut includes: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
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
            "--url-style" => {
                i += 1;
                if let Some(s) = args.get(i) {
                    style = parse_url_style(s);
                }
            }
            "--exclude" => {
                i += 1;
                if let Some(e) = args.get(i) {
                    excludes.push(e.clone());
                }
            }
            "--include" => {
                i += 1;
                if let Some(e) = args.get(i) {
                    includes.push(e.clone());
                }
            }
            other => {
                index_url = Some(other);
            }
        }
        i += 1;
    }

    let index_url = match index_url {
        Some(u) => u,
        None => {
            eprintln!("Error: URL required");
            eprintln!("Usage: dq-ingest url <llms.txt-url> --name <name> --site <site_id>");
            std::process::exit(1);
        }
    };
    let name = name.unwrap_or("docs");
    let site = site.unwrap_or(name);
    let base_url = base_url.unwrap_or("");

    match run_url(index_url, site, base_url, style, &excludes, &includes) {
        Ok(ing) => finish_ingest(ing, output, name),
        Err(e) => {
            eprintln!("ERROR: Failed to fetch index: {e}");
            std::process::exit(1);
        }
    }
}

pub(crate) fn cmd_local(args: &[String]) {
    let mut dir: Option<&str> = None;
    let mut name: Option<&str> = None;
    let mut site: Option<&str> = None;
    let mut base_url: Option<&str> = None;
    let mut output: Option<&str> = None;
    let mut glob_pattern: Option<&str> = None;
    let mut excludes: Vec<String> = Vec::new();
    let mut style = UrlStyle::Path;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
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
            "--glob" => {
                i += 1;
                glob_pattern = args.get(i).map(|s| s.as_str());
            }
            "--url-style" => {
                i += 1;
                if let Some(s) = args.get(i) {
                    style = parse_url_style(s);
                }
            }
            "--exclude" => {
                i += 1;
                if let Some(e) = args.get(i) {
                    excludes.push(e.clone());
                }
            }
            other => {
                dir = Some(other);
            }
        }
        i += 1;
    }

    let dir = match dir {
        Some(d) => PathBuf::from(d),
        None => {
            eprintln!("Error: directory required");
            eprintln!("Usage: dq-ingest local <dir> --name <name> --site <site_id>");
            std::process::exit(1);
        }
    };
    let name = name.unwrap_or("docs");
    let site = site.unwrap_or(name);
    let base_url = base_url.unwrap_or("");

    match run_local(&dir, site, base_url, glob_pattern, &excludes, style) {
        Ok(ing) => finish_ingest(ing, output, name),
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::exit(1);
        }
    }
}

pub(crate) fn cmd_git(args: &[String]) {
    let mut repo_url: Option<&str> = None;
    let mut name: Option<&str> = None;
    let mut site: Option<&str> = None;
    let mut base_url: Option<&str> = None;
    let mut output: Option<&str> = None;
    let mut docs_path = "docs";
    let mut branch: Option<&str> = None;
    let mut glob_pattern: Option<&str> = None;
    let mut excludes: Vec<String> = Vec::new();
    let mut style = UrlStyle::Path;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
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
            "--docs-path" => {
                i += 1;
                docs_path = args.get(i).map(|s| s.as_str()).unwrap_or("docs");
            }
            "--branch" => {
                i += 1;
                branch = args.get(i).map(|s| s.as_str());
            }
            "--glob" => {
                i += 1;
                glob_pattern = args.get(i).map(|s| s.as_str());
            }
            "--url-style" => {
                i += 1;
                if let Some(s) = args.get(i) {
                    style = parse_url_style(s);
                }
            }
            "--exclude" => {
                i += 1;
                if let Some(e) = args.get(i) {
                    excludes.push(e.clone());
                }
            }
            other => {
                repo_url = Some(other);
            }
        }
        i += 1;
    }

    let repo_url = match repo_url {
        Some(u) => u,
        None => {
            eprintln!("Error: git repo URL required");
            eprintln!("Usage: dq-ingest git <repo-url> --name <name> --docs-path <path>");
            std::process::exit(1);
        }
    };
    let name = name.unwrap_or_else(|| {
        repo_url
            .rsplit('/')
            .next()
            .unwrap_or("docs")
            .trim_end_matches(".git")
    });
    let site = site.unwrap_or(name);
    let base_url = base_url.unwrap_or("");

    match run_git(
        repo_url,
        site,
        base_url,
        docs_path,
        branch,
        glob_pattern,
        &excludes,
        style,
    ) {
        Ok(ing) => finish_ingest(ing, output, name),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}

pub(crate) fn ingest_files(
    files: &[PathBuf],
    base_dir: &std::path::Path,
    site: &str,
    base_url: &str,
    style: UrlStyle,
) -> Ingested {
    let mut all_records: Vec<DocRecord> = Vec::new();
    let mut pages: Vec<PageCoverage> = Vec::new();

    for (i, file_path) in files.iter().enumerate() {
        let rel = file_path.strip_prefix(base_dir).unwrap_or(file_path);
        let ext = file_path.extension().and_then(|e| e.to_str()).unwrap_or("");
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        let page_name = crate::common::page_name_for_style(&rel_str, style);
        status_inline!("[{}/{}] {page_name}... ", i + 1, files.len());

        // Cap the file size before reading it whole — a cloned repo is untrusted, and
        // read_to_string would otherwise buffer a multi-GB file into memory (the HTTP
        // path is already bounded by read_capped; this is the local/git equivalent).
        if std::fs::metadata(file_path)
            .map(|m| m.len() > MAX_DOC_FILE_BYTES)
            .unwrap_or(false)
        {
            eprintln!(
                "FAIL: {} exceeds {MAX_DOC_FILE_BYTES}-byte cap — skipped",
                page_name
            );
            continue;
        }
        match std::fs::read_to_string(file_path) {
            Ok(content) => {
                let records = crate::parsers::parse_file(&content, ext, &page_name, site, base_url);
                pages.push(audit_page(&page_name, &content, &records));
                status!("{} records", records.len());
                all_records.extend(records);
            }
            Err(e) => eprintln!("FAIL: {e}"),
        }
    }

    Ingested {
        records: all_records,
        pages,
        ..Default::default()
    }
}

/// Run the coverage audit + spot-checks, print the summary (and `--audit-json` if
/// requested), write the records, and exit non-zero when below the coverage floor.
pub(crate) fn finish_ingest(ing: Ingested, output: Option<&str>, name: &str) {
    let records = crate::common::normalize_and_dedup(ing.records);
    let mut audit = crate::audit::IngestAudit {
        pages: ing.pages,
        fetch_failures: ing.fetch_failures,
        ..Default::default()
    };
    audit.run_spot_checks(&records);
    eprintln!("audit: {}", audit.summary());
    if std::env::args().any(|a| a == "--audit-json") {
        println!("{}", audit.to_json());
    }
    crate::common::dedup_and_write(records, output, name);
    if !audit.passed(crate::audit::MIN_COVERAGE) {
        eprintln!(
            "audit: BELOW FLOOR ({:.0}%) — see issues above",
            crate::audit::MIN_COVERAGE * 100.0
        );
        std::process::exit(2);
    }
}

#[cfg(test)]
mod tests {
    use super::{merge_doc_urls, page_name_from_url};

    #[test]
    fn strips_only_pydantic_query_preamble() {
        let body = "> ## Documentation Index\n\n## Querying This Documentation\n\n---\n\n# Guide\n\n---\nMore";
        assert_eq!(
            super::published_markdown("https://pydantic.dev/docs/ai/tools/index.md", body),
            "# Guide\n\n---\nMore"
        );
        assert_eq!(
            super::published_markdown("https://example.org/a.md", body),
            body
        );
        let plain = "# Guide\n\n---\nMore";
        assert_eq!(
            super::published_markdown("https://pydantic.dev/docs/ai/a.md", plain),
            plain
        );
    }

    #[test]
    fn merge_doc_urls_excludes_then_appends_includes() {
        let discovered = vec![
            "https://x/a.md".to_string(),
            "https://x/theme/b.md".to_string(),
            "https://x/c.md".to_string(),
        ];
        let excludes = vec!["theme/".to_string()];
        let includes = vec![
            "https://x/extra.md".to_string(), // omitted by the index → added
            "https://x/a.md".to_string(),     // already present → not duplicated
        ];
        let out = merge_doc_urls(discovered, &excludes, &includes);
        assert_eq!(
            out.urls,
            vec![
                "https://x/a.md".to_string(),
                "https://x/c.md".to_string(),
                "https://x/extra.md".to_string(),
            ],
            "theme/ excluded, extra appended once, a.md not duplicated"
        );
        assert_eq!((out.excluded, out.added), (1, 1));
    }

    #[test]
    fn merge_doc_urls_noop_without_excludes_or_includes() {
        let discovered = vec!["https://x/a.md".to_string()];
        let out = merge_doc_urls(discovered.clone(), &[], &[]);
        assert_eq!(out.urls, discovered);
        assert_eq!((out.excluded, out.added), (0, 0));
    }

    #[test]
    fn merge_doc_urls_include_overrides_a_matching_exclude() {
        // A broad exclude drops the whole `theme/` category, but an explicit include
        // re-adds one page from it — include wins (fine-grained override).
        let discovered = vec![
            "https://x/theme/keep.md".to_string(),
            "https://x/theme/drop.md".to_string(),
        ];
        let out = merge_doc_urls(
            discovered,
            &["theme/".to_string()],
            &["https://x/theme/keep.md".to_string()],
        );
        assert_eq!(out.urls, vec!["https://x/theme/keep.md".to_string()]);
        assert_eq!((out.excluded, out.added), (2, 1));
    }

    #[test]
    fn page_name_preserves_subdirs_to_avoid_collisions() {
        let base = "https://code.claude.com/docs";
        let top = page_name_from_url("https://code.claude.com/docs/en/overview.md", base);
        let nested = page_name_from_url(
            "https://code.claude.com/docs/en/agent-sdk/overview.md",
            base,
        );
        assert_eq!(top, "en/overview");
        assert_eq!(nested, "en/agent-sdk/overview");
        assert_ne!(
            top, nested,
            "same filename, different dirs must not collide"
        );
    }

    #[test]
    fn page_name_falls_back_to_filename_off_base() {
        assert_eq!(page_name_from_url("https://x.io/a/b/guide.md", ""), "guide");
        assert_eq!(
            page_name_from_url("https://other.test/foo.md", "https://x.io"),
            "foo"
        );
    }
}
