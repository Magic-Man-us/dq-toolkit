//! `tree` — ingest an llms.txt into a progressive-disclosure filesystem tree.
//!
//! Fetches every page the index links (in parallel), cleans each to markdown, and
//! runs the [`crate::tree`] emitter: a heading-mirrored directory tree of ≤125-line
//! files with extracted artifacts under `examples/`/`scripts/`/`templates/` and
//! absolute-path cross-links. Also writes the index JSONL for `dq-sql import`.

use crate::common;
use crate::tree::{self, TreeConfig, MAX_LINES};
use dq_engine::DocRecord;
use std::path::PathBuf;
use std::thread;

const DEFAULT_MAX_LEVEL: usize = 3;
const FETCH_WORKERS: usize = 12;

pub(crate) fn cmd_tree(args: &[String]) {
    let mut index_url: Option<&str> = None;
    let mut out: Option<&str> = None;
    let mut site: Option<&str> = None;
    let mut name: Option<&str> = None;
    let mut link_root: Option<&str> = None;
    let mut base_url = "";
    let mut max_level = DEFAULT_MAX_LEVEL;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--out" => {
                i += 1;
                out = args.get(i).map(|s| s.as_str());
            }
            "--site" => {
                i += 1;
                site = args.get(i).map(|s| s.as_str());
            }
            "--name" => {
                i += 1;
                name = args.get(i).map(|s| s.as_str());
            }
            "--link-root" => {
                i += 1;
                link_root = args.get(i).map(|s| s.as_str());
            }
            "--base-url" => {
                i += 1;
                base_url = args.get(i).map(|s| s.as_str()).unwrap_or("");
            }
            "--max-heading-level" | "--max-level" => {
                i += 1;
                if let Some(v) = args.get(i).and_then(|s| s.parse().ok()) {
                    max_level = v;
                }
            }
            other => index_url = Some(other),
        }
        i += 1;
    }

    let Some(index_url) = index_url else {
        eprintln!(
            "Usage: dq-ingest tree <llms.txt-url> --out <dir> --site <id> \
             [--base-url <b>] [--link-root /id] [--max-heading-level N]"
        );
        std::process::exit(1);
    };
    let name = name.unwrap_or("docs");
    let site = site.unwrap_or(name);
    let Some(out) = out.map(PathBuf::from) else {
        eprintln!("Error: --out <dir> required");
        std::process::exit(1);
    };
    let link_root = link_root
        .map(String::from)
        .unwrap_or_else(|| format!("/{site}"));

    let urls = match crate::source::fetch_doc_url_sections(index_url) {
        Ok(u) => u,
        Err(e) => {
            eprintln!("ERROR: failed to fetch index: {e}");
            std::process::exit(1);
        }
    };
    if urls.is_empty() {
        eprintln!("No doc links found in {index_url}");
        std::process::exit(1);
    }
    eprintln!("tree: {} pages from {index_url}", urls.len());

    let pages = fetch_pages(&urls, base_url);
    let mut cfg = TreeConfig {
        out_root: out.clone(),
        link_root,
        site: site.to_string(),
        max_lines: MAX_LINES,
        category: None,
    };

    let mut records: Vec<DocRecord> = Vec::new();
    let (mut files, mut artifacts, mut overflow) = (0usize, 0usize, 0usize);
    for (page_path, title, md, category) in &pages {
        cfg.category = category.clone();
        let root = tree::parse_tree(md, title, max_level);
        match tree::emit_tree(&root, page_path, &cfg) {
            Ok(emitted) => {
                files += emitted.len();
                overflow += emitted.iter().filter(|e| e.overflow).count();
                artifacts += emitted
                    .iter()
                    .filter(|e| is_artifact(&e.record.page))
                    .count();
                records.extend(emitted.into_iter().map(|e| e.record));
            }
            Err(e) => eprintln!("emit FAIL {page_path}: {e}"),
        }
    }

    let index_path = out.join(format!("{name}.index.jsonl"));
    match common::write_records_to(&records, &index_path) {
        Ok(n) => eprintln!("tree: indexed {n} records -> {}", index_path.display()),
        Err(e) => eprintln!("WARN: failed to write index jsonl: {e}"),
    }
    eprintln!(
        "tree: wrote {files} files ({artifacts} artifacts) under {}; \
         {overflow} oversize (indivisible code/tables kept whole)",
        out.display()
    );
}

fn is_artifact(page: &str) -> bool {
    page.starts_with("examples/") || page.starts_with("scripts/") || page.starts_with("templates/")
}

/// A fetched page: `(page_path, title, cleaned_markdown, category)`.
type Page = (String, String, String, Option<String>);

/// Fetch + clean every page across [`FETCH_WORKERS`] threads, carrying each URL's
/// llms.txt section through as the page category.
fn fetch_pages(urls: &[(String, Option<String>)], base_url: &str) -> Vec<Page> {
    let workers = FETCH_WORKERS.min(urls.len().max(1));
    let chunk = urls.len().div_ceil(workers).max(1);
    thread::scope(|s| {
        let handles: Vec<_> = urls
            .chunks(chunk)
            .map(|group| s.spawn(move || fetch_group(group, base_url)))
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    })
}

fn fetch_group(urls: &[(String, Option<String>)], base_url: &str) -> Vec<Page> {
    let mut out = Vec::new();
    for (url, category) in urls {
        match crate::source::fetch_url(url) {
            Ok(content) => {
                let ext = url.rsplit('.').next().unwrap_or("md").to_lowercase();
                let cleaned = if ext == "html" || ext == "htm" {
                    dq_engine::html::html_to_text(&content)
                } else {
                    crate::mdx::clean_mdx(&content)
                };
                let page_path = page_path_from(url, base_url);
                let title = page_path
                    .rsplit('/')
                    .next()
                    .unwrap_or("page")
                    .replace('-', " ")
                    .split_whitespace()
                    .map(common::capitalize)
                    .collect::<Vec<_>>()
                    .join(" ");
                out.push((page_path, title, cleaned, category.clone()));
            }
            Err(e) => eprintln!("fetch FAIL {url}: {e}"),
        }
    }
    out
}

/// Page's slash path under the doc set: strip `base_url` (or the scheme+host),
/// drop the extension, and collapse a trailing `/index`.
fn page_path_from(url: &str, base_url: &str) -> String {
    let rel = if !base_url.is_empty() {
        url.strip_prefix(base_url)
            .or_else(|| url.strip_prefix(base_url.trim_end_matches('/')))
            .unwrap_or(url)
    } else {
        url.split_once("://")
            .and_then(|(_, host_path)| host_path.split_once('/'))
            .map(|(_, path)| path)
            .unwrap_or(url)
    };
    let rel = common::strip_extension(rel.trim_start_matches('/'));
    let rel = rel.strip_suffix("/index").unwrap_or(&rel);
    if rel.is_empty() {
        "index".to_string()
    } else {
        rel.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_path_strips_base_ext_and_index() {
        assert_eq!(
            page_path_from("https://x.dev/docs/a/b/index.md", "https://x.dev/docs"),
            "a/b"
        );
        assert_eq!(
            page_path_from("https://x.dev/docs/a/page.md", "https://x.dev/docs/"),
            "a/page"
        );
        assert_eq!(
            page_path_from("https://x.dev/guide/intro.html", ""),
            "guide/intro"
        );
    }
}
