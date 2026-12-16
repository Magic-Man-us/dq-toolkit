use crate::navindex::RefEntry;
use crate::refs;
use crate::schema::ModuleEntry;
use crate::{extract, extract_go, extract_rust, extract_ts};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tree_sitter::Parser;

const MAX_WALK_DEPTH: usize = 25;
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    ".git",
    ".venv",
    "__pycache__",
    "dist",
    "build",
    ".next",
    ".nuxt",
];
const INDEX_EXTENSIONS: &[&str] = &[
    "py", "pyi", "rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "go",
];

enum Lang {
    Python,
    Rust,
    TypeScript,
    JavaScript,
    Go,
}

fn detect_lang(ext: &str) -> Option<Lang> {
    match ext {
        "py" | "pyi" => Some(Lang::Python),
        "rs" => Some(Lang::Rust),
        "ts" | "tsx" => Some(Lang::TypeScript),
        "js" | "jsx" | "mjs" | "cjs" => Some(Lang::JavaScript),
        "go" => Some(Lang::Go),
        _ => None,
    }
}

fn collect_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = match path.file_name().and_then(|n| n.to_str()) {
            Some(n) => n,
            None => continue,
        };
        let ftype = match entry.file_type() {
            Ok(t) => t,
            Err(_) => continue,
        };
        if ftype.is_symlink() {
            continue;
        }
        if ftype.is_dir() {
            if SKIP_DIRS.contains(&name) {
                continue;
            }
            collect_files(&path, depth + 1, out);
        } else if ftype.is_file() {
            if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                if INDEX_EXTENSIONS.contains(&ext) {
                    out.push(path);
                }
            }
        }
    }
}

pub fn list_source_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_files(root, 0, &mut files);
    files
}

pub fn ext_matches_lang(ext: &str, lang: &str) -> bool {
    match lang {
        "rust" => ext == "rs",
        "python" => ext == "py" || ext == "pyi",
        "typescript" => ext == "ts" || ext == "tsx",
        "javascript" => matches!(ext, "js" | "jsx" | "mjs" | "cjs"),
        "go" => ext == "go",
        _ => false,
    }
}

pub struct ScanResult {
    pub modules: BTreeMap<String, ModuleEntry>,
    pub refs: Vec<RefEntry>,
}

fn ref_kinds(lang: &Lang) -> &'static [&'static str] {
    match lang {
        Lang::Python => refs::PYTHON_REF_KINDS,
        Lang::Rust => refs::RUST_REF_KINDS,
        // JavaScript names the same identifier kinds as TypeScript, whose grammar extends it.
        Lang::TypeScript | Lang::JavaScript => refs::TS_REF_KINDS,
        Lang::Go => refs::GO_REF_KINDS,
    }
}

pub fn scan_repo(root: &Path) -> ScanResult {
    let mut files = Vec::new();
    collect_files(root, 0, &mut files);
    files.sort();

    let mut py = Parser::new();
    py.set_language(&tree_sitter_python::LANGUAGE.into())
        .expect("python grammar");
    let mut rs = Parser::new();
    rs.set_language(&tree_sitter_rust::LANGUAGE.into())
        .expect("rust grammar");
    let mut ts = Parser::new();
    ts.set_language(&tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into())
        .expect("ts grammar");
    let mut js = Parser::new();
    js.set_language(&tree_sitter_javascript::LANGUAGE.into())
        .expect("javascript grammar");
    let mut go = Parser::new();
    go.set_language(&tree_sitter_go::LANGUAGE.into())
        .expect("go grammar");

    let mut modules: BTreeMap<String, ModuleEntry> = BTreeMap::new();
    let mut all_refs: Vec<RefEntry> = Vec::new();
    for file in &files {
        let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("");
        let lang = match detect_lang(ext) {
            Some(l) => l,
            None => continue,
        };
        let source = match std::fs::read(file) {
            Ok(s) => s,
            Err(_) => continue,
        };
        let parser = match lang {
            Lang::Python => &mut py,
            Lang::Rust => &mut rs,
            Lang::TypeScript => &mut ts,
            Lang::JavaScript => &mut js,
            Lang::Go => &mut go,
        };
        let tree = match parser.parse(&source, None) {
            Some(t) => t,
            None => continue,
        };
        let rel = file
            .strip_prefix(root)
            .unwrap_or(file)
            .display()
            .to_string();
        let mut module = ModuleEntry::default();
        match lang {
            Lang::Python => extract::scan_module(tree.root_node(), &source, &mut module),
            Lang::Rust => extract_rust::scan_module(tree.root_node(), &source, &mut module),
            // The TypeScript extractor reads JavaScript trees as they are: TS extends the JS
            // grammar, so JS parses use the same node kinds minus the type-only ones.
            Lang::TypeScript | Lang::JavaScript => {
                extract_ts::scan_module(tree.root_node(), &source, &mut module)
            }
            Lang::Go => extract_go::scan_module(tree.root_node(), &source, &mut module),
        }
        all_refs.extend(refs::collect_refs(
            tree.root_node(),
            &source,
            ref_kinds(&lang),
            &rel,
        ));
        if !module.functions.is_empty()
            || !module.classes.is_empty()
            || !module.constants.is_empty()
        {
            modules.insert(rel, module);
        }
    }
    ScanResult {
        modules,
        refs: all_refs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn scans_python_and_rust_files_skipping_target() {
        let dir = std::env::temp_dir().join(format!("dqscan_walk_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir_all(dir.join("target")).unwrap();
        fs::write(dir.join("src/a.py"), "def foo(x):\n    return x\n").unwrap();
        fs::write(dir.join("src/b.rs"), "pub fn bar() -> u8 { 1 }\n").unwrap();
        fs::write(dir.join("target/skip.py"), "def nope():\n    pass\n").unwrap();

        let result = scan_repo(&dir);
        let modules = result.modules;

        assert!(modules.contains_key("src/a.py"));
        assert!(modules.contains_key("src/b.rs"));
        assert!(!modules.keys().any(|k: &String| k.contains("target")));
        assert_eq!(modules["src/a.py"].functions.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }
}
