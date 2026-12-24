use super::{Page, Search};
use crate::records::Result;
use rusqlite::Connection;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const MAX_ENTRIES: usize = 64;
const MAX_ENTRY_BYTES: usize = 64 * 1024;
const TTL: Duration = Duration::from_secs(60);
struct Entry {
    request: Search,
    page: Page,
    inserted: Instant,
}

#[derive(Default)]
pub(super) struct Cache {
    version: Option<i64>,
    entries: VecDeque<Entry>,
    pub(super) cache_full: bool,
}
impl Cache {
    pub(super) fn refresh(&mut self, index: &Connection) -> Result<()> {
        // Compare versions only on the same connection, inside the request snapshot.
        let version = index.query_row("PRAGMA data_version", [], |r| r.get(0))?;
        if self.version != Some(version) {
            self.entries.clear();
            self.version = Some(version);
        }
        while self
            .entries
            .front()
            .is_some_and(|e| e.inserted.elapsed() >= TTL)
        {
            self.entries.pop_front();
        }
        Ok(())
    }
    pub(super) fn lookup(&self, request: &Search) -> Option<Page> {
        let entry = self.entries.iter().rev().find(|e| &e.request == request)?;
        Some(entry.page.clone())
    }

    pub(super) fn insert(&mut self, request: &Search, page: &Page) {
        if request.task.is_some()
            || (request.full && !self.cache_full)
            || request.query.len() > 2048
            || serde_json::to_vec(&(request, &page.hits))
                .map_or(true, |bytes| bytes.len() > MAX_ENTRY_BYTES)
        {
            return;
        }
        if self.entries.len() == MAX_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back(Entry {
            request: request.clone(),
            page: page.clone(),
            inserted: Instant::now(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::SearchMode;
    use serde_json::json;

    fn request() -> Search {
        serde_json::from_value(json!({"query":"first","site":"manual"})).unwrap()
    }
    fn page() -> Page {
        Page {
            hits: vec![],
            total: 0,
            mode: SearchMode::Lexical,
            note: None,
            cached: false,
        }
    }

    #[test]
    fn cache_distinguishes_filters_and_expires() {
        let db = Connection::open_in_memory().unwrap();
        let mut cache = Cache::default();
        cache.refresh(&db).unwrap();
        let q = request();
        cache.insert(&q, &page());
        assert!(cache.lookup(&q).is_some());
        assert!(cache
            .lookup(&Search {
                rerank: true,
                ..request()
            })
            .is_none());
        assert!(cache
            .lookup(&Search {
                site: None,
                ..request()
            })
            .is_none());
        assert!(cache
            .lookup(&Search {
                offset: Some(1),
                ..request()
            })
            .is_none());
        cache.entries[0].inserted -= TTL;
        cache.refresh(&db).unwrap();
        assert!(cache.lookup(&q).is_none());
    }

    #[test]
    fn cache_rejects_private_ranking_full_bodies_and_oversized_entries() {
        let mut c = Cache::default();
        for q in [
            Search {
                task: Some("guide".into()),
                ..request()
            },
            Search {
                full: true,
                ..request()
            },
            Search {
                category: Some("x".repeat(MAX_ENTRY_BYTES)),
                ..request()
            },
        ] {
            c.insert(&q, &page());
            assert!(c.entries.is_empty());
        }
        for n in 0..=MAX_ENTRIES {
            c.insert(
                &Search {
                    query: n.to_string(),
                    ..request()
                },
                &page(),
            );
        }
        assert_eq!(c.entries.len(), MAX_ENTRIES);
        assert_eq!(c.entries.front().unwrap().request.query, "1");
    }
}
