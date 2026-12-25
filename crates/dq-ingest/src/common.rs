//! Shared utilities used across parsers, splitters, and commands.

use dq_engine::doc_sets::UrlStyle;
use dq_engine::DocRecord;
use regex::Regex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::LazyLock;

pub static QUIET: AtomicBool = AtomicBool::new(false);

pub fn is_quiet() -> bool {
    QUIET.load(Ordering::Relaxed)
}

/// Print status/progress to stderr (suppressed by --quiet). Use `eprintln!` directly for errors.
#[macro_export]
macro_rules! status {
    ($($arg:tt)*) => {
        if !$crate::common::is_quiet() {
            eprintln!($($arg)*);
        }
    };
}

/// Like `status!` but uses `eprint!` (no newline).
#[macro_export]
macro_rules! status_inline {
    ($($arg:tt)*) => {
        if !$crate::common::is_quiet() {
            eprint!($($arg)*);
        }
    };
}

static SLUG_STRIP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^\w\s-]").expect("SLUG_STRIP regex"));

static SLUG_SEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[-\s]+").expect("SLUG_SEP regex"));

pub const MAX_RECORD_CHARS: usize = 6000;
pub const MIN_RECORD_CHARS: usize = 50;

pub fn slugify(s: &str) -> String {
    let lower = s.to_lowercase();
    let stripped = SLUG_STRIP.replace_all(&lower, "");
    let slugged = SLUG_SEP.replace_all(&stripped, "-");
    slugged.trim_matches('-').to_string()
}

pub fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        None => String::new(),
        Some(f) => f.to_uppercase().to_string() + c.as_str(),
    }
}

pub fn build_url(base_url: &str, page_name: &str, anchor: Option<&str>) -> String {
    let base = if base_url.is_empty() {
        page_name.to_string()
    } else {
        format!("{}/{}", base_url.trim_end_matches('/'), page_name)
    };

    match anchor {
        Some(a) if !a.is_empty() => format!("{base}#{a}"),
        _ => base,
    }
}

pub fn build_url_html(base_url: &str, page_name: &str, anchor: Option<&str>) -> String {
    // Build base URL without anchor first — we need to append .html before the fragment
    let base = build_url(base_url, page_name, None);
    let base = if !base.ends_with(".html") && !base.contains('#') {
        format!("{base}.html")
    } else {
        base
    };
    match anchor {
        Some(a) if !a.is_empty() => format!("{base}#{a}"),
        _ => base,
    }
}

pub fn strip_extension(name: &str) -> String {
    name.trim_end_matches(".md")
        .trim_end_matches(".mdx")
        .trim_end_matches(".html")
        .trim_end_matches(".htm")
        .trim_end_matches(".rst")
        .trim_end_matches(".txt")
        .to_string()
}

/// Turn a source-relative path (with extension) into the `page_name` the URL builder
/// uses, per the recipe's `url_style`. The builder then does `base_url/<page_name>#anchor`,
/// so shaping the page_name here makes every record's URL resolve without touching parsers.
pub fn page_name_for_style(rel_with_ext: &str, style: UrlStyle) -> String {
    let rel = rel_with_ext.replace('\\', "/");
    match style {
        UrlStyle::GithubBlob => rel, // keep the real filename so the blob URL resolves
        // mdBook and docs.rs both serve `<path>.html`; docs.rs's crate/version prefix
        // lives in the recipe's base_url (e.g. docs.rs/<crate>/latest/<crate>).
        UrlStyle::Mdbook | UrlStyle::DocsRs => format!("{}.html", strip_extension(&rel)),
        UrlStyle::Clean => {
            let s = strip_extension(&rel);
            s.strip_suffix("/index").unwrap_or(&s).to_string()
        }
        UrlStyle::Path => strip_extension(&rel),
    }
}

/// Split text into chunks that fit within `max_chars`.
/// Strategy: paragraph breaks → table-aware → line-based fallback.
/// Boundary hierarchy, coarsest first: paragraph, line, sentence, word.
const CHUNK_SEPARATORS: &[&str] = &["\n\n", "\n", ". ", " "];

/// Split `text` into chunks each ≤ `max_chars` (bytes), preferring the coarsest
/// boundary that fits. One recursive pass over the separator hierarchy, falling
/// to a UTF-8-safe character cut for content with no separators — so the result
/// is *guaranteed* ≤ max_chars with no special-cases to misfire.
pub fn chunk_text(text: &str, max_chars: usize) -> Vec<String> {
    split_to_max(text.trim(), max_chars, 0)
}

fn split_to_max(text: &str, max: usize, depth: usize) -> Vec<String> {
    let text = text.trim();
    if text.is_empty() {
        return Vec::new();
    }
    if text.len() <= max {
        return vec![text.to_string()];
    }
    let Some(&sep) = CHUNK_SEPARATORS.get(depth) else {
        return char_split(text, max); // separators exhausted
    };
    if !text.contains(sep) {
        return split_to_max(text, max, depth + 1); // this boundary absent, try finer
    }
    // Greedily pack `sep`-delimited parts into ≤max chunks; a single part bigger
    // than max is recursed into at the next-finer boundary.
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for part in text.split(sep) {
        if part.len() > max {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            out.extend(split_to_max(part, max, depth + 1));
            continue;
        }
        let joined = if cur.is_empty() {
            part.len()
        } else {
            cur.len() + sep.len() + part.len()
        };
        if joined > max && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push_str(sep);
        }
        cur.push_str(part);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out.into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// UTF-8-safe hard cut at `max` bytes — only reached when no separator applies.
fn char_split(text: &str, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while rest.len() > max {
        let mut cut = max;
        while cut > 0 && !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        if cut == 0 {
            cut = max;
            while cut < rest.len() && !rest.is_char_boundary(cut) {
                cut += 1;
            }
        }
        out.push(rest[..cut].to_string());
        rest = &rest[cut..];
    }
    if !rest.is_empty() {
        out.push(rest.to_string());
    }
    out
}

/// Flush accumulated section lines into DocRecord(s), chunking if needed.
#[allow(clippy::too_many_arguments)] // url_builder varies per parser; context isn't a shared struct
pub fn flush_section(
    records: &mut Vec<DocRecord>,
    title: &str,
    level: i32,
    anchor: &Option<String>,
    body: &str,
    page_name: &str,
    source_site: &str,
    url_builder: fn(&str, &str, Option<&str>) -> String,
    base_url: &str,
) {
    // Count characters (not bytes), trimmed, to match the same gate in
    // normalize_records / cap_oversized / the audit's check_bodies — otherwise a
    // short multibyte body could pass here and then be dropped downstream (or
    // vice versa), which the constant's name (…_CHARS) already implies it won't.
    if body.trim().chars().count() < MIN_RECORD_CHARS {
        return;
    }

    let chunks = if body.len() > MAX_RECORD_CHARS {
        chunk_text(body, MAX_RECORD_CHARS)
    } else {
        vec![body.to_string()]
    };

    for (i, chunk) in chunks.iter().enumerate() {
        // Each chunk needs a UNIQUE anchor (and therefore URL) — otherwise dedup,
        // which keys on the URL, merges the chunks back into one oversized record.
        let record_anchor = if i == 0 {
            anchor.clone()
        } else {
            anchor.as_ref().map(|a| format!("{a}-{i}"))
        };
        let url = url_builder(base_url, page_name, record_anchor.as_deref());

        records.push(DocRecord {
            title: title.to_string(),
            anchor: record_anchor,
            heading_level: level,
            md_text: chunk.clone(),
            url,
            page: format!("docs/{}", page_name),
            source_site: source_site.to_string(),
            category: None,
        });
    }
}

/// Drop empty/sub-MIN bodies and empty titles, trim titles, fill missing anchors.
/// Deterministic; runs on every ingest. Oversized splitting is deferred to
/// `cap_oversized` (after dedup) so that dedup's same-URL merges are capped too.
pub(crate) fn normalize_records(records: Vec<DocRecord>) -> Vec<DocRecord> {
    let mut out: Vec<DocRecord> = Vec::with_capacity(records.len());
    for mut record in records {
        // chars().count() (not .len()) to match the audit's bodyless check exactly.
        if record.md_text.trim().chars().count() < MIN_RECORD_CHARS
            || record.title.trim().is_empty()
        {
            continue;
        }
        let trimmed = record.title.trim();
        if trimmed.len() != record.title.len() {
            record.title = trimmed.to_string();
        }
        if record.anchor.is_none() || record.anchor.as_deref() == Some("") {
            let slug = slugify(&record.title);
            record.anchor = Some(if slug.is_empty() {
                format!("{}-{}", slugify(&record.page), out.len())
            } else {
                slug
            });
        }
        out.push(record);
    }
    out
}

/// Append the chunk/dedup disambiguator `n` to a URL's FRAGMENT, never its path, so the
/// link still resolves to a real page: `https://x/p#sec` → `…#sec-2`; a fragmentless
/// `https://x/p/index` → `…/index#2` (path intact). Appending to the path instead would
/// 404 (`…/index-2` is not a real page).
fn disambiguated_url(url: &str, n: usize) -> String {
    match url.split_once('#') {
        Some((base, frag)) => format!("{base}#{frag}-{n}"),
        None => format!("{url}#{n}"),
    }
}

/// Disambiguate a record by `n`: extend its anchor and mirror that into the URL fragment
/// (via `disambiguated_url`), keeping anchor and URL fragment in sync.
fn apply_suffix(r: &mut DocRecord, n: usize) {
    r.url = disambiguated_url(&r.url, n);
    r.anchor = Some(match r.anchor.as_deref() {
        Some(a) if !a.is_empty() => format!("{a}-{n}"),
        _ => n.to_string(),
    });
}

/// Split any record exceeding MAX into ≤MAX pieces with unique anchors/URLs. Runs
/// AFTER dedup: dedup merges same-URL records by concatenation, which can itself
/// produce an oversized body, so capping must be the last step. Sub-MIN tail pieces
/// (a short remainder left by the splitter) are dropped.
fn cap_oversized(records: Vec<DocRecord>) -> Vec<DocRecord> {
    let mut out: Vec<DocRecord> = Vec::with_capacity(records.len());
    for record in records {
        if record.md_text.len() <= MAX_RECORD_CHARS {
            out.push(record);
            continue;
        }
        for (i, ch) in chunk_text(&record.md_text, MAX_RECORD_CHARS)
            .into_iter()
            .enumerate()
        {
            if ch.trim().chars().count() < MIN_RECORD_CHARS {
                continue;
            }
            let mut r = record.clone();
            r.md_text = ch;
            if i > 0 {
                apply_suffix(&mut r, i);
            }
            out.push(r);
        }
    }
    out
}

/// Final guarantee: every record has a distinct URL. `cap_oversized`'s suffix (and any
/// other source) can collide with a real anchor that slugified to the same `…-{n}` form;
/// bump a duplicate to the next free fragment suffix so the audit's collision check
/// (same URL, differing bodies) can never fire.
fn ensure_unique_urls(records: Vec<DocRecord>) -> Vec<DocRecord> {
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out: Vec<DocRecord> = Vec::with_capacity(records.len());
    for mut r in records {
        if seen.insert(r.url.clone()) {
            out.push(r);
            continue;
        }
        let mut n = 2;
        while seen.contains(&disambiguated_url(&r.url, n)) {
            n += 1;
        }
        apply_suffix(&mut r, n);
        seen.insert(r.url.clone());
        out.push(r);
    }
    out
}

/// Normalize, dedup, cap oversized, then guarantee unique URLs — the shared cleanup for
/// callers that manage their own output (the refresh path). `dedup_and_write` applies
/// the same steps.
pub(crate) fn normalize_and_dedup(records: Vec<DocRecord>) -> Vec<DocRecord> {
    ensure_unique_urls(cap_oversized(dedup_content(dedup(normalize_records(
        records,
    )))))
}

/// Normalize, dedup, cap oversized, and write; log if records were dropped/split.
pub fn dedup_and_write(records: Vec<DocRecord>, output: Option<&str>, name: &str) {
    let before = records.len();
    let records = normalize_and_dedup(records);
    if before != records.len() {
        status!("Deduped: {} → {}", before, records.len());
    }
    let path = resolve_output_path(output, name);
    let old = count_jsonl_records(&path);
    write_jsonl(&records, output, name);
    status!("{}", delta_message(name, old, records.len()));
    append_history(name, &path, old, records.len());
}

fn resolve_output_path(output: Option<&str>, name: &str) -> std::path::PathBuf {
    match output {
        Some(p) => std::path::PathBuf::from(p),
        None => std::path::PathBuf::from("data").join(format!("{name}.jsonl")),
    }
}

fn count_jsonl_records(path: &std::path::Path) -> usize {
    match std::fs::read_to_string(path) {
        Ok(s) => s.lines().filter(|l| !l.trim().is_empty()).count(),
        Err(_) => 0,
    }
}

fn delta_message(name: &str, old: usize, new: usize) -> String {
    if old == 0 {
        format!("{name} — new set, {new} records")
    } else {
        let delta = new as i64 - old as i64;
        let pct = (new as f64 - old as f64) / old as f64 * 100.0;
        format!("{name} — {old} → {new} records ({delta:+}, {pct:+.1}%)")
    }
}

fn ingest_history_path() -> std::path::PathBuf {
    dq_engine::paths::data_dir().join("ingest-history.jsonl")
}

fn append_history(name: &str, path: &std::path::Path, old: usize, new: usize) {
    use std::io::Write;
    let pct = if old == 0 {
        serde_json::Value::Null
    } else {
        let raw = (new as f64 - old as f64) / old as f64 * 100.0;
        serde_json::json!((raw * 10.0).round() / 10.0)
    };
    let entry = serde_json::json!({
        "ts": iso_utc_now(),
        "name": name,
        "file": path.display().to_string(),
        "old": old,
        "new": new,
        "delta": new as i64 - old as i64,
        "pct": pct,
    });
    let log = ingest_history_path();
    if let Some(parent) = log.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
    {
        let _ = writeln!(f, "{entry}");
    }
}

fn iso_utc_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (days, tod) = (secs / 86400, secs % 86400);
    let (h, m, s) = (tod / 3600, (tod % 3600) / 60, tod % 60);
    let (y, mo, d) = civil_from_days(days as i64);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

// days since 1970-01-01 → (year, month, day), proleptic Gregorian (Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Write records as JSONL to an explicit path, returning the count. Unlike
/// `write_jsonl`, returns errors instead of exiting (the refresh path swaps atomically).
pub(crate) fn write_records_to(
    records: &[DocRecord],
    path: &std::path::Path,
) -> std::io::Result<usize> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
    for record in records {
        serde_json::to_writer(&mut file, record).map_err(std::io::Error::other)?;
        writeln!(file)?;
    }
    file.flush()?;
    Ok(records.len())
}

/// Collapse records sharing a (url, anchor) key. Identical bodies → keep one.
/// DIFFERING bodies (two sections that slugify to the same anchor on one page) →
/// MERGE their text into one record, rather than dropping the later one — that
/// preserves the content while keeping a single valid link per key.
fn dedup(records: Vec<DocRecord>) -> Vec<DocRecord> {
    let mut order: Vec<String> = Vec::new();
    let mut by_key: std::collections::HashMap<String, DocRecord> = std::collections::HashMap::new();
    for r in records {
        // Key on the URL alone — it already encodes page#anchor (built by build_url),
        // so it is the canonical identity (matches audit's record_key/collision check).
        let key = r.url.clone();
        match by_key.get_mut(&key) {
            None => {
                order.push(key.clone());
                by_key.insert(key, r);
            }
            Some(existing) => {
                let incoming = r.md_text.trim();
                if !incoming.is_empty() && !existing.md_text.contains(incoming) {
                    existing.md_text.push_str("\n\n");
                    existing.md_text.push_str(incoming);
                }
            }
        }
    }
    order
        .into_iter()
        .filter_map(|k| by_key.remove(&k))
        .collect()
}

/// Drop records that repeat an earlier record's (title, body) under a different URL
/// — boilerplate sections copied onto many pages (e.g. a component library's shared
/// "accessibility guidelines" block on every component page). The first occurrence is
/// the source of truth and stays searchable; the rest are redundant index rows that
/// otherwise crowd results with the same text. Keyed on title AND body so distinct
/// entries that merely share a body (e.g. two methods returning `void`) are kept.
fn dedup_content(records: Vec<DocRecord>) -> Vec<DocRecord> {
    let mut seen: std::collections::HashSet<(String, String)> = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(records.len());
    for r in records {
        let key = (r.title.trim().to_string(), r.md_text.trim().to_string());
        if seen.insert(key) {
            out.push(r);
        }
    }
    out
}

fn write_jsonl(records: &[DocRecord], output: Option<&str>, name: &str) {
    use std::io::Write;

    let output_path = resolve_output_path(output, name);

    if let Some(parent) = output_path.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            eprintln!("Cannot create directory {}: {e}", parent.display());
            std::process::exit(1);
        }
    }

    let mut file =
        std::io::BufWriter::new(std::fs::File::create(&output_path).unwrap_or_else(|e| {
            eprintln!("Cannot create {}: {e}", output_path.display());
            std::process::exit(1);
        }));

    for record in records {
        serde_json::to_writer(&mut file, record).unwrap_or_else(|e| {
            eprintln!("Write error: {e}");
            std::process::exit(1);
        });
        writeln!(file).unwrap_or_else(|e| {
            eprintln!("Write error: {e}");
            std::process::exit(1);
        });
    }

    status!("\n{} records → {}", records.len(), output_path.display());
}

#[cfg(test)]
mod ingest_history_tests {
    use super::*;

    fn rec(title: &str, anchor: Option<&str>, body: &str) -> DocRecord {
        DocRecord {
            title: title.to_string(),
            anchor: anchor.map(|s| s.to_string()),
            heading_level: 2,
            md_text: body.to_string(),
            url: format!("https://x/{title}"),
            page: "docs/p".to_string(),
            source_site: "s".to_string(),
            category: None,
        }
    }

    #[test]
    fn dedup_content_drops_repeated_title_body_keeps_distinct_titles() {
        let mk = |title: &str, url: &str, body: &str| DocRecord {
            title: title.to_string(),
            anchor: Some("a".to_string()),
            heading_level: 2,
            md_text: body.to_string(),
            url: url.to_string(),
            page: "docs/p".to_string(),
            source_site: "s".to_string(),
            category: None,
        };
        let boiler = "Follow the shared accessibility guidelines for every component here.";
        let records = vec![
            mk("Accessibility", "https://x/alert#a", boiler),
            mk("Accessibility", "https://x/card#a", boiler), // repeated title+body -> dropped
            mk("Accessibility", "https://x/anchor#a", boiler), // repeated -> dropped
            mk("destroy", "https://x/q#destroy", "Returns void"),
            mk("clear", "https://x/q#clear", "Returns void"), // same body, diff title -> kept
        ];
        let out = dedup_content(records);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].url, "https://x/alert#a"); // first occurrence is the source of truth
        assert!(out.iter().any(|r| r.title == "destroy"));
        assert!(out.iter().any(|r| r.title == "clear"));
    }

    #[test]
    fn normalize_fills_anchors_trims_and_drops_empty() {
        let body = "This is a sufficiently long body that clears the minimum record length.";
        let records = vec![
            rec("  Spaced  ", None, body),
            rec("Has Anchor", Some("keep-me"), body),
            rec("Empty Body", None, "   "),
            rec("Too Short", None, "tiny"),
            rec("", None, body),
        ];
        let out = normalize_records(records);
        assert_eq!(
            out.len(),
            2,
            "empty-body, sub-MIN-body, and empty-title records dropped"
        );
        assert_eq!(out[0].title, "Spaced", "title trimmed");
        assert_eq!(
            out[0].anchor.as_deref(),
            Some("spaced"),
            "anchor filled from title"
        );
        assert_eq!(
            out[1].anchor.as_deref(),
            Some("keep-me"),
            "existing anchor untouched"
        );
    }

    #[test]
    fn counts_nonempty_jsonl_lines() {
        let p = std::env::temp_dir().join(format!("dqih_count_{}.jsonl", std::process::id()));
        std::fs::write(&p, "{}\n{}\n\n{}\n").unwrap();
        assert_eq!(count_jsonl_records(&p), 3);
        assert_eq!(
            count_jsonl_records(std::path::Path::new("/no/such/file")),
            0
        );
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn oversized_record_splits_with_unique_urls_and_survives_dedup() {
        // The real bug: chunks shared one URL, so dedup re-merged them into one
        // oversized record. Each split piece must get a unique URL.
        let big = "alpha beta gamma delta ".repeat(1000); // ~23 KB
        let rec = DocRecord {
            title: "Colors".into(),
            anchor: Some("colors".into()),
            heading_level: 2,
            md_text: big,
            url: "https://x/p#colors".into(),
            page: "docs/p".into(),
            source_site: "s".into(),
            category: None,
        };
        let out = normalize_and_dedup(vec![rec]);
        assert!(out.len() > 1, "oversized record split into multiple pieces");
        assert!(
            out.iter().all(|r| r.md_text.len() <= MAX_RECORD_CHARS),
            "every piece <= MAX"
        );
        let urls: std::collections::HashSet<_> = out.iter().map(|r| r.url.clone()).collect();
        assert_eq!(
            urls.len(),
            out.len(),
            "unique URLs — dedup must not re-merge the pieces"
        );
    }

    #[test]
    fn dedup_merge_that_exceeds_max_is_capped_after_dedup() {
        // Two distinct records share one URL (a real anchor collision). dedup
        // concatenates them; the merged body exceeds MAX. cap_oversized runs after
        // dedup, so the merged record is still split to ≤MAX.
        let half = "lorem ipsum dolor sit amet ".repeat(160); // ~4.3 KB each
        let a = DocRecord {
            title: "Collide".into(),
            anchor: Some("collide".into()),
            heading_level: 2,
            md_text: half.clone(),
            url: "https://x/p#collide".into(),
            page: "docs/p".into(),
            source_site: "s".into(),
            category: None,
        };
        let mut b = a.clone();
        b.md_text = format!("{half} TAILMARKER");
        let out = normalize_and_dedup(vec![a, b]);
        assert!(out.len() > 1, "merged-then-oversized record was split");
        assert!(
            out.iter().all(|r| r.md_text.len() <= MAX_RECORD_CHARS),
            "every piece <= MAX"
        );
        let urls: std::collections::HashSet<_> = out.iter().map(|r| r.url.clone()).collect();
        assert_eq!(
            urls.len(),
            out.len(),
            "unique URLs after the post-dedup split"
        );
    }

    #[test]
    fn split_suffix_collision_with_real_anchor_is_disambiguated() {
        // A real section already anchored `sec-1`, plus an oversized `sec` whose split
        // produces `sec-1`. Without ensure_unique_urls these collide (the fastapi
        // release-notes `translations-1-1` bug); after it, every URL is distinct.
        let body = "word ".repeat(40); // ~200 chars, > MIN
        let oversized = "lorem ipsum dolor ".repeat(500); // ~9 KB → splits to sec, sec-1
        let real = DocRecord {
            title: "Sec One".into(),
            anchor: Some("sec-1".into()),
            heading_level: 2,
            md_text: format!("{body} DISTINCT-A"),
            url: "https://x/p#sec-1".into(),
            page: "docs/p".into(),
            source_site: "s".into(),
            category: None,
        };
        let big = DocRecord {
            title: "Sec".into(),
            anchor: Some("sec".into()),
            heading_level: 2,
            md_text: oversized,
            url: "https://x/p#sec".into(),
            page: "docs/p".into(),
            source_site: "s".into(),
            category: None,
        };
        let out = normalize_and_dedup(vec![real, big]);
        let urls: Vec<_> = out.iter().map(|r| r.url.clone()).collect();
        let uniq: std::collections::HashSet<_> = urls.iter().cloned().collect();
        assert_eq!(uniq.len(), urls.len(), "no two records share a URL");
        assert!(
            crate::audit::check_collisions(&out).is_empty(),
            "audit reports zero collisions"
        );
    }

    #[test]
    fn split_suffix_lands_in_fragment_not_path() {
        // A fragmentless page URL (the common llms.txt shape) that gets split must keep
        // its path intact and disambiguate via a #fragment — otherwise the continuation
        // chunks 404 (`…/index-1` is not a real page; `…/index#1` resolves).
        let oversized = "lorem ipsum dolor sit ".repeat(800); // ~17 KB
        let rec = DocRecord {
            title: "Overview".into(),
            anchor: None,
            heading_level: 1,
            md_text: oversized,
            url: "https://x/docs/overview/index".into(),
            page: "docs/overview/index".into(),
            source_site: "s".into(),
            category: None,
        };
        let out = normalize_and_dedup(vec![rec]);
        assert!(
            out.len() > 1,
            "oversized fragmentless page split into pieces"
        );
        for r in &out {
            let path = r.url.split('#').next().unwrap();
            assert_eq!(
                path, "https://x/docs/overview/index",
                "path never altered by the suffix"
            );
        }
        let urls: std::collections::HashSet<_> = out.iter().map(|r| r.url.clone()).collect();
        assert_eq!(urls.len(), out.len(), "fragment suffixes keep URLs unique");
    }

    #[test]
    fn chunk_text_never_exceeds_max_even_without_separators() {
        // a giant block with NO blank-line/newline separators (the 58KB cloudscape case)
        let blob = "x".repeat(50_000);
        for c in chunk_text(&blob, MAX_RECORD_CHARS) {
            assert!(
                c.len() <= MAX_RECORD_CHARS,
                "no-separator blob chunk {} > {}",
                c.len(),
                MAX_RECORD_CHARS
            );
        }
        // a giant single table row (one line, no internal newline)
        let row = format!("| {} |", "cell ".repeat(20_000));
        for c in chunk_text(&row, MAX_RECORD_CHARS) {
            assert!(
                c.len() <= MAX_RECORD_CHARS,
                "giant row chunk {} > {}",
                c.len(),
                MAX_RECORD_CHARS
            );
        }
        // normal prose still chunks on paragraph boundaries (regression guard)
        let prose = (0..50)
            .map(|i| format!("Paragraph {i} has some words in it."))
            .collect::<Vec<_>>()
            .join("\n\n");
        let chunks = chunk_text(&prose, MAX_RECORD_CHARS);
        assert!(chunks.iter().all(|c| c.len() <= MAX_RECORD_CHARS));
        assert!(
            chunks.join(" ").contains("Paragraph 49"),
            "no content dropped"
        );
    }

    #[test]
    fn delta_message_formats() {
        assert_eq!(delta_message("x", 0, 301), "x — new set, 301 records");
        assert_eq!(
            delta_message("x", 1313, 2748),
            "x — 1313 → 2748 records (+1435, +109.3%)"
        );
        assert_eq!(
            delta_message("x", 200, 150),
            "x — 200 → 150 records (-50, -25.0%)"
        );
    }

    #[test]
    fn history_appends_jsonl_entry() {
        let dir = std::env::temp_dir().join(format!("dqih_hist_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::env::set_var("XDG_DATA_HOME", &dir);
        append_history("setx", std::path::Path::new("data/setx.jsonl"), 100, 150);
        let log = dir.join("dq/ingest-history.jsonl");
        let content = std::fs::read_to_string(&log).unwrap();
        let v: serde_json::Value = serde_json::from_str(content.lines().next().unwrap()).unwrap();
        assert_eq!(v["name"], "setx");
        assert_eq!(v["old"], 100);
        assert_eq!(v["new"], 150);
        assert_eq!(v["delta"], 50);
        std::env::remove_var("XDG_DATA_HOME");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
