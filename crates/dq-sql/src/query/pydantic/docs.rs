use crate::query::SearchHit;
use rusqlite::{Connection, OptionalExtension};

pub fn search_partition(site: Option<&str>) -> Option<&str> {
    match site {
        Some("pydantic_all" | "pydantic_ai") => None,
        Some(name) if predicate(name).is_some() => Some("pydantic"),
        _ => site,
    }
}

pub(crate) const CURRENT_REPOS: &[&str] = &[
    "pydantic",
    "jiter",
    "monty",
    "logfire",
    "httpx2",
    "pydantic-ai-blog",
];

// The same predicate must restrict both BM25 and KNN before each candidate limit.
pub(crate) fn predicate(site: &str) -> Option<&'static str> {
    Some(match site {
        "pydantic_all" => {
            static SQL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
            SQL.get_or_init(|| format!("s.repo IN ('{}')", CURRENT_REPOS.join("','")))
        },
        "pydantic_ai" => "((s.repo='pydantic' AND s.category='ai') OR s.repo='pydantic-ai-blog')",
        "pydantic_graph" => "s.repo='pydantic' AND s.category='ai' AND (s.path GLOB 'docs/ai/graph/*' OR s.path GLOB 'docs/ai/api/pydantic_graph/*')",
        "pydantic_harness" => "s.repo='pydantic' AND s.category='ai' AND (s.path='docs/ai/harness' OR s.path GLOB 'docs/ai/harness/*')",
        "pydantic_settings" => "s.repo='pydantic' AND s.category='settings'",
        "pydantic_validation" => "s.repo='pydantic' AND s.category='validation'",
        "pydantic_hub" => "s.repo='pydantic' AND s.category='overview'",
        _ => return None,
    })
}

#[derive(schemars::JsonSchema, serde::Serialize, Debug)]
#[schemars(deny_unknown_fields)]
pub struct Passage {
    pub section_line: usize,
    pub matched_text: bool,
    pub text: String,
    pub clipped: bool,
    pub next_url: Option<String>,
}

fn passage(body: &str, query: &str, next_url: Option<String>) -> Passage {
    let query = query.trim().to_lowercase();
    let terms: Vec<_> = query.split_whitespace().filter(|s| s.len() > 2).collect();
    let mut best = 0;
    let mut start = 0;
    for (i, line) in body.lines().enumerate() {
        let lower = line.to_lowercase().replace("\\_", "_");
        if lower.contains(&query) {
            start = i;
            best = 1;
            break;
        }
        let score = terms.iter().filter(|t| lower.contains(**t)).count();
        if score > best {
            best = score;
            start = i;
        }
    }
    let mut lines = body.lines().skip(start);
    let window = lines.by_ref().take(8).collect::<Vec<_>>().join("\n");
    let text: String = window.chars().take(1600).collect();
    Passage {
        section_line: start + 1,
        matched_text: best > 0,
        clipped: text.len() < window.len() || lines.next().is_some(),
        text,
        next_url,
    }
}

pub fn context(conn: &Connection, hit: &SearchHit, query: &str) -> rusqlite::Result<Passage> {
    let base = hit.url.split('#').next().unwrap_or_default();
    let (id, body): (i64, String) = conn.prepare_cached(
        "SELECT id, body FROM symbols INDEXED BY symbols_url WHERE url=? AND repo=? AND path=? AND kind='doc' AND signature=?"
    )?.query_row((&hit.url, &hit.repo, &hit.path, &hit.signature), |r| Ok((r.get(0)?,r.get(1)?)))?;
    // Publication replaces a page in section order. Only compare IDs within that page.
    let next_url = conn
        .prepare_cached(
            "SELECT url FROM symbols INDEXED BY symbols_url WHERE url>=?1||'#' AND url<?1||'$'
         AND repo=?2 AND path=?3 AND kind='doc' AND id>?4 AND url<>?5 ORDER BY id LIMIT 1",
        )?
        .query_row((base, &hit.repo, &hit.path, id, &hit.url), |r| r.get(0))
        .optional()?;
    Ok(passage(&body, query, next_url))
}

pub fn scope(name: &str) -> Option<&'static str> {
    Some(match name {
        "all" => "pydantic_all",
        "ai" => "pydantic_ai",
        "blog" => "pydantic-ai-blog",
        "graph" => "pydantic_graph",
        "harness" => "pydantic_harness",
        "validation" => "pydantic_validation",
        "settings" => "pydantic_settings",
        "logfire" => "logfire",
        "jiter" => "jiter",
        "monty" => "monty",
        "httpx2" => "httpx2",
        "archive" => "pydantic-archive",
        "dev" => "pydantic-dev",
        _ => return None,
    })
}

pub(crate) const ROOT: &str = "https://pydantic.dev/docs/";

#[derive(schemars::JsonSchema, serde::Serialize, Debug)]
#[schemars(deny_unknown_fields)]
pub struct Branch {
    pub path: String,
    pub sections: i64,
}

type Binds = Vec<Box<dyn rusqlite::ToSql>>;

pub(crate) fn restrict(sql: &mut String, binds: &mut Binds, site: &str) {
    crate::query::push_filters(sql, binds, Some(site), Some("doc"), None);
}

pub fn browse(conn: &Connection, site: &str, path: &str) -> rusqlite::Result<Vec<Branch>> {
    let Some(route) = path.strip_prefix("docs/").filter(|_| path.ends_with('/')) else {
        return Err(rusqlite::Error::InvalidParameterName(path.to_owned()));
    };
    let prefix = format!("{ROOT}{route}");
    // '/' and '0' are adjacent in the URL index's binary collation.
    let end = format!("{}0", prefix.strip_suffix('/').unwrap());
    let mut sql = String::from(
        "SELECT substr(s.url,length(?1)+1,instr(substr(s.url,length(?1)+1),'/')) child, count(*)
         FROM symbols s INDEXED BY symbols_url WHERE s.url>=?1 AND s.url<?2
         AND substr(s.url,length(?1)+1,1)<>'#'",
    );
    let mut binds: Binds = vec![Box::new(prefix), Box::new(end)];
    restrict(&mut sql, &mut binds, site);
    sql.push_str(" GROUP BY child HAVING child<>'' ORDER BY child");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(binds), |r| {
        Ok(Branch {
            path: format!("{path}{}", r.get::<_, String>(0)?),
            sections: r.get(1)?,
        })
    })?;
    rows.collect()
}

pub fn qualified(q: &str) -> Option<(&str, &str)> {
    let q = q.strip_suffix("()").unwrap_or(q);
    let (prefix, name) = q.rsplit_once('.')?;
    q.split('.')
        .all(|part| {
            !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
        .then_some((prefix, name))
}

pub enum Route<'a> {
    Heading,
    Topic,
    Qualified(&'a str),
}

pub fn direct(
    conn: &Connection,
    site: &str,
    q: &str,
    limit: usize,
    offset: usize,
    route: Route<'_>,
) -> rusqlite::Result<(Vec<SearchHit>, i64)> {
    let mut binds: Binds = Vec::new();
    let mut sql;
    let page = q.strip_prefix("docs/");
    if let Some(path) = page {
        let base = format!("{ROOT}{path}");
        sql = String::from(
            "FROM symbols s INDEXED BY symbols_url WHERE s.url>=?1||'#' AND s.url<?1||'$'",
        );
        binds.push(Box::new(base));
    } else if q.starts_with("https://") {
        sql = String::from("FROM symbols s INDEXED BY symbols_url WHERE s.url=?");
        binds.push(Box::new(q.to_owned()));
    } else if matches!(route, Route::Topic) {
        let slug = q
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("-")
            .to_ascii_lowercase();
        sql = String::from("FROM symbols_fts CROSS JOIN symbols s ON s.id=symbols_fts.rowid
          WHERE symbols_fts MATCH ?1 AND s.heading_level=1 AND substr(s.path,-length(?2)-1)='/'||?2");
        binds.push(Box::new(format!(
            "signature: \"{}\"",
            q.replace('"', "\"\"")
        )));
        binds.push(Box::new(slug));
    } else {
        sql = String::from(
            "FROM symbols_fts CROSS JOIN symbols s ON s.id=symbols_fts.rowid
          WHERE symbols_fts MATCH ?1 AND (s.signature=?2 COLLATE NOCASE OR
          substr(s.signature,-length(?2)-3)=' · '||?2 COLLATE NOCASE)",
        );
        binds.push(Box::new(format!(
            "signature: \"{}\"",
            q.replace('"', "\"\"")
        )));
        binds.push(Box::new(q.to_owned()));
    }
    if let Route::Qualified(prefix) = route {
        // A qualified reference is a routing hint. A method may be inherited.
        sql.push_str(" AND s.path LIKE '%/api/%'");
        for segment in prefix.split('.') {
            sql.push_str(" AND instr('/'||replace(replace(lower(s.path),'-',''),'_','')||'/',?)>0");
            binds.push(Box::new(format!(
                "/{}/",
                segment.to_ascii_lowercase().replace('_', "")
            )));
        }
    }
    restrict(&mut sql, &mut binds, site);
    // Count during the same index traversal. Only an empty offset page
    // needs a separate count to distinguish "past the end" from "no hits".
    let count_sql = (offset > 0).then(|| format!("SELECT count(*) {sql}"));
    if page.is_some() || q.starts_with("https://") || matches!(route, Route::Topic) {
        sql.push_str(" ORDER BY s.id");
    } else {
        sql.push_str(
            " ORDER BY (s.path LIKE '%/api/%') DESC,
            (s.signature=?2 OR substr(s.signature,-length(?2)-3)=' · '||?2) DESC,
            (s.signature=?2) DESC, length(s.body) DESC, s.url",
        );
    }
    sql.push_str(" LIMIT ? OFFSET ?");
    binds.push(Box::new(limit as i64));
    binds.push(Box::new(offset as i64));
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT s.repo,s.path,s.lang,s.signature,s.url,s.body,s.kind,count(*) OVER () {sql}"
    ))?;
    let mut total = 0;
    let mut hits = Vec::new();
    let mut rows = stmt.query(rusqlite::params_from_iter(&binds))?;
    while let Some(row) = rows.next()? {
        total = row.get(7)?;
        hits.push(crate::query::hit_from_row(
            row,
            q,
            crate::query::Output::Preview,
        )?);
    }
    if let Some(count_sql) = count_sql.filter(|_| hits.is_empty()) {
        total = conn.query_row(
            &count_sql,
            rusqlite::params_from_iter(&binds[..binds.len() - 2]),
            |r| r.get(0),
        )?;
    }
    Ok((hits, total))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        crate::db::migrate(&db).unwrap();
        for (repo, page, heading) in [
            (
                "pydantic",
                "ai/api/pydantic_graph/graph_builder",
                "GraphBuilder",
            ),
            (
                "pydantic",
                "ai/api/pydantic_graph/graph_builder",
                "run_sync",
            ),
            (
                "pydantic",
                "ai/api/pydantic-ai/agent",
                "pydantic_ai.agent · Agent",
            ),
            ("pydantic", "ai/api/pydantic-ai/agent", "run_sync"),
            ("pydantic", "ai/harness", "Agent"),
            ("pydantic", "ai/harness/memory", "Memory"),
            ("pydantic", "ai/harness-other", "Other"),
            ("pydantic-archive", "validation/2.10", "GraphBuilder"),
            ("jiter", "jiter/python", "Python"),
            ("other", "ai/api/random", "GraphBuilder"),
        ] {
            db.execute(
                "INSERT INTO symbols(repo,path,lang,signature,body,url,kind,category)
                VALUES(?1,?2,'doc',?3,?4,?5,'doc','ai')",
                rusqlite::params![
                    repo,
                    format!("docs/{page}"),
                    heading,
                    format!("Intro\n{heading}\nExample"),
                    format!("{ROOT}{page}/#{heading}")
                ],
            )
            .unwrap();
        }
        db
    }

    #[test]
    fn subtree_and_direct_hits_share_scope() {
        let db = fixture();
        let graph = scope("graph").unwrap();
        let all = scope("all").unwrap();
        let children = browse(&db, all, "docs/").unwrap();
        assert_eq!(children.len(), 2);
        assert_eq!(children[0].path, "docs/ai/");
        assert_eq!(children[0].sections, 7);
        assert_eq!(browse(&db, graph, "docs/ai/").unwrap()[0].sections, 2);
        assert_eq!(
            direct(&db, all, "GraphBuilder", 5, 0, Route::Heading)
                .unwrap()
                .1,
            1
        );
        let (page, total) = direct(
            &db,
            graph,
            "docs/ai/api/pydantic_graph/graph_builder/",
            1,
            0,
            Route::Heading,
        )
        .unwrap();
        assert_eq!(total, 2);
        let passage = context(&db, &page[0], "GraphBuilder").unwrap();
        assert_eq!(passage.section_line, 2);
        assert_eq!(passage.text, "GraphBuilder\nExample");
        let next = passage.next_url.unwrap();
        let (last, _) = direct(&db, graph, &next, 1, 0, Route::Heading).unwrap();
        assert_eq!(last[0].signature, "run_sync");
        assert!(context(&db, &last[0], "run_sync")
            .unwrap()
            .next_url
            .is_none());
        assert_eq!(
            direct(&db, scope("harness").unwrap(), &next, 1, 0, Route::Heading)
                .unwrap()
                .1,
            0
        );
        assert_eq!(
            direct(&db, all, "Agent", 1, 0, Route::Heading).unwrap().0[0].signature,
            "pydantic_ai.agent · Agent"
        );
        let (prefix, name) = qualified("pydantic_ai.Agent.run_sync()").unwrap();
        let (hits, n) = direct(&db, all, name, 5, 0, Route::Qualified(prefix)).unwrap();
        assert_eq!(n, 1);
        assert!(hits[0].path.ends_with("/agent"));
        assert!(qualified("example.com/path").is_none());
        assert!(direct(&db, graph, "GraphBuilder", 1, 1, Route::Heading)
            .unwrap()
            .0
            .is_empty());
    }

    #[test]
    fn bounded_context_preserves_source() {
        let p = passage("First\nrun\\_sync\nlast", "run_sync", None);
        assert!(p.matched_text);
        assert_eq!(p.text, "run\\_sync\nlast");
        let p = passage(&"é".repeat(2000), "missing", None);
        assert!(p.clipped && !p.matched_text);
        assert_eq!(p.text.chars().count(), 1600);
    }
}
