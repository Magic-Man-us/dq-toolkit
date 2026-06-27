use crate::navindex::{DefEntry, RefEntry};
use dq_engine::DocRecord;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize)]
pub struct Shard {
    pub git_remote: Option<String>,
    #[serde(default)]
    pub root: PathBuf,
    pub records: Vec<DocRecord>,
    #[serde(default)]
    pub defs: Vec<DefEntry>,
    #[serde(default)]
    pub refs: Vec<RefEntry>,
    #[serde(default)]
    pub metas: Vec<crate::navindex::SymbolMeta>,
    #[serde(default)]
    pub edges: Vec<crate::navindex::EdgeEntry>,
}
