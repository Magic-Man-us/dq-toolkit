//! Expand a fixed set of candidate pages before pagination. Only returned rows
//! incur full body loading, citation hashing and preview formatting.
use super::{
    fts_query_or, hits_by_ids, lexical_ids, push_filters, rrf, vector_ids, Candidate, Retrieval,
    SearchHit, SearchMode, Window, LEXICAL_WEIGHT, POOL,
};
use crate::rerank::terms;
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};

const PAGE_LIMIT: usize = 6;
const SECTION_LIMIT: usize = 40;

pub(super) fn keywords(text: &str) -> String {
    const STOP: &str = "a an the and or as at by of on for to in from with is are it its i my do does can how if that this when where which what why should have has be one them";
    let words: Vec<_> = text
        .split_whitespace()
        .filter(|word| {
            !STOP
                .split_whitespace()
                .any(|stop| stop.eq_ignore_ascii_case(word))
        })
        .take(12)
        .collect();
    if words.is_empty() {
        text.split_whitespace()
            .take(12)
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        words.join(" ")
    }
}

fn page(url: &str) -> &str {
    url.split_once('#').map_or(url, |(base, _)| base)
}

pub(super) fn is_question(query: &str) -> bool {
    query.split_whitespace().nth(3).is_some()
        && (query.trim_end().ends_with('?')
            || matches!(
                query
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .as_str(),
                "how" | "which" | "why" | "when" | "where" | "what" | "can" | "does"
            ))
}

// Questions often paraphrase a heading. Give both rankers the same initial
// vote, halving it after six places. Reward corroborating sections on the
// same page and path terms without fetching bodies or excluding other sites.
pub(super) fn rank_question(
    focused: &str,
    site: Option<&str>,
    lexical: &[Candidate],
    dense: &[Candidate],
) -> Vec<Candidate> {
    let words = terms(focused);
    let prefer_docs = matches!(site, Some("pydantic_all" | "pydantic_ai"))
        && !words.contains("blog")
        && !words.contains("article");
    let mut support = HashMap::new();
    let mut docs = HashMap::new();
    for list in [lexical, dense] {
        for (i, row) in list.iter().take(POOL).enumerate() {
            if !row.url.is_empty() {
                *support.entry(page(&row.url)).or_insert(0.0) += 1.0 / (i + 2) as f64;
            }
            let score = 6.0 / (i + 6) as f64;
            docs.entry(row.key()).or_insert((0.0, row)).0 += score;
        }
    }
    let mut ranked: Vec<_> = docs
        .into_values()
        .map(|(s, r)| {
            let base = page(&r.url);
            let path = base
                .split_once("://")
                .and_then(|(_, url)| url.split_once('/'))
                .map_or(base, |(_, path)| path);
            let matched = words.intersection(&terms(path)).count().min(3);
            let heading = r.url.split_once('#').map_or(0, |(_, anchor)| {
                terms(anchor)
                    .iter()
                    .filter(|word| {
                        words.contains(word.as_str())
                            || word
                                .strip_suffix("ing")
                                .is_some_and(|stem| words.contains(stem))
                    })
                    .count()
            });
            let reference = if prefer_docs && base.starts_with(super::pydantic::docs::ROOT) {
                0.5
            } else {
                0.0
            };
            let score = s
                + 0.3 * support.get(base).copied().unwrap_or_default()
                + 0.25 * matched as f64
                + 0.05 * heading.min(3) as f64
                + reference;
            (score, r)
        })
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.id.cmp(&b.1.id)));
    let mut rows: Vec<_> = ranked.into_iter().map(|(_, r)| r.clone()).collect();
    // Keep every earlier page stable when a larger offset grows the pool.
    if lexical.len() > POOL || dense.len() > POOL {
        let mut seen: HashSet<_> = rows.iter().map(Candidate::key).collect();
        for i in POOL..lexical.len().max(dense.len()) {
            for row in [lexical.get(i), dense.get(i)].into_iter().flatten() {
                if seen.insert(row.key()) {
                    rows.push(row.clone());
                }
            }
        }
    }
    rows
}

fn expand(
    conn: &Connection,
    request: &Retrieval<'_>,
    rows: &mut Vec<Candidate>,
    pages: &[&str],
) -> rusqlite::Result<()> {
    let mut seen: HashSet<_> = rows.iter().map(Candidate::key).collect();
    for base in pages {
        // The half-open URL range includes exactly this page's fragments.
        let mut sql = String::from(
            "SELECT s.id,s.url FROM symbols s INDEXED BY symbols_url WHERE s.url>=? AND s.url<?",
        );
        let mut binds: Vec<Box<dyn rusqlite::ToSql>> =
            vec![Box::new(format!("{base}#")), Box::new(format!("{base}$"))];
        push_filters(
            &mut sql,
            &mut binds,
            request.site,
            request.kind,
            request.category,
        );
        sql.push_str(" ORDER BY s.url,s.id LIMIT ?");
        binds.push(Box::new(SECTION_LIMIT as i64));
        let mut stmt = conn.prepare_cached(&sql)?;
        let siblings = stmt.query_map(rusqlite::params_from_iter(binds.iter()), |r| {
            Ok(Candidate {
                id: r.get(0)?,
                url: r.get(1)?,
            })
        })?;
        for sibling in siblings {
            let sibling = sibling?;
            if seen.insert(sibling.key()) {
                rows.push(sibling);
                if rows.len() == POOL {
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}

pub(super) fn search(
    conn: &Connection,
    request: Retrieval<'_>,
    window: Window,
) -> rusqlite::Result<(Vec<SearchHit>, i64)> {
    let focused = keywords(request.query);
    let lexical = if request.mode == SearchMode::Vector {
        vec![]
    } else {
        lexical_ids(
            conn,
            &fts_query_or(&focused),
            request.site,
            request.kind,
            request.category,
            POOL,
        )?
    };
    let dense = match request.query_vec {
        Some(v) => vector_ids(conn, v, request.site, request.kind, request.category, POOL)?,
        None => vec![],
    };
    let mut rows = rrf(&[(LEXICAL_WEIGHT, &lexical), (1.0, &dense)]);
    let initial = rows.len();
    let mut support = HashMap::new();
    for (i, row) in rows.iter().enumerate() {
        let base = page(&row.url);
        if !base.is_empty() {
            *support.entry(base.to_owned()).or_insert(0.0_f64) += 1.0 / (i + 2) as f64;
        }
    }
    // On dense queries direct section matches already fill the budget.
    // Only use sibling lookups to fill a sparse candidate pool.
    if initial < POOL {
        let mut pages: Vec<_> = support.keys().map(String::as_str).collect();
        pages.sort_by(|a, b| support[*b].total_cmp(&support[*a]).then(a.cmp(b)));
        pages.truncate(PAGE_LIMIT);
        expand(conn, &request, &mut rows, &pages)?;
    }
    let words = terms(&focused);
    let mut stmt =
        conn.prepare_cached("SELECT signature,substr(body,1,2000) FROM symbols WHERE id=?")?;
    let mut scores = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let (title, body): (String, String) =
            stmt.query_row([row.id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let base = page(&row.url);
        let heading = words.intersection(&terms(&title)).count() as f64;
        let body = body.to_ascii_lowercase();
        let text = words.iter().filter(|w| body.contains(w.as_str())).count() as f64;
        let path = words.intersection(&terms(base)).count() as f64;
        let prior = if i < initial {
            3.0 / (1.0 + i as f64 / 6.0)
        } else {
            0.0
        };
        let score = prior
            + 3.0 * support.get(base).copied().unwrap_or_default()
            + 1.4 * heading
            + text
            + path;
        scores.push((score, row.id));
    }
    scores.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let ids: Vec<_> = scores
        .iter()
        .skip(window.offset)
        .take(window.limit)
        .map(|x| x.1)
        .collect();
    Ok((
        hits_by_ids(conn, &ids, request.query, window.output)?,
        scores.len() as i64,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_only_natural_questions() {
        assert!(!is_question("GraphBuilder.run()"));
        assert!(!is_question("docs/ai/graph/"));
        assert!(is_question("How do I resume a workflow"));
        assert_eq!(keywords("How do I resume a workflow"), "resume workflow");
        assert!(!keywords("how can I do that").is_empty());
    }

    #[test]
    fn rank_questions_before_slicing_and_keep_duplicates_out() {
        let rows: Vec<_> = (0..120)
            .map(|id| Candidate {
                id,
                url: format!("https://docs.test/topic{id}#intro"),
            })
            .collect();
        let mut dense = rows.clone();
        dense.reverse();
        let short = rank_question("resume workflow", None, &rows[..POOL], &dense[..POOL]);
        let long = rank_question("resume workflow", None, &rows, &dense);
        assert_eq!(short, long[..short.len()]);
        assert_eq!(
            long.iter()
                .map(Candidate::key)
                .collect::<HashSet<_>>()
                .len(),
            120
        );
        assert_eq!(long.len(), 120);
    }

    #[test]
    fn path_and_sibling_support_help_find_the_right_page() {
        let rows = ["other#intro", "workflow#resume", "workflow#setup"]
            .iter()
            .enumerate()
            .map(|(id, path)| Candidate {
                id: id as i64,
                url: format!("https://example.com/{path}"),
            })
            .collect::<Vec<_>>();
        let ranked = rank_question("resume workflow", None, &rows, &[]);
        assert_eq!(ranked[0], rows[1]);
    }
}
