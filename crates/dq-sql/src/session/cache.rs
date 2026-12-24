use super::{Page, Search};
use crate::records::Result;
use rusqlite::Connection;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const MAX_ENTRIES: usize = 64;
const READER_ENTRIES: usize = 16;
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
        // Recency order changes on hits. Age is still measured from insertion.
        let now = Instant::now();
        self.entries
            .retain(|e| now.duration_since(e.inserted) < TTL);
        Ok(())
    }
    pub(super) fn lookup(&mut self, request: &Search) -> Option<Page> {
        let pos = self.entries.iter().rposition(|e| &e.request == request)?;
        if pos + 1 != self.entries.len() {
            let entry = self.entries.remove(pos)?;
            self.entries.push_back(entry);
        }
        Some(self.entries.back()?.page.clone())
    }

    pub(super) fn insert(&mut self, request: &Search, page: &Page) {
        let (slots, bytes) = if self.cache_full {
            (READER_ENTRIES, 128 * 1024)
        } else {
            (MAX_ENTRIES, MAX_ENTRY_BYTES)
        };
        if request.task.is_some()
            || (request.full && !self.cache_full)
            || request.query.len() > if self.cache_full { 4096 } else { 2048 }
            || serde_json::to_writer(super::Budget(bytes), &(request, &page.hits)).is_err()
        {
            return;
        }
        while self.entries.len() >= slots {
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
    fn reader_promotes_hot_pages_without_extending_expiry() {
        let db = Connection::open_in_memory().unwrap();
        let mut cache = Cache {
            cache_full: true,
            ..Default::default()
        };
        cache.refresh(&db).unwrap();
        let key = |i: usize| Search {
            query: i.to_string(),
            full: true,
            ..request()
        };
        for i in 0..READER_ENTRIES {
            cache.insert(&key(i), &page());
        }
        assert!(cache.lookup(&key(0)).is_some());
        cache.insert(&key(READER_ENTRIES), &page());
        assert!(cache.lookup(&key(1)).is_none());
        assert!(cache.lookup(&key(0)).is_some());
        cache.entries.back_mut().unwrap().inserted -= TTL;
        cache.refresh(&db).unwrap();
        assert!(cache.lookup(&key(0)).is_none());
        assert!(cache.lookup(&key(2)).is_some());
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
