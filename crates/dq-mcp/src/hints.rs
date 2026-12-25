//! Best-effort scheduling hints. Never send requests or save tool arguments,
//! snippets, anchors, local paths, or query text. Readers validate against the catalog.
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;

const BATCH: usize = 20;
const MAX_PAGES: usize = 64;
const SLOTS: u32 = 64;
const ROOT: &str = "https://pydantic.dev/docs/";

fn page(hit: &Value) -> Option<&str> {
    if hit.get("lang")?.as_str()? != "doc" {
        return None;
    }
    let url = hit.get("url")?.as_str()?;
    let url = url.split_once('#').map_or(url, |(base, _)| base);
    let url = url.strip_suffix("index.md").unwrap_or(url);
    let route = url.strip_prefix(ROOT)?;
    if url.len() > 512 || !url.ends_with('/') {
        return None;
    }
    // Match the publisher's route grammar, including the docs root.
    for segment in route.split_terminator('/') {
        if matches!(segment, "" | "." | "..")
            || !segment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        {
            return None;
        }
    }
    Some(url)
}

#[derive(Default)]
pub struct Hints {
    folder: Option<PathBuf>,
    pages: BTreeSet<String>,
    calls: usize,
    slot: u32,
}

impl Hints {
    pub fn local() -> Self {
        let path = |name| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let data = path("XDG_DATA_HOME").or_else(|| path("HOME").map(|p| p.join(".local/share")));
        Self {
            folder: data.map(|p| p.join("dq/hints")),
            slot: std::process::id() % SLOTS,
            ..Self::default()
        }
    }

    pub fn record(&mut self, tool: &str, response: &Value) {
        if !matches!(
            tool,
            "search_index" | "scan_pydantic" | "search_pydantic" | "get_record" | "get_records"
        ) {
            return;
        }
        self.calls += 1;
        if let Some(rows) = response.get("results").and_then(Value::as_array) {
            for hit in rows {
                if self.pages.len() >= MAX_PAGES {
                    break;
                }
                if let Some(url) = page(hit) {
                    if !self.pages.contains(url) {
                        self.pages.insert(url.to_owned());
                    }
                }
            }
        }
    }

    // Publish at the batch boundary and flush the last partial batch on shutdown.
    pub fn flush_due(&mut self) {
        if self.calls >= BATCH {
            self.flush();
        }
    }

    pub fn flush(&mut self) {
        self.calls = 0;
        if !self.pages.is_empty() {
            // Dropping a hint under contention or I/O failure is safe. Ordinary
            // background verification does not depend on the hint buffer.
            let _ = self.publish();
            self.pages.clear();
            self.slot = (self.slot + 1) % SLOTS;
        }
    }

    fn publish(&self) -> io::Result<()> {
        let Some(dir) = &self.folder else {
            return Ok(());
        };
        fs::create_dir_all(dir)?;
        let temp = dir.join(format!(".mcp-{}.tmp", self.slot));
        let dest = dir.join(format!("mcp-{}.json", self.slot));
        let mut options = fs::OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.write(true).create_new(true).open(&temp)?;
        let result = file.write_all(&serde_json::to_vec(&self.pages)?);
        drop(file);
        if let Err(err) = result.and_then(|_| fs::rename(&temp, &dest)) {
            let _ = fs::remove_file(temp);
            return Err(err);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_canonical_doc_pages_survive() {
        for path in ["ai/", "", "validation/2.10/api/pydantic_settings/"] {
            let url = format!("{ROOT}{path}");
            let row = json!({"lang":"doc","url":format!("{url}index.md#private")});
            assert_eq!(page(&row), Some(url.as_str()));
        }
        for url in [
            "https://pydantic.dev/docs/../",
            "https://pydantic.dev/docs/ai/?private/",
            "https://pydantic.dev/docs/ai%2f/",
            "https://pydantic.dev/docs//",
            "https://pydantic.dev/docs/ai\\foo/",
            "https://other.test/docs/ai/",
            "https://pydantic.dev.example/docs/ai/",
            "http://pydantic.dev/docs/ai/",
            "/home/user/private.rs#L10",
        ] {
            assert!(page(&json!({"lang":"doc","url":url})).is_none(), "{url}");
        }
        assert!(page(&json!({"lang":"rust","url":ROOT})).is_none());
    }

    #[test]
    fn bounded_deduplicated_batches_and_exit_flush() {
        let dir = std::env::temp_dir().join(format!("dq-hints-{}", std::process::id()));
        let mut hints = Hints {
            folder: Some(dir.clone()),
            ..Hints::default()
        };
        let hit = json!({"results":[
            {"lang":"doc","url":format!("{ROOT}ai/#x"),"body":"private"},
            {"lang":"doc","url":format!("{ROOT}ai/#y"),"snippet":"private"}
        ]});
        hints.record("grep_source", &hit);
        for _ in 1..BATCH {
            hints.record("search_index", &hit);
            hints.flush_due();
        }
        assert!(!dir.exists());
        hints.record("get_record", &hit);
        hints.flush_due();
        let read = |n| -> Vec<String> {
            serde_json::from_slice(&fs::read(dir.join(format!("mcp-{n}.json"))).unwrap()).unwrap()
        };
        assert_eq!(read(0), [format!("{ROOT}ai/")]);
        for i in 0..MAX_PAGES + 2 {
            hints.record(
                "get_records",
                &json!({"results":[{"lang":"doc","url":format!("{ROOT}{i}/")}]}),
            );
        }
        hints.flush();
        assert_eq!(read(1).len(), MAX_PAGES);
        for _ in 0..SLOTS {
            hints.record("search_index", &hit);
            hints.flush();
        }
        assert_eq!(fs::read_dir(&dir).unwrap().count(), SLOTS as usize);
        assert_eq!(read(1), [format!("{ROOT}ai/")]);
        fs::remove_dir_all(dir).unwrap();
    }
}
