//! A one-hop graph over the same SQLite snapshot as the search. Never persist
//! symbol IDs: replacing a page assigns new ones, including for unchanged headings.
use super::docs;
use crate::query::SearchHit;
#[cfg(test)]
use crate::vectors;
use rusqlite::{params_from_iter, Connection, OptionalExtension, Result, ToSql};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(schemars::JsonSchema, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Relation {
    Inherits,
    Defines,
    MemberOf,
    DependsOn,
    References,
    Example,
    RelatedTo,
    SuggestedBy,
}

#[derive(schemars::JsonSchema, Debug, Serialize)]
#[schemars(deny_unknown_fields)]
pub struct Suggestion {
    pub relation: Relation,
    pub signature: String,
    pub url: String,
    pub via: Vec<String>,
}

#[derive(schemars::JsonSchema, Debug, Serialize)]
#[schemars(deny_unknown_fields)]
pub struct Neighborhood {
    pub source_url: String,
    pub neighbors_used: usize,
    pub suggestions: Vec<Suggestion>,
}

struct Node {
    id: i64,
    title: String,
    level: i64,
    url: String,
    method: bool,
}

fn name(title: &str) -> &str {
    title
        .rsplit(" · ")
        .next()
        .unwrap_or(title)
        .trim_matches('`')
}

fn base(url: &str) -> &str {
    url.split('#').next().unwrap_or_default()
}

fn resolve<'a>(page: &'a [Node], url: &str) -> Option<&'a Node> {
    let Some((_, fragment)) = url.split_once('#') else {
        return page.first();
    };
    if let Some(n) = page.iter().find(|n| n.url == url) {
        return Some(n);
    }
    let (prefix, symbol) = fragment.rsplit_once('.')?;
    let owner = prefix.rsplit('.').next()?;
    let mut parent = "";
    let mut candidates = Vec::new();
    for node in page {
        if node.level <= 3 {
            parent = name(&node.title);
        }
        if name(&node.title) == symbol {
            candidates.push((parent, node));
        }
    }
    if candidates.len() == 1 {
        let (actual, node) = candidates[0];
        if node.method
            && owner.starts_with(char::is_uppercase)
            && actual != owner
            && page.iter().any(|n| n.level == 3 && name(&n.title) == owner)
        {
            return None;
        }
        return Some(candidates[0].1);
    }
    let mut owned = candidates.into_iter().filter(|(p, _)| *p == owner);
    let (_, node) = owned.next()?;
    owned.next().is_none().then_some(node)
}

struct Graph<'a> {
    db: &'a Connection,
    site: &'a str,
    pages: BTreeMap<String, Vec<Node>>,
}

impl Graph<'_> {
    fn page(&mut self, url: &str) -> Result<&[Node]> {
        let key = base(url);
        if !key.starts_with(docs::ROOT) || !key.ends_with('/') {
            return Ok(&[]);
        }
        if !self.pages.contains_key(key) {
            let mut sql = String::from(
                "SELECT s.id,s.signature,s.heading_level,s.url,substr(s.body,1,400)
              FROM symbols s INDEXED BY symbols_url WHERE s.url>=?1||'#' AND s.url<?1||'$'",
            );
            let mut binds: Vec<Box<dyn ToSql>> = vec![Box::new(key.to_owned())];
            docs::restrict(&mut sql, &mut binds, self.site);
            sql.push_str(" ORDER BY s.id");
            let mut stmt = self.db.prepare_cached(&sql)?;
            let nodes = stmt
                .query_map(params_from_iter(binds), |r| {
                    let title: String = r.get(1)?;
                    let body: String = r.get(4)?;
                    let method = body.lines().any(|l| {
                        l.trim_start_matches("async ")
                            .strip_prefix("def ")
                            .is_some_and(|def| def.split(['(', '[']).next() == Some(name(&title)))
                    });
                    Ok(Node {
                        id: r.get(0)?,
                        title,
                        level: r.get(2)?,
                        url: r.get(3)?,
                        method,
                    })
                })?
                .collect::<Result<Vec<_>>>()?;
            self.pages.insert(key.to_owned(), nodes);
        }
        Ok(&self.pages[key])
    }
}

struct Candidate {
    suggestion: Suggestion,
    weight: f64,
    votes: f64,
}

#[derive(Default)]
struct Ranking(BTreeMap<String, Candidate>);

impl Ranking {
    fn add(&mut self, url: &str, title: &str, relation: Relation, weight: f64, via: Option<&str>) {
        let item = self.0.entry(url.to_owned()).or_insert_with(|| Candidate {
            suggestion: Suggestion {
                url: url.to_owned(),
                signature: title.to_owned(),
                relation,
                via: vec![],
            },
            weight: 0.0,
            votes: 0.0,
        });
        if let Some(source) = via {
            if !item.suggestion.via.iter().any(|v| base(v) == base(source)) {
                item.suggestion.via.push(source.to_owned());
                item.votes += weight;
            }
        } else if weight > item.weight {
            item.suggestion.relation = relation;
            item.weight = weight;
        }
    }

    fn finish(mut self, source: &str, body: &str, limit: usize) -> Vec<Suggestion> {
        self.0.remove(source);
        let lower = body.to_lowercase();
        for item in self.0.values_mut() {
            let label = name(&item.suggestion.signature).to_lowercase();
            if matches!(
                item.suggestion.relation,
                Relation::RelatedTo | Relation::SuggestedBy
            ) && label.len() >= 5
                && lower.contains(&label)
            {
                item.weight += 0.55;
            }
        }
        let mut pool: Vec<_> = self.0.into_values().collect();
        let mut seen = BTreeMap::new();
        let mut out = Vec::new();
        // Diminishing returns keep one long member list from burying guides and examples.
        while !pool.is_empty() && out.len() < limit {
            let score = |c: &Candidate| {
                let repeats = seen.get(&c.suggestion.relation).copied().unwrap_or(0);
                (c.weight + c.votes.min(1.2)) / (1.0 + 0.35 * f64::from(repeats))
            };
            let (i, _) = pool
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| {
                    score(a)
                        .total_cmp(&score(b))
                        .then_with(|| b.suggestion.url.cmp(&a.suggestion.url))
                })
                .unwrap();
            let c = pool.swap_remove(i);
            *seen.entry(c.suggestion.relation).or_insert(0) += 1;
            out.push(c.suggestion);
        }
        out
    }
}

fn links<'a>(body: &'a str, source: &'a str) -> impl Iterator<Item = String> + 'a {
    body.split("](")
        .skip(1)
        .filter_map(|tail| tail.split_once(')').map(|(url, _)| url))
        .filter(|url| url.len() <= 1024 && !url.contains(char::is_whitespace))
        .filter_map(move |url| {
            if url.starts_with('#') {
                Some(format!("{}{url}", base(source)))
            } else if url.starts_with(docs::ROOT) {
                Some(url.to_owned())
            } else {
                None
            }
        })
}

fn identifier(s: &str) -> bool {
    !s.is_empty() && s.len() <= 100 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn python(body: &str) -> impl Iterator<Item = &str> {
    body.split("```python\n")
        .skip(1)
        .map(|s| s.split("```").next().unwrap_or_default())
}

fn dependencies(body: &str) -> impl Iterator<Item = (&str, Relation)> {
    let bases = body
        .lines()
        .filter_map(|l| l.strip_prefix("**Bases:** "))
        .flat_map(|s| s.split('`').skip(1).step_by(2))
        .filter_map(|s| s.split('[').next())
        .map(|s| (s, Relation::Inherits));
    let imports = python(body)
        .flat_map(str::lines)
        .filter_map(|line| line.trim().strip_prefix("from "))
        .filter_map(|line| line.split_once(" import "))
        .filter(|(module, _)| {
            matches!(
                module.split('.').next(),
                Some(
                    "pydantic"
                        | "pydantic_ai"
                        | "pydantic_graph"
                        | "pydantic_settings"
                        | "pydantic_ai_harness"
                        | "pydantic_evals"
                )
            )
        })
        .flat_map(|(_, list)| list.split(','))
        .filter_map(|s| s.split_whitespace().next())
        .map(|s| (s, Relation::DependsOn));
    bases
        .chain(imports)
        .filter(|(s, _)| identifier(s) && !matches!(*s, "Generic" | "ABC" | "Protocol"))
}

fn examples(db: &Connection, site: &str, symbol: &str, ranking: &mut Ranking) -> Result<()> {
    if !identifier(symbol) || !symbol.starts_with(char::is_uppercase) {
        return Ok(());
    }
    let mut sql = String::from(
        "SELECT s.url,s.signature,s.body FROM symbols_fts
        CROSS JOIN symbols s ON s.id=symbols_fts.rowid WHERE symbols_fts MATCH ?
        AND s.path NOT LIKE '%/api/%' AND instr(s.body,'```python')>0",
    );
    let mut binds: Vec<Box<dyn ToSql>> = vec![Box::new(format!("\"{symbol}\""))];
    docs::restrict(&mut sql, &mut binds, site);
    sql.push_str(" ORDER BY bm25(symbols_fts,10,1),s.id LIMIT 24");
    let mut stmt = db.prepare(&sql)?;
    let mut rows = stmt.query(params_from_iter(binds))?;
    let mut rank = 0;
    while let Some(r) = rows.next()? {
        let body: String = r.get(2)?;
        if python(&body).any(|code| {
            code.split(|c: char| !c.is_alphanumeric() && c != '_')
                .any(|s| s == symbol)
        }) {
            ranking.add(
                &r.get::<_, String>(0)?,
                &r.get::<_, String>(1)?,
                Relation::Example,
                1.65 / (1.0 + 0.1 * rank as f64),
                None,
            );
            rank += 1;
        }
    }
    Ok(())
}

fn members(page: &[Node], pos: usize, ranking: &mut Ranking) {
    let src = &page[pos];
    if src.level == 3 {
        let methods = page[pos + 1..]
            .iter()
            .take_while(|n| n.level > 3)
            .filter(|n| n.method && !name(&n.title).starts_with('_'));
        for (rank, node) in methods.enumerate() {
            ranking.add(
                &node.url,
                &node.title,
                Relation::Defines,
                1.9 / (1.0 + 0.035 * rank as f64),
                None,
            );
        }
    } else if src.method {
        if let Some(owner) = page[..pos]
            .iter()
            .rev()
            .find(|n| n.level <= 3)
            .filter(|n| n.level == 3)
        {
            ranking.add(&owner.url, &owner.title, Relation::MemberOf, 2.5, None);
        }
    }
}

fn predict(graph: &mut Graph<'_>, id: i64, source: &str, ranking: &mut Ranking) -> Result<usize> {
    let vector: Option<Vec<u8>> = graph
        .db
        .query_row(
            "SELECT embedding FROM symbols_vec WHERE rowid=?",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(vector) = vector else { return Ok(0) };
    let mut stmt = graph
        .db
        .prepare("SELECT url,signature,body FROM symbols WHERE id=? AND kind='doc'")?;
    let mut used = 0;
    for (neighbor, distance) in
        crate::query::nearest(graph.db, &vector, Some(graph.site), None, 16)?
    {
        if id == neighbor || !distance.is_finite() || distance > 0.6 {
            continue;
        }
        let (url, title, body): (String, String, String) =
            stmt.query_row([neighbor], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        if url == source
            || !url.starts_with(docs::ROOT)
            || matches!(title.as_str(), "Returns" | "Parameters" | "Attributes")
        {
            continue;
        }
        let similarity = 1.0 - distance;
        ranking.add(&url, &title, Relation::RelatedTo, 1.4 * similarity, None);
        // Nonparametric link prediction. A neighboring page casts at most one
        // similarity-weighted vote per destination, even with repeated links.
        if base(&url) != base(source) {
            for link in links(&body, &url).take(6) {
                if let Some(target) = resolve(graph.page(&link)?, &link) {
                    ranking.add(
                        &target.url,
                        &target.title,
                        Relation::SuggestedBy,
                        similarity,
                        Some(&url),
                    );
                }
            }
        }
        used += 1;
        if used == 8 {
            break;
        }
    }
    Ok(used)
}

pub fn recommend(
    db: &Connection,
    site: &str,
    hit: &SearchHit,
    limit: usize,
) -> Result<Neighborhood> {
    let mut graph = Graph {
        db,
        site,
        pages: BTreeMap::new(),
    };
    let mut ranking = Ranking::default();
    let page = graph.page(&hit.url)?;
    let pos = page
        .iter()
        .position(|n| n.url == hit.url)
        .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    let id = page[pos].id;
    let body: String = db.query_row("SELECT body FROM symbols WHERE id=?", [id], |r| r.get(0))?;
    if hit.path.contains("/api/") {
        members(page, pos, &mut ranking);
        examples(db, site, name(&hit.signature), &mut ranking)?;
    }
    for (rank, link) in links(&body, &hit.url).take(24).enumerate() {
        if let Some(target) = resolve(graph.page(&link)?, &link) {
            let relation = if target.url.contains("/examples/") {
                Relation::Example
            } else {
                Relation::References
            };
            ranking.add(
                &target.url,
                &target.title,
                relation,
                2.2 / (1.0 + 0.09 * rank as f64),
                None,
            );
        }
    }
    let mut seen = BTreeSet::new();
    for (symbol, relation) in dependencies(&body).filter(|(s, _)| seen.insert(*s)).take(8) {
        let (matches, total) = docs::direct(db, site, symbol, 12, 0, docs::Route::Heading)?;
        if total > 12 {
            continue;
        }
        let mut api = matches
            .iter()
            .filter(|h| h.path.contains("/api/") && name(&h.signature) == symbol);
        if let Some(target) = api.next().filter(|_| api.next().is_none()) {
            let weight = if relation == Relation::Inherits {
                2.6
            } else {
                1.45
            };
            ranking.add(&target.url, &target.signature, relation, weight, None);
        }
    }
    let neighbors_used = predict(&mut graph, id, &hit.url, &mut ranking)?;
    Ok(Neighborhood {
        source_url: hit.url.clone(),
        neighbors_used,
        suggestions: ranking.finish(&hit.url, &body, limit),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    fn add(
        db: &Connection,
        page: &str,
        anchor: &str,
        title: &str,
        level: i64,
        body: &str,
    ) -> String {
        let url = format!("{}ai/{page}/#{anchor}", docs::ROOT);
        db.execute(
            "INSERT INTO symbols(repo,path,signature,body,url,heading_level,kind,category)
         VALUES('pydantic',?1,?2,?3,?4,?5,'doc','ai')",
            rusqlite::params![format!("docs/ai/{page}"), title, body, url, level],
        )
        .unwrap();
        url
    }

    fn graph(db: &Connection, scope: &str, url: &str) -> Neighborhood {
        let site = docs::scope(scope).unwrap();
        let (hits, _) = docs::direct(db, site, url, 1, 0, docs::Route::Heading).unwrap();
        recommend(db, site, &hits[0], 12).unwrap()
    }

    #[test]
    fn qualified_methods_respect_owner_scope_and_deletions() {
        let db = Connection::open_in_memory().unwrap();
        db::migrate(&db).unwrap();
        let api = "api/pydantic_graph/builder";
        let class = add(&db, api, "builder", "Builder", 3, "### Builder");
        add(&db, api, "name", "name", 5, "##### name");
        let method = add(&db, api, "build", "build", 5, "def build(self):");
        add(&db, api, "other", "Other", 3, "### Other");
        add(&db, api, "build-1", "build", 5, "def build(self):");
        let guide=add(&db,"harness","harness","Harness",1,&format!(
            "[build]({}#pkg.Builder.build) [ambiguous]({}#pkg.build) [extra](#extra) [outside](https://example.org/)",base(&class),base(&class)));
        let next = add(&db, "harness", "extra", "Extra", 2, "another section");
        let edges = graph(&db, "ai", &guide).suggestions;
        assert_eq!(edges.len(), 2);
        assert_eq!(edges[0].url, method);
        assert_eq!(graph(&db, "harness", &guide).suggestions[0].url, next);
        let edges = graph(&db, "graph", &class).suggestions;
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].relation, Relation::Defines);
        assert_eq!(edges[0].url, method);
        assert_eq!(graph(&db, "graph", &method).suggestions[0].url, class);
        db.execute("DELETE FROM symbols WHERE url=?", [method])
            .unwrap();
        let mut graph_after_delete = Graph {
            db: &db,
            site: "pydantic_ai",
            pages: BTreeMap::new(),
        };
        let link = format!("{}#pkg.Builder.build", base(&class));
        assert!(resolve(graph_after_delete.page(&link).unwrap(), &link).is_none());
        db.execute("DELETE FROM symbols WHERE path LIKE '%/api/%'", [])
            .unwrap();
        assert_eq!(graph(&db, "ai", &guide).suggestions.len(), 1);
    }

    fn embed(db: &Connection, url: &str, axis: usize) {
        let mut embedding = vec![0.0; vectors::DIM];
        embedding[axis] = 1.0;
        db.execute("INSERT INTO symbols_vec(rowid,repo,embedding) SELECT id,repo,? FROM symbols WHERE url=?",
            rusqlite::params![vectors::to_blob(&embedding),url]).unwrap();
    }

    #[test]
    fn neighboring_pages_vote_once_and_never_cross_scope() {
        let db = Connection::open_in_memory().unwrap();
        db::migrate(&db).unwrap();
        let seed = add(&db, "graph/a", "a", "Seed", 1, "No links");
        let target = add(&db, "graph/b", "b", "Result", 1, "Target");
        let body = format!("[one]({target}) [two]({target})");
        let a = add(&db, "graph/c", "c", "Peer", 1, &body);
        let b = add(&db, "graph/d", "d", "Second", 1, &body);
        let other = add(&db, "harness", "other", "Invisible", 1, &body);
        let unrelated = add(&db, "graph/e", "e", "Far", 1, &body);
        for url in [&seed, &a, &b, &other] {
            embed(&db, url, 0);
        }
        embed(&db, &unrelated, 1);
        let g = graph(&db, "graph", &seed);
        assert_eq!(g.neighbors_used, 2);
        assert_eq!(g.suggestions.len(), 3);
        let prediction = g.suggestions.iter().find(|s| s.url == target).unwrap();
        assert_eq!(prediction.relation, Relation::SuggestedBy);
        assert_eq!(prediction.via.len(), 2);
        assert!(prediction.via.contains(&a) && prediction.via.contains(&b));
        db.execute(
            "UPDATE symbols SET body='edited' WHERE url=?",
            [seed.clone()],
        )
        .unwrap();
        assert!(graph(&db, "graph", &seed).suggestions.is_empty());
    }
}
