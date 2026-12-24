//! File-scoped edge resolution shared by full and incremental indexers.
use std::collections::HashMap;

type Names = HashMap<String, Option<i64>>;

/// A repeated definition becomes ambiguous instead of replacing a previous ID.
#[derive(Default)]
pub struct Symbols {
    files: HashMap<String, Names>,
    global: Names,
}

impl Symbols {
    /// Register one qualified definition in the current repository.
    pub fn add(&mut self, path: &str, name: &str, id: i64) {
        let file = self.files.entry(path.to_owned()).or_default();
        for names in [file, &mut self.global] {
            names
                .entry(name.to_owned())
                .and_modify(|v| *v = None)
                .or_insert(Some(id));
        }
    }

    /// Resolve a source or contained name strictly in its defining file.
    pub fn local(&self, path: &str, name: &str) -> Option<i64> {
        self.files.get(path)?.get(name).copied().flatten()
    }

    /// Only non-containment edges may point to an unambiguous external target.
    pub fn destination(&self, path: &str, name: &str, kind: &str) -> Option<i64> {
        self.local(path, name).or_else(|| {
            if kind == "contains" {
                None
            } else {
                self.global.get(name).copied().flatten()
            }
        })
    }
}
