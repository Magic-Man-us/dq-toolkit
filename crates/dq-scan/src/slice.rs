use crate::navindex::{DefEntry, DefKind, EdgeEntry, SymbolMeta};
use crate::schema::ModuleEntry;
use dq_engine::DocRecord;

const HEADING_TOP: i32 = 2;
const HEADING_METHOD: i32 = 3;

enum SymbolKind<'a> {
    Function {
        params: &'a [crate::schema::ParamEntry],
        returns: &'a Option<String>,
        is_async: bool,
        decorators: &'a [String],
    },
    Class {
        bases: &'a [String],
    },
    Constant,
}

struct Symbol<'a> {
    name: String,
    line: usize,
    kind: SymbolKind<'a>,
}

pub struct ModuleSlice {
    pub records: Vec<DocRecord>,
    pub defs: Vec<DefEntry>,
    pub metas: Vec<SymbolMeta>,
    pub edges: Vec<EdgeEntry>,
}

pub fn module_to_records(
    source: &str,
    module: &ModuleEntry,
    rel_path: &str,
    site: &str,
) -> ModuleSlice {
    let symbols = collect_symbols(module);
    let lines: Vec<&str> = source.lines().collect();
    let total_lines = lines.len();
    let lang = language_for(rel_path);

    let mut records: Vec<DocRecord> = Vec::with_capacity(symbols.len());
    let mut defs: Vec<DefEntry> = Vec::with_capacity(symbols.len());
    let mut metas: Vec<SymbolMeta> = Vec::with_capacity(symbols.len());

    for (idx, symbol) in symbols.iter().enumerate() {
        let start_line = symbol.line.max(1);
        if start_line > total_lines {
            continue;
        }
        let end_line = symbols
            .get(idx + 1)
            .map(|next| next.line.max(start_line))
            .unwrap_or(total_lines + 1)
            .min(total_lines + 1);
        let body_lines = &lines[start_line - 1..end_line - 1];
        let last_line = (end_line - 1).max(start_line);

        records.push(DocRecord {
            title: title_for(symbol),
            anchor: Some(slugify(&symbol.name)),
            heading_level: heading_level_for(&symbol.name),
            md_text: fence(body_lines, lang),
            url: format!("{rel_path}#L{start_line}-L{last_line}"),
            page: rel_path.to_string(),
            source_site: site.to_string(),
            category: None,
        });

        let kind = def_kind_for(symbol);
        let (container, meta_json) = meta_for(symbol, kind);
        metas.push(SymbolMeta {
            name: symbol.name.clone(),
            symbol_kind: kind_str(kind).to_string(),
            container,
            line: start_line,
            end_line: last_line,
            meta_json,
        });
        defs.push(DefEntry {
            name: symbol.name.clone(),
            path: rel_path.to_string(),
            line: start_line,
            end_line: last_line,
            kind,
        });
        if matches!(kind, DefKind::Method) {
            if let Some((_, tail)) = split_container(&symbol.name) {
                defs.push(DefEntry {
                    name: tail.to_string(),
                    path: rel_path.to_string(),
                    line: start_line,
                    end_line: last_line,
                    kind,
                });
            }
        }
    }

    let mut edges: Vec<EdgeEntry> = Vec::new();
    for c in &module.classes {
        for b in &c.bases {
            edges.push(EdgeEntry {
                path: rel_path.to_string(),
                src_name: c.name.clone(),
                dst_name: b.clone(),
                kind: "inherits".into(),
            });
        }
        for meth in &c.methods {
            edges.push(EdgeEntry {
                path: rel_path.to_string(),
                src_name: c.name.clone(),
                dst_name: format!("{}.{}", c.name, meth.name),
                kind: "contains".into(),
            });
        }
    }

    ModuleSlice {
        records,
        defs,
        metas,
        edges,
    }
}

fn kind_str(k: DefKind) -> &'static str {
    match k {
        DefKind::Function => "function",
        DefKind::Method => "method",
        DefKind::Class => "class",
        DefKind::Constant => "constant",
    }
}

fn meta_for(symbol: &Symbol, kind: DefKind) -> (Option<String>, Option<String>) {
    let container = if matches!(kind, DefKind::Method) {
        split_container(&symbol.name).map(|(c, _)| c.to_string())
    } else {
        None
    };
    let meta_json = match &symbol.kind {
        SymbolKind::Function {
            params,
            returns,
            is_async,
            decorators,
        } => {
            let params_json: Vec<serde_json::Value> = params
                .iter()
                .map(|p| serde_json::json!({"name": p.name, "type": p.type_annotation}))
                .collect();
            Some(
                serde_json::json!({
                    "params": params_json,
                    "returns": returns,
                    "is_async": is_async,
                    "decorators": decorators,
                })
                .to_string(),
            )
        }
        _ => None,
    };
    (container, meta_json)
}

fn def_kind_for(symbol: &Symbol) -> DefKind {
    match &symbol.kind {
        SymbolKind::Function { .. } => {
            if split_container(&symbol.name).is_some() {
                DefKind::Method
            } else {
                DefKind::Function
            }
        }
        SymbolKind::Class { .. } => DefKind::Class,
        SymbolKind::Constant => DefKind::Constant,
    }
}

// Qualified names are `Container.method` (Python/TS/Go) or `Container::method` (Rust).
fn split_container(name: &str) -> Option<(&str, &str)> {
    name.rsplit_once("::").or_else(|| name.rsplit_once('.'))
}

fn collect_symbols(module: &ModuleEntry) -> Vec<Symbol<'_>> {
    let mut symbols: Vec<Symbol> = Vec::new();
    for f in &module.functions {
        symbols.push(Symbol {
            name: f.name.clone(),
            line: f.line,
            kind: SymbolKind::Function {
                params: &f.params,
                returns: &f.returns,
                is_async: f.is_async,
                decorators: &f.decorators,
            },
        });
    }
    for c in &module.classes {
        symbols.push(Symbol {
            name: c.name.clone(),
            line: c.line,
            kind: SymbolKind::Class { bases: &c.bases },
        });
        for m in &c.methods {
            symbols.push(Symbol {
                name: format!("{}.{}", c.name, m.name),
                line: m.line,
                kind: SymbolKind::Function {
                    params: &m.params,
                    returns: &m.returns,
                    is_async: m.is_async,
                    decorators: &m.decorators,
                },
            });
        }
    }
    for c in &module.constants {
        symbols.push(Symbol {
            name: c.name.clone(),
            line: c.line,
            kind: SymbolKind::Constant,
        });
    }
    symbols.sort_by_key(|s| s.line);
    symbols
}

fn title_for(symbol: &Symbol) -> String {
    match &symbol.kind {
        SymbolKind::Function {
            params, returns, ..
        } => {
            let param_list = params
                .iter()
                .map(|p| match &p.type_annotation {
                    Some(t) => format!("{}: {t}", p.name),
                    None => p.name.clone(),
                })
                .collect::<Vec<_>>()
                .join(", ");
            match returns {
                Some(ret) if !ret.is_empty() => format!("{}({param_list}) -> {ret}", symbol.name),
                _ => format!("{}({param_list})", symbol.name),
            }
        }
        SymbolKind::Class { bases } => {
            if bases.is_empty() {
                format!("class {}", symbol.name)
            } else {
                format!("class {}: {}", symbol.name, bases.join(", "))
            }
        }
        SymbolKind::Constant => format!("const {}", symbol.name),
    }
}

fn heading_level_for(name: &str) -> i32 {
    if name.contains("::") || name.contains('.') {
        HEADING_METHOD
    } else {
        HEADING_TOP
    }
}

fn language_for(rel_path: &str) -> &'static str {
    match rel_path.rsplit('.').next() {
        Some("rs") => "rust",
        Some("py" | "pyi") => "python",
        Some("ts" | "tsx") => "typescript",
        Some("js" | "jsx" | "mjs" | "cjs") => "javascript",
        Some("go") => "go",
        _ => "",
    }
}

fn fence(body_lines: &[&str], lang: &str) -> String {
    let body = body_lines.join("\n");
    if lang.is_empty() {
        format!("```\n{body}\n```")
    } else {
        format!("```{lang}\n{body}\n```")
    }
}

fn slugify(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{FunctionEntry, ModuleEntry};

    #[test]
    fn last_symbol_extends_to_end_of_file() {
        let source = "def only():\n    a = 1\n    return a\n";
        let mut m = ModuleEntry::default();
        m.functions.push(FunctionEntry {
            name: "only".into(),
            line: 1,
            decorators: vec![],
            is_async: false,
            params: vec![],
            returns: None,
        });
        let recs = module_to_records(source, &m, "x.py", "r").records;
        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0].url, "x.py#L1-L3");
        assert!(recs[0].md_text.contains("return a"));
    }

    #[test]
    fn symbol_past_end_of_file_is_skipped() {
        let source = "def a():\n    pass\n";
        let mut m = ModuleEntry::default();
        m.functions.push(FunctionEntry {
            name: "ghost".into(),
            line: 99,
            decorators: vec![],
            is_async: false,
            params: vec![],
            returns: None,
        });
        let recs = module_to_records(source, &m, "x.py", "r").records;
        assert!(recs.is_empty());
    }

    #[test]
    fn slices_function_body_with_line_anchored_url() {
        let source = "def foo(x):\n    return x\n\ndef bar():\n    pass\n";
        let mut m = ModuleEntry::default();
        m.functions.push(FunctionEntry {
            name: "foo".into(),
            line: 1,
            decorators: vec![],
            is_async: false,
            params: vec![],
            returns: None,
        });
        m.functions.push(FunctionEntry {
            name: "bar".into(),
            line: 4,
            decorators: vec![],
            is_async: false,
            params: vec![],
            returns: None,
        });
        let recs = module_to_records(source, &m, "src/a.py", "myrepo").records;
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[0].title, "foo()");
        assert_eq!(recs[0].url, "src/a.py#L1-L3");
        assert_eq!(recs[0].source_site, "myrepo");
        assert!(recs[0].md_text.contains("def foo(x):"));
        assert!(recs[0].md_text.starts_with("```python"));
    }

    #[test]
    fn emits_defs_with_kind_and_method_aliases() {
        use crate::navindex::DefKind;
        let source = "class Foo:\n    def bar(self):\n        return 1\n";
        let mut m = ModuleEntry::default();
        let mut cls = crate::schema::ClassEntry {
            name: "Foo".into(),
            line: 1,
            bases: vec![],
            decorators: vec![],
            methods: vec![],
        };
        cls.methods.push(FunctionEntry {
            name: "bar".into(),
            line: 2,
            decorators: vec![],
            is_async: false,
            params: vec![],
            returns: None,
        });
        m.classes.push(cls);

        let defs = module_to_records(source, &m, "a.py", "repo").defs;
        let names: Vec<&str> = defs.iter().map(|d| d.name.as_str()).collect();

        // edges: Foo contains Foo.bar
        let edges = module_to_records(source, &m, "a.py", "repo").edges;
        assert!(edges
            .iter()
            .any(|e| e.kind == "contains" && e.src_name == "Foo" && e.dst_name == "Foo.bar"));
        assert!(names.contains(&"Foo"));
        assert!(names.contains(&"Foo.bar"));
        assert!(names.contains(&"bar")); // bare-method alias
        let foo = defs.iter().find(|d| d.name == "Foo").unwrap();
        assert_eq!(foo.kind, DefKind::Class);
        assert_eq!(foo.line, 1);
        let bar = defs.iter().find(|d| d.name == "Foo.bar").unwrap();
        assert_eq!(bar.kind, DefKind::Method);
    }

    #[test]
    fn rust_impl_methods_get_method_kind_alias_and_container() {
        use crate::navindex::DefKind;
        let source = "impl Foo {\n    fn bar(&self) -> u8 {\n        1\n    }\n}\n";
        let mut m = ModuleEntry::default();
        m.functions.push(FunctionEntry {
            name: "Foo::bar".into(),
            line: 2,
            decorators: vec![],
            is_async: false,
            params: vec![],
            returns: Some("u8".into()),
        });

        let slice = module_to_records(source, &m, "src/foo.rs", "repo");
        let qualified = slice.defs.iter().find(|d| d.name == "Foo::bar").unwrap();
        assert_eq!(qualified.kind, DefKind::Method);
        let alias = slice.defs.iter().find(|d| d.name == "bar").unwrap();
        assert_eq!(alias.kind, DefKind::Method);
        let meta = slice.metas.iter().find(|s| s.name == "Foo::bar").unwrap();
        assert_eq!(meta.symbol_kind, "method");
        assert_eq!(meta.container.as_deref(), Some("Foo"));
    }

    #[test]
    fn emits_metas_and_inherits_edge() {
        let source =
            "class Widget(Base):\n    async def run(self, x: int) -> bool:\n        return True\n";
        let mut m = ModuleEntry::default();
        let mut cls = crate::schema::ClassEntry {
            name: "Widget".into(),
            line: 1,
            bases: vec!["Base".into()],
            decorators: vec![],
            methods: vec![],
        };
        cls.methods.push(FunctionEntry {
            name: "run".into(),
            line: 2,
            decorators: vec![],
            is_async: true,
            params: vec![crate::schema::ParamEntry {
                name: "x".into(),
                type_annotation: Some("int".into()),
            }],
            returns: Some("bool".into()),
        });
        m.classes.push(cls);

        let slice = module_to_records(source, &m, "w.py", "repo");
        assert_eq!(slice.records.len(), slice.metas.len());
        let method = slice
            .metas
            .iter()
            .find(|s| s.symbol_kind == "method")
            .unwrap();
        assert_eq!(method.name, "Widget.run");
        assert_eq!(method.container.as_deref(), Some("Widget"));
        let mj = method.meta_json.as_deref().unwrap();
        assert!(mj.contains("\"is_async\":true"), "meta: {mj}");
        assert!(mj.contains("bool"), "meta: {mj}");
        assert!(slice
            .edges
            .iter()
            .any(|e| e.kind == "inherits" && e.src_name == "Widget" && e.dst_name == "Base"));
    }
}
