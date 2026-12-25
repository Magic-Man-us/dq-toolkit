use super::{search_window, SearchHit, SearchMode, Window};
use crate::{
    records::{self, Result},
    rerank,
};
use rusqlite::Connection;

pub(crate) struct Retrieval<'a> {
    pub hierarchical: bool,
    pub query: &'a str,
    pub query_vec: Option<&'a [f32]>,
    pub mode: SearchMode,
    pub site: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub category: Option<&'a str>,
}

impl Retrieval<'_> {
    // Rank the same prefix for every overlapping page so pagination cannot
    // repeat or skip rows when feedback moves a hit across a page boundary.
    pub(crate) fn ranked(
        mut self,
        index: &Connection,
        mut page: Window,
        rerank_docs: bool,
        task: Option<(&Connection, &str)>,
    ) -> Result<(Vec<SearchHit>, i64)> {
        if self.hierarchical {
            if self.kind == Some("code") {
                return Err("hierarchical retrieval requires documentation".into());
            }
            self.kind = Some("doc");
            self.hierarchical = self.query.split_whitespace().nth(1).is_some();
        }
        page.limit = page.limit.clamp(1, 50);
        let feedback = match task {
            Some((db, name))
                if page.offset < records::FEEDBACK_DEPTH && records::has_feedback(db, name)? =>
            {
                task
            }
            _ => None,
        };
        let depth = if rerank_docs && self.kind != Some("code") {
            rerank::DEPTH
        } else if feedback.is_some() {
            records::FEEDBACK_DEPTH
        } else {
            0
        };
        if page.offset >= depth {
            return Ok(search_window(index, self, page, rerank_docs)?);
        }
        let query = self.query;
        let prefix = Window {
            limit: (page.offset + page.limit).max(depth),
            offset: 0,
            ..page
        };
        let (mut hits, total) = search_window(index, self, prefix, rerank_docs)?;
        if rerank_docs {
            rerank::rerank(query, &mut hits);
        }
        if let Some((db, name)) = feedback {
            records::apply_feedback(index, db, name, query, &mut hits)?;
        }
        Ok((
            hits.into_iter()
                .skip(page.offset)
                .take(page.limit)
                .collect(),
            total,
        ))
    }
}
