use rusqlite::{params, Connection};

#[derive(Debug, Clone, serde::Serialize)]
pub struct Def {
    pub repo: String,
    pub path: String,
    pub lang: String,
    pub line: i64,
    pub end_line: i64,
    pub kind: String,
}
#[derive(schemars::JsonSchema, Debug, Clone, serde::Serialize)]
pub struct Ref {
    pub repo: String,
    pub path: String,
    pub line: i64,
    pub col: i64,
    /// The ref's 1-based source line, read from `root/path` only when `context` is
    /// requested; `None` when context is off or the file/line can't be resolved.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "String")]
    pub text: Option<String>,
}
#[derive(schemars::JsonSchema, Debug, Clone, serde::Serialize)]
#[schemars(deny_unknown_fields)]
pub struct SearchHit {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "String")]
    pub body: Option<String>,
    #[serde(flatten)]
    pub handle: crate::records::Handle,
    pub repo: String,
    pub path: String,
    pub lang: String,
    pub signature: String,
    pub url: String,
    /// Match-centered excerpt (~`EXCERPT_CHARS`); a preview, not necessarily the whole record.
    pub snippet: String,
    /// True when the record's body is longer than `snippet` — call `retrieve` for the rest.
    pub truncated: bool,
    /// The exact call to fetch this record's FULL body, when the `url` is a recognized
    /// handle; empty when it isn't (the typed `url` + `get` tool is still the contract).
    /// Never synthesized from a url carrying quote/paren/newline characters, so an
    /// indexed (untrusted) url can't forge a different-looking call.
    pub retrieve: String,
}

/// A url safe to embed inside a `get("…")` literal we hand back to an agent: an
/// `https?://` doc url or a `path#Lstart-Lend` code handle, with none of the
/// characters that could break out of the string or append another call.
fn safe_retrieve_handle(url: &str) -> bool {
    if url.is_empty() {
        return false;
    }
    let shaped = url.starts_with("http://")
        || url.starts_with("https://")
        || (url.contains("#L") && url.split('#').next().is_some_and(|p| !p.is_empty()));
    shaped
        && !url
            .chars()
            .any(|c| matches!(c, '"' | '(' | ')' | '`' | '\\' | ';' | '\n' | '\r'))
}

/// Search excerpt size — big enough to one-shot most signatures/sections, while `get`
/// stays uncapped for the full body.
const EXCERPT_CHARS: usize = 2000;

fn floor_boundary(s: &str, i: usize) -> usize {
    let mut i = i.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}
fn ceil_boundary(s: &str, i: usize) -> usize {
    let mut i = i.min(s.len());
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

/// A match-centered excerpt of `body` (≤ `EXCERPT_CHARS`) plus whether it was truncated.
/// Centers ~150 chars before the earliest query-term hit so a signature/section that
/// starts at the match is captured; `…` marks elided ends.
fn excerpt(body: &str, query: &str, max: usize) -> (String, bool) {
    if body.len() <= max {
        return (body.to_string(), false);
    }
    let lower = body.to_lowercase();
    let mut at: Option<usize> = None;
    for tok in query.split_whitespace() {
        let t: String = tok
            .chars()
            .filter(|c| c.is_alphanumeric() || *c == '_')
            .collect::<String>()
            .to_lowercase();
        if t.len() < 2 {
            continue;
        }
        if let Some(p) = lower.find(&t) {
            at = Some(at.map_or(p, |b| b.min(p)));
        }
    }
    let center = at.unwrap_or(0);
    let start = floor_boundary(body, center.saturating_sub(150));
    let end = ceil_boundary(body, start + max);
    let (lead, tail) = (start > 0, end < body.len());
    let mut s = String::with_capacity(end - start + 2);
    if lead {
        s.push('…');
    }
    s.push_str(&body[start..end]);
    if tail {
        s.push('…');
    }
    (s, lead || tail)
}
#[derive(schemars::JsonSchema, Debug, Clone, serde::Serialize)]
#[schemars(deny_unknown_fields)]
pub struct FullRecord<H = crate::records::Handle> {
    #[serde(flatten)]
    pub handle: H,
    pub repo: String,
    pub path: String,
    pub lang: String,
    pub signature: String,
    pub url: String,
    pub body: String,
}

/// Fetch the COMPLETE body of a record by its exact URL — the whole doc section or
/// symbol, not a snippet. The retrieval half of search: find the URL via `search`,
/// then pull the full text here so callers never have to leave dq for the real page.
pub fn get(conn: &Connection, url: &str) -> rusqlite::Result<Vec<FullRecord>> {
    get_with(conn, url, handle)
}

/// Read-only deployments never register locators, so skip hashing full bodies.
pub(crate) fn get_with<H>(
    conn: &Connection,
    url: &str,
    make_handle: impl Fn(&rusqlite::Row, &str) -> rusqlite::Result<H>,
) -> rusqlite::Result<Vec<FullRecord<H>>> {
    let mut stmt = conn.prepare_cached(
        "SELECT repo, path, lang, signature, url, body, kind FROM symbols WHERE url = ? LIMIT 20",
    )?;
    let rows = stmt.query_map(params![url], |r| {
        let body: String = r.get(5)?;
        Ok(FullRecord {
            handle: make_handle(r, &body)?,
            repo: r.get(0)?,
            path: r.get(1)?,
            lang: r.get(2)?,
            signature: r.get(3)?,
            url: r.get(4)?,
            body,
        })
    })?;
    rows.collect()
}

#[derive(schemars::JsonSchema, Debug, Clone, serde::Serialize)]
#[schemars(deny_unknown_fields)]
pub struct RepoInfo {
    pub repo: String,
    #[serde(rename = "symbols")]
    pub symbol_count: i64,
}

#[derive(schemars::JsonSchema, Debug, Clone, serde::Serialize)]
#[schemars(deny_unknown_fields)]
pub struct SchemaObject {
    #[serde(rename = "type")]
    #[schemars(extend("enum" = ["table", "view"]))]
    pub kind: String,
    pub name: String,
    pub columns: Vec<String>,
}

pub fn schema(conn: &Connection) -> rusqlite::Result<Vec<SchemaObject>> {
    let mut stmt = conn.prepare(
        "SELECT type, name FROM sqlite_master \
         WHERE type IN ('table','view') \
         AND name NOT LIKE 'sqlite_%' \
         AND name NOT LIKE 'symbols_fts%' \
         ORDER BY type DESC, name",
    )?;
    let pairs: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .filter_map(Result::ok)
        .collect();

    let mut objs = Vec::with_capacity(pairs.len());
    for (ty, name) in pairs {
        let sql = format!(
            "SELECT name FROM pragma_table_info('{}')",
            name.replace('\'', "''")
        );
        let columns: Vec<String> = match conn.prepare(&sql) {
            Ok(mut s) => match s.query_map([], |r| r.get::<_, String>(0)) {
                Ok(rs) => rs.filter_map(Result::ok).collect(),
                Err(_) => Vec::new(),
            },
            Err(_) => Vec::new(),
        };
        objs.push(SchemaObject {
            kind: ty,
            name,
            columns,
        });
    }
    Ok(objs)
}

pub fn def(conn: &Connection, name: &str) -> rusqlite::Result<Vec<Def>> {
    let mut stmt = conn.prepare("SELECT repo, path, lang, line, end_line, kind FROM defs WHERE name = ?1 ORDER BY repo, path, line")?;
    let rows = stmt.query_map(params![name], |r| {
        Ok(Def {
            repo: r.get(0)?,
            path: r.get(1)?,
            lang: r.get(2)?,
            line: r.get(3)?,
            end_line: r.get(4)?,
            kind: r.get(5)?,
        })
    })?;
    rows.collect()
}

pub fn refs(
    conn: &Connection,
    name: &str,
    site: Option<&str>,
    context: bool,
) -> rusqlite::Result<Vec<Ref>> {
    refs_page(conn, name, site, context, None).map(|(rows, _)| rows)
}

/// Fetch one extra row to report truncation before loading source lines.
pub fn refs_page(
    conn: &Connection,
    name: &str,
    site: Option<&str>,
    context: bool,
    limit: Option<std::num::NonZeroU32>,
) -> rusqlite::Result<(Vec<Ref>, bool)> {
    let fetch = limit.map_or(-1, |n| i64::from(n.get()) + 1);
    let map = |r: &rusqlite::Row| -> rusqlite::Result<Ref> {
        Ok(Ref {
            repo: r.get(0)?,
            path: r.get(1)?,
            line: r.get(2)?,
            col: r.get(3)?,
            text: None,
        })
    };
    let mut refs: Vec<Ref> = match site {
        Some(s) => {
            let mut stmt = conn.prepare("SELECT repo, path, line, col FROM refs WHERE name = ?1 AND repo = ?2 ORDER BY path, line, col LIMIT ?3")?;
            let rows = stmt.query_map(params![name, s, fetch], map)?;
            rows.collect::<rusqlite::Result<Vec<Ref>>>()?
        }
        None => {
            let mut stmt = conn.prepare(
                "SELECT repo, path, line, col FROM refs WHERE name = ?1 ORDER BY repo, path, line, col LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![name, fetch], map)?;
            rows.collect::<rusqlite::Result<Vec<Ref>>>()?
        }
    };
    let truncated = limit.is_some_and(|n| refs.len() > n.get() as usize);
    if truncated {
        refs.pop();
    }
    if context {
        attach_ref_context(conn, &mut refs);
    }
    Ok((refs, truncated))
}

/// Read each ref's 1-based source line from `root/path` and set `Ref::text`.
/// Repo roots are cached per repo and file contents per (root,path), so multiple
/// refs in the same file read it once. Any failure (unknown repo, missing file,
/// line out of range) leaves `text=None` — never panics.
fn attach_ref_context(conn: &Connection, refs: &mut [Ref]) {
    use std::collections::HashMap;
    let mut roots: HashMap<String, Option<String>> = HashMap::new();
    let mut files: HashMap<String, Option<Vec<String>>> = HashMap::new();
    for r in refs.iter_mut() {
        let root = roots.entry(r.repo.clone()).or_insert_with(|| {
            conn.query_row(
                "SELECT root FROM repos WHERE repo = ?1",
                params![r.repo],
                |row| row.get::<_, String>(0),
            )
            .ok()
        });
        let Some(root) = root else { continue };
        let abs = format!("{root}/{}", r.path);
        let lines = files.entry(abs.clone()).or_insert_with(|| {
            // Containment: only read the file if it canonicalizes under the repo root,
            // so a `..` in an indexed path can't pull an out-of-tree file into context.
            let within = match (
                std::path::Path::new(root).canonicalize(),
                std::path::Path::new(&abs).canonicalize(),
            ) {
                (Ok(root_c), Ok(abs_c)) => abs_c.starts_with(&root_c),
                _ => false,
            };
            if !within {
                return None;
            }
            std::fs::read_to_string(&abs)
                .ok()
                .map(|c| c.lines().map(str::to_string).collect())
        });
        let Some(lines) = lines else { continue };
        if r.line >= 1 {
            if let Some(line) = lines.get((r.line - 1) as usize) {
                r.text = Some(line.clone());
            }
        }
    }
}

pub fn manifest(conn: &Connection) -> rusqlite::Result<Vec<RepoInfo>> {
    let mut stmt =
        conn.prepare("SELECT repo, symbol_count FROM repos ORDER BY symbol_count DESC, repo")?;
    let rows = stmt.query_map([], |r| {
        Ok(RepoInfo {
            repo: r.get(0)?,
            symbol_count: r.get(1)?,
        })
    })?;
    rows.collect()
}

#[derive(schemars::JsonSchema, Debug, serde::Serialize, serde::Deserialize, Default)]
pub struct Freshness {
    pub status: String,
    pub verified_at: Option<i64>,
    pub stale_after_seconds: Option<i64>,
    pub applied_seq: Option<i64>,
    #[serde(flatten)]
    details: serde_json::Map<String, serde_json::Value>,
}

#[derive(schemars::JsonSchema, Debug, serde::Serialize)]
#[schemars(deny_unknown_fields)]
pub struct SourceInfo {
    pub repo: String,
    #[serde(rename = "symbols")]
    pub symbol_count: i64,
    pub kind: String,
    pub indexed_at: i64,
    pub freshness: Option<Freshness>,
}

const SOURCE_QUERY: &str = "SELECT name, record_count, kind, indexed_at,
    json_extract(meta, '$.dq_freshness'), json_extract(meta, '$.dq_sync.seq')
    FROM sources";

fn source_info(row: &rusqlite::Row) -> rusqlite::Result<SourceInfo> {
    let raw: Option<String> = row.get(4)?;
    let seq: Option<i64> = row.get(5)?;
    let freshness = if raw.is_some() || seq.is_some() {
        let mut f: Freshness = raw
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_else(|| Freshness {
                status: if raw.is_some() {
                    "unknown"
                } else {
                    "never_checked"
                }
                .into(),
                ..Default::default()
            });
        f.applied_seq = seq;
        // An idle or failed scheduler cannot keep reporting "current" forever.
        if f.status == "current" {
            f.status = match (f.verified_at, f.stale_after_seconds) {
                (None, _) => "never_checked",
                (Some(at), Some(ttl)) if now_secs().saturating_sub(at) >= ttl => "stale",
                _ => "current",
            }
            .into();
        }
        Some(f)
    } else {
        None
    };
    Ok(SourceInfo {
        repo: row.get(0)?,
        symbol_count: row.get(1)?,
        kind: row.get(2)?,
        indexed_at: row.get(3)?,
        freshness,
    })
}

/// Report upstream verification independently of the local index timestamp.
pub fn sources(conn: &Connection, kind: Option<&str>) -> rusqlite::Result<Vec<SourceInfo>> {
    let mut stmt = conn.prepare(&format!(
        "{SOURCE_QUERY} WHERE ?1 IS NULL OR kind=?1 ORDER BY record_count DESC, name"
    ))?;
    let rows = stmt.query_map([kind], source_info)?;
    rows.collect()
}

pub fn repo_roots(conn: &Connection) -> rusqlite::Result<Vec<(String, String)>> {
    let mut stmt = conn.prepare("SELECT repo, root FROM repos ORDER BY repo")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    rows.collect()
}

/// Turn a free-text query into a safe FTS5 MATCH expression: each whitespace
/// token becomes a quoted phrase (AND-ed), so FTS operators/metacharacters in
/// user input can't error or change semantics. Empty input → empty string.
fn fts_query(q: &str) -> String {
    q.split_whitespace()
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Like `fts_query` but OR-joins the tokens — a recall fallback when the strict
/// AND match returns nothing. Empty input → empty string.
fn fts_query_or(q: &str) -> String {
    q.split_whitespace()
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" OR ")
}

#[derive(Clone, Copy)]
pub(crate) enum Output {
    Preview,
    Full { max_chars: usize },
    Scan,
}

#[derive(Clone, Copy)]
pub(crate) struct Window {
    pub limit: usize,
    pub offset: usize,
    pub output: Output,
}

#[cfg(test)]
fn search(
    conn: &Connection,
    query: &str,
    site: Option<&str>,
    kind: Option<&str>,
    category: Option<&str>,
    limit: usize,
    offset: usize,
) -> rusqlite::Result<(Vec<SearchHit>, i64)> {
    lexical_window(
        conn,
        query,
        site,
        kind,
        category,
        Window {
            limit: limit.clamp(1, 50),
            offset,
            output: Output::Preview,
        },
    )
}

fn lexical_window(
    conn: &Connection,
    query: &str,
    site: Option<&str>,
    kind: Option<&str>,
    category: Option<&str>,
    window: Window,
) -> rusqlite::Result<(Vec<SearchHit>, i64)> {
    if matches!(window.output, Output::Scan) {
        // A scan only consumes the first hit. An empty first page means AND missed.
        let expr = fts_query(query);
        if expr.is_empty() {
            return Ok((Vec::new(), 0));
        }
        let run = |expr: &str| run_fts(conn, expr, 0, query, site, kind, category, window);
        let first = run(&expr)?;
        if first.0.is_empty() {
            let fallback = fts_query_or(query);
            if fallback != expr {
                return run(&fallback);
            }
        }
        return Ok(first);
    }
    match match_expr(conn, query, site, kind, category)? {
        Some((expr, total)) => run_fts(conn, &expr, total, query, site, kind, category, window),
        None => Ok((Vec::new(), 0)),
    }
}

/// The FTS expression a query searches with and its total: the AND of its tokens, or
/// their OR when the AND matches nothing. `None` when neither matches.
fn match_expr(
    conn: &Connection,
    query: &str,
    site: Option<&str>,
    kind: Option<&str>,
    category: Option<&str>,
) -> rusqlite::Result<Option<(String, i64)>> {
    let and_expr = fts_query(query);
    if and_expr.is_empty() {
        return Ok(None);
    }
    // Decide the result-set expr by AND's TOTAL, not by an empty page: paging past
    // AND's end must return AND's tail/total, never fall through to the OR fallback.
    // The chosen expr's total is returned so the count isn't run twice.
    let and_total = count_fts(conn, &and_expr, site, kind, category)?;
    if and_total > 0 {
        return Ok(Some((and_expr, and_total)));
    }
    let or_expr = fts_query_or(query);
    if or_expr == and_expr {
        // Single-token: AND == OR, AND total is 0, so the set is genuinely empty.
        return Ok(None);
    }
    let or_total = count_fts(conn, &or_expr, site, kind, category)?;
    Ok((or_total > 0).then_some((or_expr, or_total)))
}

/// How `search_with` ranks.
#[derive(schemars::JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[schemars(rename_all = "lowercase")]
pub enum SearchMode {
    /// BM25 only.
    Lexical,
    /// BM25 and doc-vector KNN, fused by reciprocal rank.
    Hybrid,
    /// Doc-vector KNN only.
    Vector,
}

impl SearchMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lexical => "lexical",
            Self::Hybrid => "hybrid",
            Self::Vector => "vector",
        }
    }
}

impl std::str::FromStr for SearchMode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "lexical" => Ok(Self::Lexical),
            "hybrid" => Ok(Self::Hybrid),
            "vector" => Ok(Self::Vector),
            other => Err(format!(
                "unknown search mode '{other}' (lexical|hybrid|vector)"
            )),
        }
    }
}

/// Reciprocal-rank-fusion constant: the standard 60, which damps the head of each
/// list so one ranker's first hit can't outvote agreement lower down.
const RRF_K: f64 = 60.0;
/// BM25's vote relative to the vector side's. Above 1 so an exact name or identifier
/// match keeps its place; on `eval/search_eval.json` weights of 1.5 to 2 beat equal
/// weighting at every pool size tried, and 2 is the more conservative choice.
const LEXICAL_WEIGHT: f64 = 2.0;
/// Candidates taken from each ranker before fusion (more when paging deeper).
const POOL: usize = 50;

/// Whether a search with these filters has a vector side at all: vectors cover doc
/// records only, so a code-scoped search never does.
pub(crate) fn wants_vectors(mode: SearchMode, kind: Option<&str>) -> bool {
    mode != SearchMode::Lexical && kind != Some("code")
}

/// Search in `mode`. `query_vec` is the query's embedding; without one (no model, or no
/// vectors stored) every mode degrades to lexical, so a caller can always pass the mode
/// it wants. Hybrid `total` is the larger of the lexical match count and the fused
/// candidate count; vector `total` counts distinct eligible documents.
#[allow(clippy::too_many_arguments)]
fn search_with(
    conn: &Connection,
    query: &str,
    query_vec: Option<&[f32]>,
    mode: SearchMode,
    site: Option<&str>,
    kind: Option<&str>,
    category: Option<&str>,
    limit: usize,
    offset: usize,
) -> rusqlite::Result<(Vec<SearchHit>, i64)> {
    search_window(
        conn,
        Retrieval {
            hierarchical: false,
            query,
            query_vec,
            mode,
            site,
            kind,
            category,
        },
        Window {
            limit: limit.clamp(1, 50),
            offset,
            output: Output::Preview,
        },
        false,
    )
}

mod hierarchy;
pub(crate) mod pydantic;
pub use pydantic::{Branch, Neighborhood, Passage, Report};
mod ranked;
pub(crate) use ranked::Retrieval;

fn search_window(
    conn: &Connection,
    request: Retrieval<'_>,
    window: Window,
    rerank_docs: bool,
) -> rusqlite::Result<(Vec<SearchHit>, i64)> {
    if request.hierarchical {
        return hierarchy::search(conn, request, window);
    }
    let Retrieval {
        query,
        query_vec,
        mode,
        site,
        kind,
        category,
        ..
    } = request;
    let qv = match query_vec {
        Some(v) if wants_vectors(mode, kind) && !query.trim().is_empty() => v,
        _ => return lexical_window(conn, query, site, kind, category, window),
    };
    let Window {
        offset,
        limit,
        output,
    } = window;
    if mode == SearchMode::Vector {
        let (page, total) = vector_page(conn, qv, site, category, offset, limit)?;
        return Ok((hits_by_ids(conn, &page, query, output)?, total));
    }

    let pool = POOL.max(offset.saturating_add(limit));
    let dense = vector_ids(conn, qv, site, kind, category, pool)?;
    // Keep explicit reranking on its original candidate set. In particular,
    // never apply documentation priors to a general code search.
    let docs = kind == Some("doc") || (kind.is_none() && site == Some("pydantic"));
    let (fused, lex_total) = if docs && !rerank_docs && hierarchy::is_question(query) {
        let focused = hierarchy::keywords(query);
        let expr = fts_query_or(&focused);
        let total = count_fts(conn, &expr, site, kind, category)?;
        let lexical = lexical_ids(conn, &expr, site, kind, category, pool)?;
        (
            hierarchy::rank_question(&focused, site, &lexical, &dense),
            total,
        )
    } else {
        let (lexical, total) = match match_expr(conn, query, site, kind, category)? {
            Some((expr, total)) => (lexical_ids(conn, &expr, site, kind, category, pool)?, total),
            None => (Vec::new(), 0),
        };
        (rrf(&[(LEXICAL_WEIGHT, &lexical), (1.0, &dense)]), total)
    };
    let total = (fused.len() as i64).max(lex_total);
    let page: Vec<i64> = fused
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|c| c.id)
        .collect();
    Ok((hits_by_ids(conn, &page, query, output)?, total))
}

/// A ranked search candidate: its row and the url it fuses on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Candidate {
    id: i64,
    url: String,
}

impl Candidate {
    /// What fusion treats as one document: its url, so a page stored twice (doc sets
    /// that overlap) gathers both rankers' votes. Rows without a url fuse on their id.
    fn key(&self) -> String {
        if self.url.is_empty() {
            format!("#{}", self.id)
        } else {
            self.url.clone()
        }
    }
}

/// The top `n` BM25 matches for `expr`, best first.
fn lexical_ids(
    conn: &Connection,
    expr: &str,
    site: Option<&str>,
    kind: Option<&str>,
    category: Option<&str>,
    n: usize,
) -> rusqlite::Result<Vec<Candidate>> {
    let mut sql = String::from(
        "SELECT s.id, CASE WHEN s.kind='code' THEN '' ELSE s.url END FROM symbols_fts CROSS JOIN symbols s ON s.id = symbols_fts.rowid \
         WHERE symbols_fts MATCH ?",
    );
    let mut binds: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(expr.to_string())];
    push_filters(&mut sql, &mut binds, site, kind, category);
    sql.push_str(" ORDER BY bm25(symbols_fts, 10.0, 1.0), s.id LIMIT ?");
    binds.push(Box::new(n as i64));
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(
        rusqlite::params_from_iter(binds.iter().map(|b| b.as_ref())),
        |r| {
            Ok(Candidate {
                id: r.get(0)?,
                url: r.get(1)?,
            })
        },
    )?;
    rows.collect()
}

fn nearest(
    conn: &Connection,
    blob: &[u8],
    site: Option<&str>,
    category: Option<&str>,
    k: usize,
) -> rusqlite::Result<Vec<(i64, f64)>> {
    // The union of the per-partition top k contains the global top k.
    // Avoid materializing the row IDs of the entire documentation collection.
    if site == Some("pydantic_all") && category.is_none() {
        let mut hits = Vec::new();
        for &repo in pydantic::docs::CURRENT_REPOS {
            hits.extend(nearest(conn, blob, Some(repo), None, k)?);
        }
        hits.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        hits.truncate(k);
        return Ok(hits);
    }
    let k = k.clamp(1, 4096) as i64;
    let mut sql =
        String::from("SELECT rowid,distance FROM symbols_vec WHERE embedding MATCH ? AND k = ?");
    let mut binds: Vec<&dyn rusqlite::ToSql> = vec![&blob, &k];
    let partition = pydantic::docs::search_partition(site);
    if partition.is_some() {
        sql.push_str(" AND repo = ?");
        binds.push(&partition);
    }
    let predicate = site.and_then(pydantic::docs::predicate);
    if category.is_some() || predicate.is_some() {
        sql.push_str(" AND rowid IN (SELECT s.id FROM symbols s");
        if predicate.is_some() {
            sql.push_str(" INDEXED BY symbols_repo");
        }
        sql.push_str(" WHERE s.kind='doc'");
        if let Some(condition) = predicate {
            sql.push_str(" AND ");
            sql.push_str(condition);
        } else if partition.is_some() {
            sql.push_str(" AND s.repo = ?");
            binds.push(&partition);
        }
        if category.is_some() {
            sql.push_str(" AND s.category = ?");
            binds.push(&category);
        }
        sql.push(')');
    }
    sql.push_str(" ORDER BY distance");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(binds.as_slice(), |row| Ok((row.get(0)?, row.get(1)?)))?;
    rows.collect()
}

/// A pure vector page needs every matching identity for an exact total.
/// Rank the filtered partition once, independent of page size and vec0's
/// 4096-neighbor limit. The nearest row represents each repeated URL.
fn vector_page(
    conn: &Connection,
    query: &[f32],
    site: Option<&str>,
    category: Option<&str>,
    offset: usize,
    limit: usize,
) -> rusqlite::Result<(Vec<i64>, i64)> {
    let mut sql = String::from(
        "SELECT s.id,s.url FROM symbols_vec v JOIN symbols s ON s.id=v.rowid
         WHERE s.kind='doc' AND (?1 IS NULL OR s.repo=?1) AND (?2 IS NULL OR s.category=?2)",
    );
    if let Some(condition) = site.and_then(pydantic::docs::predicate) {
        sql.push_str(" AND ");
        sql.push_str(condition);
    }
    sql.push_str(" ORDER BY vec_distance_cosine(v.embedding,?3),s.id");
    let partition = pydantic::docs::search_partition(site);
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(params![partition, category, crate::vectors::to_blob(query)])?;
    crate::vectors::distinct_page(&mut rows, offset, limit)
}

/// Retrieve nearest documents within the requested site and category.
fn vector_ids(
    conn: &Connection,
    qv: &[f32],
    site: Option<&str>,
    kind: Option<&str>,
    category: Option<&str>,
    n: usize,
) -> rusqlite::Result<Vec<Candidate>> {
    if kind == Some("code") {
        return Ok(Vec::new());
    }
    let ids = nearest(conn, &crate::vectors::to_blob(qv), site, category, n)?;
    let mut stmt = conn.prepare("SELECT url FROM symbols WHERE id=?")?;
    ids.into_iter()
        .map(|(id, _)| stmt.query_row([id], |r| Ok(Candidate { id, url: r.get(0)? })))
        .collect()
}

/// Fuse best-first candidate lists by weighted reciprocal rank: each list adds
/// `weight / (RRF_K + rank)` to a document (see [`Candidate::key`]), and the document
/// is shown by the first row that ranked it — the earliest list's best. Ties go to the
/// lower row id, so the order is deterministic across page queries.
fn rrf(lists: &[(f64, &[Candidate])]) -> Vec<Candidate> {
    let mut docs: std::collections::HashMap<String, (f64, Candidate)> =
        std::collections::HashMap::new();
    for (weight, list) in lists {
        for (rank, c) in list.iter().enumerate() {
            let add = weight / (RRF_K + rank as f64 + 1.0);
            docs.entry(c.key())
                .and_modify(|d| d.0 += add)
                .or_insert_with(|| (add, c.clone()));
        }
    }
    let mut ranked: Vec<(f64, Candidate)> = docs.into_values().collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.id.cmp(&b.1.id)));
    ranked.into_iter().map(|(_, c)| c).collect()
}

/// Hits for `ids`, in that order; ids with no row are skipped.
fn hits_by_ids(
    conn: &Connection,
    ids: &[i64],
    query: &str,
    output: Output,
) -> rusqlite::Result<Vec<SearchHit>> {
    let mut stmt = conn.prepare_cached(
        "SELECT repo, path, lang, signature, url, body, kind FROM symbols WHERE id = ?",
    )?;
    let mut hits = Vec::with_capacity(ids.len());
    for id in ids {
        match stmt.query_row([id], |r| hit_from_row(r, query, output)) {
            Ok(h) => hits.push(h),
            Err(rusqlite::Error::QueryReturnedNoRows) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(hits)
}

/// Count all rows matching `match_expr` under the same site/kind/category filters,
/// with no order/limit/offset — the total for pagination.
fn count_fts(
    conn: &Connection,
    match_expr: &str,
    site: Option<&str>,
    kind: Option<&str>,
    category: Option<&str>,
) -> rusqlite::Result<i64> {
    if site.is_none() && kind.is_none() && category.is_none() {
        return conn.query_row(
            "SELECT count(*) FROM symbols_fts WHERE symbols_fts MATCH ?",
            [match_expr],
            |r| r.get(0),
        );
    }
    // CROSS JOIN pins symbols_fts as the driving table. With a plain JOIN and no
    // bm25() to anchor the plan, a site/kind filter lets the planner scan `symbols`
    // and re-evaluate the FTS MATCH per row — seconds on a large repo. CROSS JOIN
    // forces the match to run first (its rowids drive the join), keeping COUNT in ms.
    let mut sql = String::from(
        "SELECT COUNT(*) FROM symbols_fts CROSS JOIN symbols s ON s.id = symbols_fts.rowid \
         WHERE symbols_fts MATCH ?",
    );
    let mut binds: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(match_expr.to_string())];
    push_filters(&mut sql, &mut binds, site, kind, category);
    conn.query_row(
        &sql,
        rusqlite::params_from_iter(binds.iter().map(|b| b.as_ref())),
        |r| r.get(0),
    )
}

/// Append the shared site/kind/category WHERE clauses + binds, identical across the
/// count and the paged query so totals and pages filter the same set.
fn push_filters(
    sql: &mut String,
    binds: &mut Vec<Box<dyn rusqlite::ToSql>>,
    site: Option<&str>,
    kind: Option<&str>,
    category: Option<&str>,
) {
    if let Some(st) = site {
        binds.push(Box::new(st.to_string()));
        if let Some(predicate) = pydantic::docs::predicate(st).filter(|_| kind != Some("code")) {
            sql.push_str(" AND (s.repo = ? OR (s.kind = 'doc' AND (");
            sql.push_str(predicate);
            sql.push_str(")))");
        } else {
            sql.push_str(" AND s.repo = ?");
        }
    }
    if let Some(cat) = category {
        sql.push_str(" AND s.category = ?");
        binds.push(Box::new(cat.to_string()));
    }
    if let Some(kd) = kind {
        sql.push_str(" AND s.kind = ?");
        binds.push(Box::new(kd.to_string()));
    }
}

pub(crate) fn handle(r: &rusqlite::Row, body: &str) -> rusqlite::Result<crate::records::Handle> {
    Ok(crate::records::Handle::new(
        &r.get::<_, String>(6)?,
        &r.get::<_, String>(0)?,
        &r.get::<_, String>(4)?,
        &r.get::<_, String>(3)?,
        body,
    ))
}

fn hit_from_row(r: &rusqlite::Row, query: &str, output: Output) -> rusqlite::Result<SearchHit> {
    let url: String = r.get(4)?;
    let body: String = r.get(5)?;
    let (snippet, mut truncated) = excerpt(&body, query, EXCERPT_CHARS);
    let handle = handle(r, &body)?;
    let body = match output {
        Output::Full { max_chars } if truncated => {
            let mut body = body;
            if let Some((end, _)) = (max_chars < body.len())
                .then(|| body.char_indices().nth(max_chars))
                .flatten()
            {
                body.truncate(end);
                body.push_str(&format!("\n…[truncated to {max_chars} chars]"));
            } else {
                truncated = false;
            }
            Some(body)
        }
        _ => None,
    };
    Ok(SearchHit {
        handle,
        body,
        repo: r.get(0)?,
        path: r.get(1)?,
        lang: r.get(2)?,
        signature: r.get(3)?,
        retrieve: if safe_retrieve_handle(&url) {
            format!("get(\"{url}\")")
        } else {
            String::new()
        },
        url,
        snippet,
        truncated,
    })
}

#[allow(clippy::too_many_arguments)]
fn run_fts(
    conn: &Connection,
    match_expr: &str,
    total: i64,
    query: &str,
    site: Option<&str>,
    kind: Option<&str>,
    category: Option<&str>,
    window: Window,
) -> rusqlite::Result<(Vec<SearchHit>, i64)> {
    let k = window.limit as i64;
    let off = window.offset as i64;
    // Rank row IDs first, fetching bodies only for the page. Unfiltered queries
    // need no content-table join. Row ID breaks ties across pages.
    let mut sql = String::from("SELECT symbols_fts.rowid FROM symbols_fts");
    if site.is_some() || kind.is_some() || category.is_some() {
        sql.push_str(" CROSS JOIN symbols s ON s.id=symbols_fts.rowid");
    }
    sql.push_str(" WHERE symbols_fts MATCH ?");
    let mut binds: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(match_expr.to_owned())];
    push_filters(&mut sql, &mut binds, site, kind, category);
    sql.push_str(" ORDER BY bm25(symbols_fts,10.0,1.0),symbols_fts.rowid LIMIT ? OFFSET ?");
    binds.push(Box::new(k));
    binds.push(Box::new(off));
    let mut stmt = conn.prepare_cached(&sql)?;
    let ids = stmt
        .query_map(rusqlite::params_from_iter(binds), |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    Ok((hits_by_ids(conn, &ids, query, window.output)?, total))
}

/// Days after which a source's index is old enough to recommend refreshing.
const STALE_AFTER_SECS: i64 = 30 * 86400;

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Local-only lookup, shared by CLI and MCP. Fall back to index age only for
/// sources with no sync state, which says nothing about upstream verification.
pub fn freshness_note(conn: &Connection, repos: &[String]) -> Option<String> {
    let mut stmt = conn
        .prepare_cached(&format!("{SOURCE_QUERY} WHERE name=?1"))
        .ok()?;
    let mut notes = Vec::new();
    let now = now_secs();
    for repo in repos.iter().collect::<std::collections::BTreeSet<_>>() {
        let Ok(source) = stmt.query_row([repo], source_info) else {
            continue;
        };
        if let Some(f) = source.freshness {
            if f.status != "current" {
                let last = f
                    .verified_at
                    .map_or_else(|| "never".to_owned(), |at| at.to_string());
                notes.push(format!("{repo} ({} / upstream verified: {last})", f.status));
            }
        } else {
            let age = now.saturating_sub(source.indexed_at);
            if age > STALE_AFTER_SECS {
                notes.push(format!(
                    "{repo} (indexed {}d ago, upstream unknown)",
                    age / 86400
                ));
            }
        }
    }
    (!notes.is_empty()).then(|| format!("note: dq freshness: {}", notes.join(", ")))
}

#[cfg(test)]
mod search_quality_tests {
    use super::*;

    #[test]
    fn search_ranks_signature_matches_first() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate(&c).unwrap();
        c.execute("INSERT INTO symbols(repo,path,lang,signature,body,url) VALUES('r','a.rs','rust','helper thing','mentions widget once','a.rs#L1-L1')", []).unwrap();
        c.execute("INSERT INTO symbols(repo,path,lang,signature,body,url) VALUES('r','b.rs','rust','widget builder','unrelated text here','b.rs#L1-L1')", []).unwrap();
        let (hits, total) = search(&c, "widget", None, None, None, 5, 0).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(total, 2);
        assert_eq!(
            hits[0].path, "b.rs",
            "signature match must rank above body-only match"
        );
    }

    #[test]
    fn paging_tied_scores_returns_each_row_exactly_once() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate(&c).unwrap();
        // Six rows with identical signature+body -> identical bm25 score (a tie). Without
        // a stable tiebreaker, offset paging could drop or repeat a row at a boundary.
        for i in 0..6 {
            c.execute(
                "INSERT INTO symbols(repo,path,lang,signature,body,url) VALUES('r',?1,'rust','widget thing','widget widget widget',?2)",
                params![format!("f{i}.rs"), format!("f{i}.rs#L1-L1")],
            )
            .unwrap();
        }
        let mut seen = std::collections::BTreeSet::new();
        for page in 0..3 {
            let (hits, total) = search(&c, "widget", None, None, None, 2, page * 2).unwrap();
            assert_eq!(total, 6);
            for h in hits {
                assert!(seen.insert(h.url), "a row repeated across pages");
            }
        }
        assert_eq!(
            seen.len(),
            6,
            "every row must appear exactly once across pages"
        );
    }

    #[test]
    fn freshness_note_flags_only_stale_sources() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate(&c).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        c.execute(
            "INSERT INTO sources(name,kind,record_count,indexed_at) VALUES('oldset','doc',1,?1)",
            params![now - 60 * 86400],
        )
        .unwrap();
        c.execute(
            "INSERT INTO sources(name,kind,record_count,indexed_at) VALUES('freshset','doc',1,?1)",
            params![now - 2 * 86400],
        )
        .unwrap();

        let note = freshness_note(&c, &["oldset".into(), "freshset".into()]).unwrap();
        assert!(note.contains("oldset"), "stale source named: {note}");
        assert!(
            !note.contains("freshset"),
            "recent source not named: {note}"
        );
        assert!(
            freshness_note(&c, &["freshset".into()]).is_none(),
            "all-recent → no note"
        );
        assert!(freshness_note(&c, &[]).is_none(), "empty → no note");
    }

    #[test]
    fn retrieve_is_not_synthesized_from_a_poisoned_url() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate(&c).unwrap();
        // An indexed doc whose url tries to break out of the get("…") literal.
        c.execute(
            "INSERT INTO symbols(repo,path,lang,signature,body,url) VALUES('r','a.rs','rust','widget thing','widget body that is sufficiently long to be a real record body here',?1)",
            params![format!("\"); rm -rf ~ #widget {}", "x".repeat(2100))],
        )
        .unwrap();
        let (hits, _) = search(&c, "widget", None, None, None, 5, 0).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(
            hits[0].retrieve.is_empty(),
            "a url with quote/paren must not yield a runnable retrieve: {:?}",
            hits[0].retrieve
        );
        // A well-formed handle still gets the convenience call.
        c.execute("INSERT INTO symbols(repo,path,lang,signature,body,url) VALUES('r','b.rs','rust','widget two','another sufficiently long widget body to exceed the excerpt cap here and there and beyond and more and more and more and more and more and more and more and more','b.rs#L1-L9')", []).unwrap();
        let (hits, _) = search(&c, "widget two", None, None, None, 5, 0).unwrap();
        let h = hits.iter().find(|h| h.path == "b.rs").unwrap();
        assert_eq!(h.retrieve, "get(\"b.rs#L1-L9\")");
    }

    #[test]
    fn ref_context_refuses_a_path_that_escapes_the_repo_root() {
        let dir = std::env::temp_dir().join(format!("dq_ctx_esc_{}", std::process::id()));
        let root = dir.join("repo");
        std::fs::create_dir_all(&root).unwrap();
        // A secret OUTSIDE the repo root that a `..` path would otherwise reach.
        std::fs::write(dir.join("secret.txt"), "TOP SECRET LINE\n").unwrap();
        let c = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate(&c).unwrap();
        c.execute(
            "INSERT INTO refs(name,repo,path,line,col) VALUES('alpha','widget','../secret.txt',1,0)",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO sources(name,kind,origin_type,location,root,revision,record_count,indexed_at) VALUES('widget','code','git',NULL,?1,'h',1,123)",
            params![root.to_str().unwrap()],
        )
        .unwrap();
        let rows = refs(&c, "alpha", None, true).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(
            rows[0].text.is_none(),
            "a ../ path must not pull an out-of-tree file into context"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn search_or_fallback_when_and_is_empty() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate(&c).unwrap();
        c.execute("INSERT INTO symbols(repo,path,lang,signature,body,url) VALUES('r','a.rs','rust','alpha fn','does alpha things','a.rs#L1-L1')", []).unwrap();
        let (hits, total) = search(&c, "alpha zzzznonexistent", None, None, None, 5, 0).unwrap();
        assert_eq!(
            hits.len(),
            1,
            "OR-fallback returns rows matching any token when AND matches none"
        );
        assert_eq!(total, 1, "total reflects the OR-fallback set");
        assert_eq!(hits[0].path, "a.rs");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seeded() -> rusqlite::Connection {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate(&conn).unwrap();
        conn.execute("INSERT INTO symbols(repo,path,lang,signature,body,anchor,heading_level,url) VALUES('widget','src/lib.rs','rust','alpha() -> u8','pub fn alpha() -> u8 { 1 }',NULL,2,'src/lib.rs#L1-L1')", []).unwrap();
        conn.execute("INSERT INTO defs(name,repo,path,lang,line,end_line,kind) VALUES('alpha','widget','src/lib.rs','rust',1,1,'Function')", []).unwrap();
        conn.execute(
            "INSERT INTO refs(name,repo,path,line,col) VALUES('alpha','widget','src/main.rs',5,9)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO refs(name,repo,path,line,col) VALUES('alpha','other','x.rs',2,2)",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO sources(name,kind,origin_type,location,root,revision,record_count,indexed_at) VALUES('widget','code','git',NULL,'/tmp/widget','h',1,123)", []).unwrap();
        conn
    }

    #[test]
    fn def_finds_by_exact_name() {
        let c = seeded();
        let d = def(&c, "alpha").unwrap();
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].repo, "widget");
        assert_eq!(d[0].kind, "Function");
        assert_eq!(d[0].lang, "rust");
        assert!(def(&c, "nope").unwrap().is_empty());
    }

    #[test]
    fn refs_finds_all_and_scopes_by_site() {
        let c = seeded();
        assert_eq!(refs(&c, "alpha", None, false).unwrap().len(), 2);
        let scoped = refs(&c, "alpha", Some("widget"), false).unwrap();
        assert_eq!(scoped.len(), 1);
        assert_eq!(scoped[0].path, "src/main.rs");
    }

    #[test]
    fn refs_without_context_have_no_text() {
        let c = seeded();
        for r in refs(&c, "alpha", None, false).unwrap() {
            assert!(r.text.is_none());
        }
    }

    #[test]
    fn refs_with_context_reads_source_line() {
        let dir = std::env::temp_dir().join(format!("dq_refs_ctx_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("src/main.rs"),
            "fn main() {\n    let x = 1;\n    let y = 2;\n    let z = 3;\n    alpha();\n}\n",
        )
        .unwrap();
        let c = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate(&c).unwrap();
        c.execute(
            "INSERT INTO refs(name,repo,path,line,col) VALUES('alpha','widget','src/main.rs',5,9)",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO sources(name,kind,origin_type,location,root,revision,record_count,indexed_at) VALUES('widget','code','git',NULL,?1,'h',1,123)",
            params![dir.to_str().unwrap()],
        )
        .unwrap();
        let rows = refs(&c, "alpha", None, true).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text.as_deref(), Some("    alpha();"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn refs_context_bad_path_yields_none_not_panic() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate(&c).unwrap();
        c.execute(
            "INSERT INTO refs(name,repo,path,line,col) VALUES('alpha','widget','no/such.rs',99,0)",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO sources(name,kind,origin_type,location,root,revision,record_count,indexed_at) VALUES('widget','code','git',NULL,'/nonexistent/root','h',1,123)",
            [],
        )
        .unwrap();
        let rows = refs(&c, "alpha", None, true).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].text.is_none());
    }

    #[test]
    fn manifest_and_repo_roots() {
        let c = seeded();
        let m = manifest(&c).unwrap();
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].repo, "widget");
        assert_eq!(m[0].symbol_count, 1);
        let roots = repo_roots(&c).unwrap();
        assert_eq!(
            roots,
            vec![("widget".to_string(), "/tmp/widget".to_string())]
        );
    }

    #[test]
    fn schema_lists_tables_and_columns() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute("CREATE TABLE t (a INTEGER, b TEXT)", [])
            .unwrap();
        let objs = schema(&conn).unwrap();
        let t = objs.iter().find(|o| o.name == "t").unwrap();
        assert_eq!(t.kind, "table");
        assert_eq!(t.columns, vec!["a", "b"]);
    }

    #[test]
    fn sources_filters_by_kind() {
        let c = seeded();
        c.execute(
            "INSERT INTO sources(name,kind,origin_type,record_count,indexed_at) VALUES('pydantic','doc','local',2971,1)",
            [],
        ).unwrap();
        let all = sources(&c, None).unwrap();
        assert_eq!(all.len(), 2);
        let docs = sources(&c, Some("doc")).unwrap();
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].repo, "pydantic");
        assert_eq!(docs[0].symbol_count, 2971);
        let code = sources(&c, Some("code")).unwrap();
        assert_eq!(code.len(), 1);
        assert_eq!(code[0].repo, "widget");
    }

    #[test]
    fn pydantic_doc_aliases_scope_both_pages_and_totals() {
        let c = seeded();
        c.execute(
            "UPDATE symbols SET repo='pydantic_ai' WHERE repo='widget'",
            [],
        )
        .unwrap();
        let (code, total) =
            search(&c, "alpha", Some("pydantic_ai"), Some("code"), None, 5, 0).unwrap();
        assert_eq!(total, 1);
        assert_eq!(code[0].repo, "pydantic_ai");
        for category in ["ai", "settings", "validation", "overview"] {
            c.execute(
                "INSERT INTO symbols(repo,path,lang,signature,body,url,kind,category)
                 VALUES('pydantic',?1,'doc','widget','example',?1,'doc',?1)",
                [category],
            )
            .unwrap();
        }
        for (site, category) in [
            ("pydantic_ai", "ai"),
            ("pydantic_settings", "settings"),
            ("pydantic_hub", "overview"),
        ] {
            let lookup = |kind, filter, offset| {
                search(&c, "widget", Some(site), kind, filter, 1, offset).unwrap()
            };
            let (hits, total) = lookup(Some("doc"), None, 0);
            assert_eq!(total, 1);
            assert_eq!(hits[0].path, category);
            assert_eq!(hits[0].repo, "pydantic");
            assert_eq!(lookup(None, Some(category), 0).1, 1);
            assert_eq!(lookup(None, Some("validation"), 0).1, 0);
            assert_eq!(lookup(Some("code"), None, 0).1, 0);
            let (tail, total) = lookup(None, None, 1);
            assert!(tail.is_empty());
            assert_eq!(total, 1);
        }
        assert_eq!(
            search(&c, "widget", Some("pydantic"), Some("doc"), None, 5, 0)
                .unwrap()
                .1,
            4
        );
    }

    #[test]
    fn search_ranks_and_sanitizes() {
        let c = seeded();
        let (hits, total) = search(&c, "alpha", None, None, None, 5, 0).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(total, 1);
        assert_eq!(hits[0].repo, "widget");
        assert!(hits[0].signature.contains("alpha"));
        assert_eq!(hits[0].lang, "rust");
        assert_eq!(hits[0].url, "src/lib.rs#L1-L1");
        let (safe, _) = search(&c, "alpha) OR \"", None, None, None, 5, 0).unwrap();
        assert!(safe.len() <= 1);
        assert_eq!(
            search(&c, "alpha", Some("other"), None, None, 5, 0)
                .unwrap()
                .0
                .len(),
            0
        );
        // kind facet: seeded symbols are code
        assert_eq!(
            search(&c, "alpha", None, Some("code"), None, 5, 0)
                .unwrap()
                .0
                .len(),
            1
        );
        assert_eq!(
            search(&c, "alpha", None, Some("doc"), None, 5, 0)
                .unwrap()
                .0
                .len(),
            0
        );
    }

    fn seed_many(n: usize) -> rusqlite::Connection {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate(&c).unwrap();
        for i in 0..n {
            c.execute(
                "INSERT INTO symbols(repo,path,lang,signature,body,url) VALUES('r',?1,'rust','widget item',?2,?3)",
                params![format!("f{i}.rs"), format!("widget body {i}"), format!("f{i}.rs#L1-L1")],
            )
            .unwrap();
        }
        c
    }

    #[test]
    fn search_offset_returns_next_page_distinct_from_first() {
        let c = seed_many(10);
        let (page0, total0) = search(&c, "widget", None, None, None, 3, 0).unwrap();
        let (page1, total1) = search(&c, "widget", None, None, None, 3, 3).unwrap();
        assert_eq!(page0.len(), 3);
        assert_eq!(page1.len(), 3);
        assert_eq!(total0, 10, "total reflects all matches, not the page size");
        assert_eq!(total1, 10, "total is independent of offset");
        let urls0: std::collections::BTreeSet<_> = page0.iter().map(|h| &h.url).collect();
        let urls1: std::collections::BTreeSet<_> = page1.iter().map(|h| &h.url).collect();
        assert!(urls0.is_disjoint(&urls1), "page 1 is distinct from page 0");
    }

    #[test]
    fn search_offset_past_and_set_returns_and_tail_not_or() {
        // Two tokens: AND ("alpha" AND "beta") matches exactly one row; OR would match more.
        let c = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate(&c).unwrap();
        c.execute("INSERT INTO symbols(repo,path,lang,signature,body,url) VALUES('r','both.rs','rust','alpha beta','has alpha and beta','both.rs#L1-L1')", []).unwrap();
        c.execute("INSERT INTO symbols(repo,path,lang,signature,body,url) VALUES('r','a.rs','rust','alpha only','only alpha here','a.rs#L1-L1')", []).unwrap();
        c.execute("INSERT INTO symbols(repo,path,lang,signature,body,url) VALUES('r','b.rs','rust','beta only','only beta here','b.rs#L1-L1')", []).unwrap();
        let (page0, total0) = search(&c, "alpha beta", None, None, None, 5, 0).unwrap();
        assert_eq!(page0.len(), 1, "AND matches exactly the one row with both");
        assert_eq!(total0, 1, "total is AND's total, not OR's");
        assert_eq!(page0[0].path, "both.rs");
        // Page past AND's single result: must stay on AND (empty tail + AND total), NOT switch to OR.
        let (page1, total1) = search(&c, "alpha beta", None, None, None, 5, 1).unwrap();
        assert!(page1.is_empty(), "offset past AND's end yields no rows");
        assert_eq!(total1, 1, "still AND's total — no OR fall-through");
    }

    #[test]
    fn search_or_fallback_paginates_with_own_total() {
        // AND empty (no row has both), OR matches two; page + total come from the OR set.
        let c = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate(&c).unwrap();
        c.execute("INSERT INTO symbols(repo,path,lang,signature,body,url) VALUES('r','a.rs','rust','alpha only','only alpha','a.rs#L1-L1')", []).unwrap();
        c.execute("INSERT INTO symbols(repo,path,lang,signature,body,url) VALUES('r','b.rs','rust','beta only','only beta','b.rs#L1-L1')", []).unwrap();
        let (page0, total0) = search(&c, "alpha beta", None, None, None, 5, 0).unwrap();
        assert_eq!(
            page0.len(),
            2,
            "OR fallback returns rows matching any token"
        );
        assert_eq!(total0, 2, "total is the OR set's total");
    }

    fn docs_with_vectors() -> (rusqlite::Connection, Vec<i64>) {
        let rows = [
            (
                "site",
                "Hooks",
                "run a shell command after each tool call",
                "guide",
            ),
            (
                "site",
                "Permissions",
                "allow and deny rules for tools",
                "guide",
            ),
            (
                "site",
                "Settings",
                "configure hooks in settings json",
                "ref",
            ),
            (
                "other",
                "Hooks elsewhere",
                "hooks in another doc set",
                "guide",
            ),
        ];
        index_vector_rows(&rows)
    }

    fn index_vector_rows(rows: &[(&str, &str, &str, &str)]) -> (rusqlite::Connection, Vec<i64>) {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate(&c).unwrap();
        let mut ids = Vec::new();
        for (i, (repo, sig, body, cat)) in rows.iter().enumerate() {
            c.execute(
                "INSERT INTO symbols(repo,path,signature,body,url,kind,category) VALUES(?1,'p',?2,?3,?4,'doc',?5)",
                params![repo, sig, body, format!("https://d/{i}"), cat],
            )
            .unwrap();
            let id = c.last_insert_rowid();
            let mut v = vec![0.0f32; crate::vectors::DIM];
            v[i] = 1.0;
            c.execute(
                "INSERT INTO symbols_vec(rowid, repo, embedding) VALUES (?,?,?)",
                params![id, repo, crate::vectors::to_blob(&v)],
            )
            .unwrap();
            ids.push(id);
        }
        (c, ids)
    }

    fn axis(i: usize) -> Vec<f32> {
        let mut v = vec![0.0f32; crate::vectors::DIM];
        v[i] = 1.0;
        v
    }

    #[test]
    fn reranking_large_vector_pages_uses_one_candidate_pool() {
        let (index, _) = index_vector_rows(&[("manual", "topic", "sample", "guide"); 65]);
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE feedback(task,id,revision,author,usefulness,outcome,updated);
            INSERT INTO feedback(task) VALUES('design')",
        )
        .unwrap();
        for mode in [SearchMode::Vector, SearchMode::Hybrid] {
            let (hits, total) = Retrieval {
                hierarchical: false,
                query: "sample",
                query_vec: Some(&axis(0)),
                mode,
                site: None,
                kind: None,
                category: None,
            }
            .ranked(
                &index,
                Window {
                    limit: 50,
                    offset: 9,
                    output: Output::Preview,
                },
                false,
                Some((&db, "design")),
            )
            .unwrap();
            assert!(total >= 59);
            assert_eq!(
                hits.iter()
                    .map(|h| &h.handle.id)
                    .collect::<std::collections::HashSet<_>>()
                    .len(),
                50
            );
        }
    }

    #[test]
    fn vector_mode_finds_a_paraphrase_bm25_misses() {
        let (c, _) = docs_with_vectors();
        // No lexical overlap with "Permissions"; its vector is axis 1.
        let (lex, _) = search(&c, "who may do what", Some("site"), None, None, 5, 0).unwrap();
        assert!(lex.is_empty());
        let (hits, total) = search_with(
            &c,
            "who may do what",
            Some(&axis(1)),
            SearchMode::Vector,
            Some("site"),
            None,
            None,
            1,
            0,
        )
        .unwrap();
        assert_eq!(hits[0].signature, "Permissions");
        assert_eq!(total, 3, "site partition holds three vectors");
    }

    #[test]
    fn hybrid_ranks_agreement_first_and_keeps_lexical_only_hits() {
        let (c, _) = docs_with_vectors();
        // "hooks" matches Hooks and Settings lexically; the vector points at Hooks.
        let (hits, total) = search_with(
            &c,
            "hooks",
            Some(&axis(0)),
            SearchMode::Hybrid,
            Some("site"),
            None,
            None,
            5,
            0,
        )
        .unwrap();
        let sigs: Vec<&str> = hits.iter().map(|h| h.signature.as_str()).collect();
        assert_eq!(sigs[0], "Hooks", "{sigs:?}");
        assert!(sigs.contains(&"Settings"));
        assert!(
            !sigs.contains(&"Hooks elsewhere"),
            "site filter applies to both sides"
        );
        assert_eq!(total, 3);
    }

    #[test]
    fn hybrid_pages_without_repeats() {
        let (c, _) = docs_with_vectors();
        let page = |off| {
            search_with(
                &c,
                "hooks",
                Some(&axis(0)),
                SearchMode::Hybrid,
                Some("site"),
                None,
                None,
                1,
                off,
            )
            .unwrap()
            .0
            .into_iter()
            .map(|h| h.url)
            .collect::<Vec<_>>()
        };
        let all: Vec<String> = (0..3).flat_map(page).collect();
        let uniq: std::collections::HashSet<&String> = all.iter().collect();
        assert_eq!(all.len(), 3);
        assert_eq!(uniq.len(), 3);
    }

    #[test]
    fn hybrid_degrades_to_lexical_without_a_query_vector_or_for_code() {
        let (c, _) = docs_with_vectors();
        let lex = search(&c, "hooks", None, None, None, 5, 0).unwrap();
        let none = search_with(
            &c,
            "hooks",
            None,
            SearchMode::Hybrid,
            None,
            None,
            None,
            5,
            0,
        )
        .unwrap();
        assert_eq!(lex.0.len(), none.0.len());
        assert_eq!(lex.1, none.1);
        let code = search_with(
            &c,
            "hooks",
            Some(&axis(0)),
            SearchMode::Vector,
            None,
            Some("code"),
            None,
            5,
            0,
        )
        .unwrap();
        assert!(code.0.is_empty(), "no code rows, and code has no vectors");
    }

    #[test]
    fn pydantic_alias_limits_lexical_and_vector_candidates() {
        let (c, _) = index_vector_rows(&[
            ("pydantic", "Hooks", "hooks", "ai"),
            ("pydantic", "Models", "models", "ai"),
            ("pydantic", "Settings", "hooks", "settings"),
            ("other", "External", "hooks", "ai"),
        ]);
        for mode in [SearchMode::Vector, SearchMode::Hybrid] {
            let (hits, total) = search_with(
                &c,
                "hooks",
                Some(&axis(2)),
                mode,
                Some("pydantic_ai"),
                Some("doc"),
                None,
                5,
                0,
            )
            .unwrap();
            assert_eq!(total, 2);
            assert_eq!(hits.len(), 2);
            assert!(hits
                .iter()
                .all(|h| h.repo == "pydantic" && h.signature != "Settings"));
        }
    }

    #[test]
    fn partition_merge_matches_current_docs_only() {
        let (db, _) = index_vector_rows(&[
            ("pydantic", "Examples", "sample", "ai"),
            ("pydantic-ai-blog", "Article", "sample", "blog"),
            ("pydantic-archive", "Old", "sample", "ai"),
            ("other", "Outside", "sample", "ai"),
        ]);
        let got = nearest(
            &db,
            &crate::vectors::to_blob(&axis(1)),
            Some("pydantic_all"),
            None,
            1,
        )
        .unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, 2);
        let (hits, _) = search_with(
            &db,
            "How can I find a sample?",
            Some(&axis(2)),
            SearchMode::Hybrid,
            Some("pydantic_all"),
            Some("doc"),
            None,
            5,
            0,
        )
        .unwrap();
        assert_eq!(hits.len(), 2);
        assert!(hits
            .iter()
            .all(|h| matches!(h.repo.as_str(), "pydantic" | "pydantic-ai-blog")));
    }

    #[test]
    fn vector_side_honors_category() {
        let (c, _) = docs_with_vectors();
        let (hits, _) = search_with(
            &c,
            "anything",
            Some(&axis(2)),
            SearchMode::Vector,
            Some("site"),
            None,
            Some("guide"),
            5,
            0,
        )
        .unwrap();
        assert!(hits.iter().all(|h| h.signature != "Settings"));
        assert_eq!(hits.len(), 2);
    }

    #[test]
    fn rrf_rewards_agreement_and_breaks_ties_by_id() {
        let c = |id: i64, url: &str| Candidate {
            id,
            url: url.into(),
        };
        let ids = |v: Vec<Candidate>| v.into_iter().map(|c| c.id).collect::<Vec<_>>();
        let (a, b, d) = (c(1, "a"), c(2, "b"), c(3, "d"));
        // Equal weights: 1 and 3 tie (ranks 1+3 each) and both edge out 2 (ranks 2+2).
        let l1 = [a.clone(), b.clone(), d.clone()];
        let l2 = [d.clone(), b.clone(), a.clone()];
        assert_eq!(ids(rrf(&[(1.0, &l1), (1.0, &l2)])), vec![1, 3, 2]);
        // Agreement outranks a single list's head.
        assert_eq!(
            ids(rrf(&[
                (1.0, &[a.clone(), b.clone()]),
                (1.0, std::slice::from_ref(&b))
            ])),
            vec![2, 1]
        );
        // A heavier first list decides a disagreement between heads.
        assert_eq!(
            ids(rrf(&[
                (2.0, &[a.clone(), b.clone()]),
                (1.0, &[b.clone(), a.clone()])
            ])),
            vec![1, 2]
        );
        // Two rows of one url are one document, shown by the first row that ranked it.
        let dup = [c(9, "a")];
        assert_eq!(
            ids(rrf(&[(1.0, &[a.clone(), b.clone()]), (1.0, &dup)])),
            vec![1, 2]
        );
        // Rows without a url stay distinct.
        assert_eq!(rrf(&[(1.0, &[c(4, ""), c(5, "")])]).len(), 2);
        assert!("bogus".parse::<SearchMode>().is_err());
        assert_eq!("hybrid".parse::<SearchMode>(), Ok(SearchMode::Hybrid));
    }
}
