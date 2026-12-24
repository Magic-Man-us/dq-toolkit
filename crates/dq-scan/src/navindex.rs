use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum DefKind {
    Function,
    Method,
    Class,
    Constant,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct DefEntry {
    pub name: String,
    pub path: String,
    pub line: usize,
    pub end_line: usize,
    pub kind: DefKind,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct RefEntry {
    pub name: String,
    pub path: String,
    pub line: usize,
    pub col: usize,
}

/// Structured per-symbol detail, parallel to a Shard's `records` (same index).
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct SymbolMeta {
    pub name: String, // symbol name, e.g. "Widget" / "Widget.run" (edge endpoint key)
    pub symbol_kind: String, // "function" | "method" | "class" | "constant"
    pub container: Option<String>, // enclosing class for methods
    pub line: usize,
    pub end_line: usize,
    pub meta_json: Option<String>, // {"params":[{name,type}],"returns":..,"decorators":[..],"is_async":bool}
}

/// A relationship between two symbols (resolved to ids at index time).
#[derive(Serialize, Deserialize, Clone)]
pub struct EdgeEntry {
    #[serde(default)]
    pub path: String,
    pub src_name: String,
    pub dst_name: String,
    pub kind: String, // "inherits" | "contains"
}
