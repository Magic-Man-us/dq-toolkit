//! Ingestion quality audit: an independent, more-inclusive reference extractor
//! compared against produced DocRecords to prove no content/link is lost.

use dq_engine::DocRecord;
use regex::Regex;
use std::collections::BTreeMap;
use std::sync::LazyLock;

pub const MIN_LINE_CHARS: usize = 12;
pub const UNIT_MATCH: f64 = 0.8;
pub const WARN_COVERAGE: f64 = 0.85;
pub const MIN_COVERAGE: f64 = 0.70;

static WORD_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[a-z0-9]+").expect("WORD_RE"));

/// Lowercase alphanumeric words of length >= 3.
pub fn tokens(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    WORD_RE
        .find_iter(&lower)
        .map(|m| m.as_str().to_string())
        .filter(|w| w.len() >= 3)
        .collect()
}

static TAG_ONLY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^</?[A-Za-z][A-Za-z0-9]*(\s[^>]*)?/?>$").expect("TAG_ONLY"));
static LEAD_MARKER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(#{1,6}\s+|[-*+]\s+|\d+\.\s+|>\s+)").expect("LEAD_MARKER"));
static CSS_FRAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^\s*(margin|padding|font[A-Za-z]*|opacity|display|color|width|height|background)\s*:",
    )
    .expect("CSS_FRAG")
});

const BOILERPLATE: &[&str] = &[
    "was this page helpful",
    "edit this page",
    "on this page",
    "copy to clipboard",
    "table of contents",
    "skip to content",
];

/// Independent content extraction: returns (line_no, normalized_text) for every
/// substantive source line. KEEPS code lines, table cells, list items, and prose
/// (incl. text inside MDX components); STRIPS tag-only lines, markdown markers,
/// CSS fragments, and known nav boilerplate. Deliberately more inclusive than
/// `crate::mdx::clean_mdx` so it catches the pipeline over-stripping.
pub fn content_units(source: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut in_fence = false;
    for (i, raw) in source.lines().enumerate() {
        let line = raw.trim();
        if line.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            if line.len() >= 3 {
                out.push((i + 1, normalize(line)));
            }
            continue;
        }
        if line.is_empty() || TAG_ONLY.is_match(line) || CSS_FRAG.is_match(line) {
            continue;
        }
        let is_heading = line.starts_with('#');
        let stripped = LEAD_MARKER.replace(line, "").to_string();
        let text = if stripped.starts_with('|') {
            if stripped.chars().all(|c| "|-: ".contains(c)) {
                continue;
            }
            stripped.trim_matches('|').replace('|', " ")
        } else {
            stripped
        };
        let norm = normalize(&text);
        if !is_heading && norm.len() < MIN_LINE_CHARS {
            continue;
        }
        let low = norm.to_lowercase();
        if BOILERPLATE.iter().any(|b| low.contains(b)) {
            continue;
        }
        if tokens(&norm).is_empty() {
            continue;
        }
        out.push((i + 1, norm));
    }
    out
}

fn normalize(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct LedgerEntry {
    pub line: usize,
    pub text: String,
    pub found: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PageCoverage {
    pub page: String,
    pub total: usize,
    pub found: usize,
    pub ledger: Vec<LedgerEntry>,
}

impl PageCoverage {
    pub fn ratio(&self) -> f64 {
        if self.total == 0 {
            1.0
        } else {
            self.found as f64 / self.total as f64
        }
    }
    pub fn missing(&self) -> impl Iterator<Item = &LedgerEntry> {
        self.ledger.iter().filter(|e| e.found.is_none())
    }
}

/// A record's identity = its URL, which already encodes `page#anchor` (built by
/// `build_url`). This is both the dedup/collision key and the canonical link shown
/// in the ledger.
fn record_key(r: &DocRecord) -> String {
    r.url.clone()
}

/// Audit one source page against the records it produced.
pub fn audit_page(page: &str, source: &str, records: &[DocRecord]) -> PageCoverage {
    let units = content_units(source);
    // A record's searchable content is its heading (title) + body — a source
    // heading line is captured as the record title, not in md_text.
    let recs: Vec<(String, std::collections::HashSet<String>, String)> = records
        .iter()
        .map(|r| {
            let combined = format!("{}\n{}", r.title, r.md_text);
            (
                record_key(r),
                tokens(&combined).into_iter().collect(),
                combined.to_lowercase(),
            )
        })
        .collect();

    let mut ledger = Vec::with_capacity(units.len());
    let mut found = 0usize;
    for (line, text) in units {
        let needle = text.to_lowercase();
        let toks = tokens(&text);
        let mut hit: Option<String> = None;
        for (key, set, body) in &recs {
            let substring = !needle.is_empty() && body.contains(&needle);
            let token_cov = if toks.is_empty() {
                0.0
            } else {
                toks.iter().filter(|t| set.contains(*t)).count() as f64 / toks.len() as f64
            };
            if substring || token_cov >= UNIT_MATCH {
                hit = Some(key.clone());
                break;
            }
        }
        if hit.is_some() {
            found += 1;
        }
        ledger.push(LedgerEntry {
            line,
            text,
            found: hit,
        });
    }
    PageCoverage {
        page: page.to_string(),
        total: ledger.len(),
        found,
        ledger,
    }
}

/// Find which record (by URL) contains `line`, normalized. None if not captured.
pub fn locate_line<'a>(line: &str, records: &'a [DocRecord]) -> Option<&'a DocRecord> {
    let needle = normalize(line).to_lowercase();
    if needle.is_empty() {
        return None;
    }
    records.iter().find(|r| {
        let hay = format!("{}\n{}", r.title, r.md_text).to_lowercase();
        hay.contains(&needle)
    })
}

/// Records sharing a key (URL) with DIFFERING bodies = content-loss collision.
pub fn check_collisions(records: &[DocRecord]) -> Vec<String> {
    let mut by_key: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for r in records {
        by_key.entry(record_key(r)).or_default().push(&r.md_text);
    }
    by_key
        .into_iter()
        .filter(|(_, bodies)| bodies.len() > 1 && bodies.iter().any(|b| *b != bodies[0]))
        .map(|(k, bodies)| format!("collision {k} ({} differing records)", bodies.len()))
        .collect()
}

/// Invariant 1: no bodyless records.
pub fn check_bodies(records: &[DocRecord]) -> Vec<String> {
    records
        .iter()
        .filter(|r| r.md_text.trim().chars().count() < crate::common::MIN_RECORD_CHARS)
        .map(|r| {
            format!(
                "bodyless {} ({} chars)",
                record_key(r),
                r.md_text.trim().chars().count()
            )
        })
        .collect()
}

/// No record may exceed MAX_RECORD_CHARS — the chunker must split everything.
/// A hit means a chunking regression; the gate refuses it.
pub fn check_oversized(records: &[DocRecord]) -> Vec<String> {
    records
        .iter()
        .filter(|r| r.md_text.len() > crate::common::MAX_RECORD_CHARS)
        .map(|r| format!("oversized {} ({} chars)", record_key(r), r.md_text.len()))
        .collect()
}

/// Malformed URLs (not http(s), or no path component).
pub fn check_url_form(records: &[DocRecord]) -> Vec<String> {
    records
        .iter()
        .filter(|r| {
            let u = &r.url;
            let scheme_ok = u.starts_with("http://") || u.starts_with("https://");
            let has_path = u
                .split("//")
                .nth(1)
                .map(|rest| rest.contains('/'))
                .unwrap_or(false);
            !scheme_ok || !has_path
        })
        .map(|r| format!("bad-url {}", r.url))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[derive(Debug, Default, serde::Serialize)]
pub struct IngestAudit {
    pub pages: Vec<PageCoverage>,
    pub collisions: Vec<String>,
    pub body_issues: Vec<String>,
    pub oversized: Vec<String>,
    pub url_issues: Vec<String>,
    /// URLs that failed to fetch (url-ingest). Folded into the coverage floor so a run
    /// where many pages 404 can't pass on its surviving pages alone.
    pub fetch_failures: usize,
}

impl IngestAudit {
    pub fn overall_ratio(&self) -> f64 {
        let total: usize = self.pages.iter().map(|p| p.total).sum();
        let found: usize = self.pages.iter().map(|p| p.found).sum();
        // A failed fetch contributed none of its content. Weight each as an average
        // page of fully-missed units, so a run that loses many pages can't pass the
        // floor on its survivors. A lone dead link in a large set barely moves the ratio.
        let avg = if self.pages.is_empty() {
            1
        } else {
            (total / self.pages.len()).max(1)
        };
        let denom = total + self.fetch_failures * avg;
        if denom == 0 {
            1.0
        } else {
            found as f64 / denom as f64
        }
    }

    /// Run the corpus spot-checks over all records (call once after ingest).
    pub fn run_spot_checks(&mut self, records: &[DocRecord]) {
        self.collisions = check_collisions(records);
        self.body_issues = check_bodies(records);
        self.oversized = check_oversized(records);
        self.url_issues = check_url_form(records);
    }

    /// Pass iff coverage >= min AND no collisions AND no bodyless AND no oversized records.
    pub fn passed(&self, min_coverage: f64) -> bool {
        self.overall_ratio() >= min_coverage
            && self.collisions.is_empty()
            && self.body_issues.is_empty()
            && self.oversized.is_empty()
    }

    pub fn summary(&self) -> String {
        let pct = self.overall_ratio() * 100.0;
        let worst: Vec<String> = self
            .pages
            .iter()
            .filter(|p| p.ratio() < WARN_COVERAGE)
            .map(|p| {
                format!(
                    "  {} {:.0}% ({} missing)",
                    p.page,
                    p.ratio() * 100.0,
                    p.total - p.found
                )
            })
            .collect();
        let mut s = format!(
            "coverage {pct:.1}% | collisions {} | bodyless {} | oversized {} | bad-urls {} | fetch-failures {}",
            self.collisions.len(),
            self.body_issues.len(),
            self.oversized.len(),
            self.url_issues.len(),
            self.fetch_failures
        );
        if !worst.is_empty() {
            s.push_str(&format!(
                "\nbelow {:.0}%:\n{}",
                WARN_COVERAGE * 100.0,
                worst.join("\n")
            ));
        }
        for c in self
            .collisions
            .iter()
            .chain(&self.body_issues)
            .chain(&self.oversized)
            .take(10)
        {
            s.push_str(&format!("\n  FAIL {c}"));
        }
        s
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(title: &str, anchor: &str, url: &str, body: &str) -> DocRecord {
        DocRecord {
            title: title.into(),
            anchor: Some(anchor.into()),
            heading_level: 2,
            md_text: body.into(),
            url: url.into(),
            page: "docs/p".into(),
            source_site: "s".into(),
            category: None,
        }
    }

    #[test]
    fn tokens_are_lowercase_alnum_min3() {
        assert_eq!(tokens("Install the SDK v2!"), vec!["install", "the", "sdk"]);
    }

    #[test]
    fn full_coverage_maps_every_line_to_a_record() {
        let src = "# Intro\n\nThe quick brown fox jumps over the lazy dog today.\n";
        let records = vec![rec(
            "Intro",
            "intro",
            "https://x/p#intro",
            "Intro\n\nThe quick brown fox jumps over the lazy dog today.",
        )];
        let cov = audit_page("p", src, &records);
        assert!(cov.ratio() > 0.99, "ratio {}", cov.ratio());
        assert!(cov.ledger.iter().all(|e| e.found.is_some()));
        assert_eq!(cov.ledger[0].found.as_deref(), Some("https://x/p#intro"));
    }

    #[test]
    fn dropped_prose_lowers_ratio_and_names_the_line() {
        let src = "# Intro\n\nThe quick brown fox jumps over the lazy dog.\n\nSpecial reticulation of splines occurs here daily.\n";
        let records = vec![rec(
            "Intro",
            "intro",
            "https://x/p#intro",
            "Intro\n\nThe quick brown fox jumps over the lazy dog.",
        )];
        let cov = audit_page("p", src, &records);
        assert!(cov.ratio() < 0.8, "ratio {}", cov.ratio());
        let missing: Vec<&str> = cov.missing().map(|e| e.text.as_str()).collect();
        assert!(missing
            .iter()
            .any(|m| m.contains("reticulation of splines")));
    }

    #[test]
    fn collision_detects_same_key_differing_bodies() {
        let a = rec(
            "Get started",
            "get-started",
            "https://x/docs/overview#get-started",
            "Choose your environment, full-featured CLI.",
        );
        let b = rec(
            "Get started",
            "get-started",
            "https://x/docs/overview#get-started",
            "Install the SDK, npm install agent-sdk.",
        );
        assert_eq!(check_collisions(&[a, b]).len(), 1);
    }

    #[test]
    fn collision_ignores_identical_dupes() {
        let a = rec("T", "t", "https://x/p#t", "same body text here for both");
        let b = rec("T", "t", "https://x/p#t", "same body text here for both");
        assert!(check_collisions(&[a, b]).is_empty());
    }

    #[test]
    fn bodyless_and_badurl_flagged() {
        let short = rec("T", "t", "https://x/p#t", "tiny");
        assert_eq!(check_bodies(&[short]).len(), 1);
        let bad = rec(
            "T",
            "t",
            "/docs/overview",
            "a sufficiently long body to pass the body check easily",
        );
        assert_eq!(check_url_form(&[bad]).len(), 1);
    }

    #[test]
    fn locate_line_finds_or_reports_missing() {
        let recs = vec![rec(
            "T",
            "t",
            "https://x/p#t",
            "The full-featured CLI for the terminal.",
        )];
        assert_eq!(
            locate_line("full-featured CLI", &recs).map(|r| r.url.as_str()),
            Some("https://x/p#t")
        );
        assert!(locate_line("nonexistent phrase zzz", &recs).is_none());
    }

    #[test]
    fn oversized_records_are_flagged_and_fail_the_gate() {
        let big = "x".repeat(crate::common::MAX_RECORD_CHARS + 1);
        let recs = vec![rec("T", "t", "https://x/p#t", &big)];
        assert_eq!(check_oversized(&recs).len(), 1, "a >MAX record is flagged");
        let ok = vec![rec(
            "T",
            "t",
            "https://x/p#t",
            "a normal body well under the cap",
        )];
        assert!(check_oversized(&ok).is_empty());
        let mut a = IngestAudit::default();
        a.oversized.push("oversized x".into());
        assert!(!a.passed(0.0), "any oversized record fails the gate");
    }

    #[test]
    fn audit_pass_fail_logic() {
        let mut a = IngestAudit {
            pages: vec![PageCoverage {
                page: "p".into(),
                total: 100,
                found: 90,
                ledger: vec![],
            }],
            ..Default::default()
        };
        assert!(a.passed(0.70), "90% with no issues passes 70 floor");
        assert!(!a.passed(0.95), "90% fails 95 floor");
        a.body_issues.push("bodyless x".into());
        assert!(
            !a.passed(0.70),
            "any bodyless record fails regardless of coverage"
        );
        assert!(a.summary().contains("coverage 90.0%"));
    }

    #[test]
    fn fetch_failures_drag_coverage_below_floor() {
        // Ten pages fully covered (avg 10 units each) -> 100% on survivors.
        let pages: Vec<PageCoverage> = (0..10)
            .map(|i| PageCoverage {
                page: format!("p{i}"),
                total: 10,
                found: 10,
                ledger: vec![],
            })
            .collect();
        let mut a = IngestAudit {
            pages: pages.clone(),
            ..Default::default()
        };
        assert!(a.passed(0.70), "all-covered survivors pass on their own");
        // A single dead link barely moves it.
        a.fetch_failures = 1;
        assert!(a.passed(0.70), "one failure in eleven still passes");
        // Half the URLs failing must fail the floor, not pass on survivors.
        a.fetch_failures = 10;
        assert!(
            !a.passed(0.70),
            "10 failures vs 10 pages drags coverage to ~50%"
        );
        assert!(a.summary().contains("fetch-failures 10"));
    }

    #[test]
    fn extractor_keeps_content_strips_markup() {
        let src = r#"# Heading One
<Tabs>
  <Tab title="Terminal">
    The full-featured CLI for working with Claude Code.

    ```bash
    curl -fsSL https://claude.ai/install.sh | bash
    ```
  </Tab>
</Tabs>

| Col A | Col B |
| ----- | ----- |
| run a recurring scheduled task | see Routines |

margin: 0 auto;
"#;
        let units: Vec<String> = content_units(src).into_iter().map(|(_, t)| t).collect();
        let joined = units.join("\n");
        assert!(
            joined.contains("Heading One"),
            "headings kept (marker stripped)"
        );
        assert!(joined.contains("full-featured CLI"), "tab prose kept");
        assert!(
            joined.contains("curl -fsSL https://claude.ai/install.sh"),
            "code kept"
        );
        assert!(
            joined.contains("recurring scheduled task"),
            "table cell kept"
        );
        assert!(!joined.contains("<Tab"), "tag-only lines stripped");
        assert!(
            !units.iter().any(|u| u.starts_with("margin")),
            "css fragment stripped"
        );
        assert!(
            !units.iter().any(|u| u.contains("---")),
            "table separator stripped"
        );
    }
}
