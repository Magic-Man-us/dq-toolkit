use crate::walk;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

#[derive(Serialize, Clone)]
pub struct Hit {
    pub repo: String,
    pub path: String,
    pub line: usize,
    pub col: usize,
    pub text: String,
}

struct Candidate {
    repo: String,
    abs: PathBuf,
    rel: String,
}

fn candidates(
    roots: &[(String, String)],
    lang: Option<&str>,
    site: Option<&str>,
) -> Vec<Candidate> {
    let mut out = Vec::new();
    for (repo, root) in roots {
        if let Some(s) = site {
            if s != repo {
                continue;
            }
        }
        let root_path = Path::new(root);
        for abs in walk::list_source_files(root_path) {
            let ext = abs.extension().and_then(|e| e.to_str()).unwrap_or("");
            if let Some(l) = lang {
                if !walk::ext_matches_lang(ext, l) {
                    continue;
                }
            }
            let rel = abs
                .strip_prefix(root_path)
                .unwrap_or(&abs)
                .display()
                .to_string();
            out.push(Candidate {
                repo: repo.clone(),
                abs,
                rel,
            });
        }
    }
    out
}

fn parallel<F>(files: Vec<Candidate>, limit: usize, per_file: F) -> Vec<Hit>
where
    F: Fn(&Candidate, &mut Vec<Hit>) + Sync,
{
    if files.is_empty() {
        return Vec::new();
    }
    let n = crate::default_workers();
    let chunk_size = files.len().div_ceil(n);
    let seen = AtomicUsize::new(0);
    let per_file = &per_file;
    let seen = &seen;
    let mut hits: Vec<Hit> = std::thread::scope(|scope| {
        let handles: Vec<_> = files
            .chunks(chunk_size)
            .map(|chunk| {
                scope.spawn(move || {
                    let mut local: Vec<Hit> = Vec::new();
                    for cand in chunk {
                        if seen.load(Ordering::Relaxed) >= limit {
                            break;
                        }
                        let before = local.len();
                        per_file(cand, &mut local);
                        seen.fetch_add(local.len() - before, Ordering::Relaxed);
                    }
                    local
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect()
    });
    hits.truncate(limit);
    hits
}

pub fn grep(
    roots: &[(String, String)],
    pattern: &str,
    lang: Option<&str>,
    site: Option<&str>,
    limit: usize,
) -> Result<Vec<Hit>, regex::Error> {
    let re = regex::Regex::new(pattern)?;
    let files = candidates(roots, lang, site);
    Ok(parallel(files, limit, |cand, out| {
        let content = match std::fs::read_to_string(&cand.abs) {
            Ok(c) => c,
            Err(_) => return,
        };
        for (i, line) in content.lines().enumerate() {
            if let Some(m) = re.find(line) {
                out.push(Hit {
                    repo: cand.repo.clone(),
                    path: cand.rel.clone(),
                    line: i + 1,
                    col: m.start() + 1,
                    text: line.trim().to_string(),
                });
            }
        }
    }))
}

pub fn ast(
    roots: &[(String, String)],
    query_src: &str,
    lang: &str,
    site: Option<&str>,
    limit: usize,
) -> Result<Vec<Hit>, String> {
    let language: tree_sitter::Language = match lang {
        "python" => tree_sitter_python::LANGUAGE.into(),
        "rust" => tree_sitter_rust::LANGUAGE.into(),
        "typescript" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        "javascript" => tree_sitter_javascript::LANGUAGE.into(),
        "go" => tree_sitter_go::LANGUAGE.into(),
        other => {
            return Err(format!(
                "unsupported --lang '{other}' (python|rust|typescript|javascript|go)"
            ))
        }
    };
    // Compile the query once and share it (immutable) across worker threads —
    // QueryCursor is the per-file mutable object, not Query. Previously this was
    // validated here and then recompiled for every file, which is not cheap.
    let query =
        Query::new(&language, query_src).map_err(|e| format!("invalid tree-sitter query: {e}"))?;
    let files = candidates(roots, Some(lang), site);
    let language = &language;
    let query = &query;
    Ok(parallel(files, limit, move |cand, out| {
        let source = match std::fs::read(&cand.abs) {
            Ok(s) => s,
            Err(_) => return,
        };
        let mut parser = Parser::new();
        if parser.set_language(language).is_err() {
            return;
        }
        let tree = match parser.parse(&source, None) {
            Some(t) => t,
            None => return,
        };
        let mut cursor = QueryCursor::new();
        let mut matches = cursor.matches(query, tree.root_node(), source.as_slice());
        while let Some(m) = matches.next() {
            for cap in m.captures() {
                let node = cap.node;
                let pos = node.start_position();
                let text = node
                    .utf8_text(&source)
                    .unwrap_or("")
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim();
                out.push(Hit {
                    repo: cand.repo.clone(),
                    path: cand.rel.clone(),
                    line: pos.row + 1,
                    col: pos.column + 1,
                    text: text.to_string(),
                });
            }
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (std::path::PathBuf, Vec<(String, String)>) {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("dqraw_{}_{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = dir.join("widget");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(
            repo.join("src/lib.rs"),
            "pub fn alpha() -> u8 {\n    42\n}\n",
        )
        .unwrap();
        (
            dir,
            vec![("widget".to_string(), repo.display().to_string())],
        )
    }

    #[test]
    fn grep_finds_regex_matches() {
        let (dir, roots) = fixture();
        let hits = grep(&roots, r"pub fn \w+", Some("rust"), None, 50).unwrap();
        assert!(hits.iter().any(|h| h.path == "src/lib.rs" && h.line == 1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ast_finds_function_items() {
        let (dir, roots) = fixture();
        let hits = ast(&roots, "(function_item) @f", "rust", None, 50).unwrap();
        assert!(hits.iter().any(|h| h.path == "src/lib.rs"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
