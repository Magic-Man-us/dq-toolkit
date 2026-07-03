//! AST extraction logic for the structural index.

use crate::schema::*;
use crate::tsutil::{extract_bases, node_text};
use tree_sitter::Node;

pub fn scan_module(node: Node, source: &[u8], module: &mut ModuleEntry) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "import_statement" | "import_from_statement" => {
                let text = node_text(&child, source);
                if !text.is_empty() {
                    module.imports.push(text.to_string());
                }
            }
            "function_definition" => {
                if let Some(func) = extract_function(child, source, &[]) {
                    module.functions.push(func);
                }
            }
            "class_definition" => {
                if let Some(cls) = extract_class(child, source, &[]) {
                    module.classes.push(cls);
                }
            }
            "decorated_definition" => {
                scan_decorated(child, source, module);
            }
            "expression_statement" => {
                let mut inner_cursor = child.walk();
                for inner in child.children(&mut inner_cursor) {
                    if inner.kind() == "assignment" {
                        if let Some(c) = extract_constant(inner, source) {
                            module.constants.push(c);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn scan_decorated(node: Node, source: &[u8], module: &mut ModuleEntry) {
    let mut decorators: Vec<String> = Vec::new();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "decorator" => {
                let text = node_text(&child, source);
                decorators.push(text.strip_prefix('@').unwrap_or(text).to_string());
            }
            "function_definition" => {
                if let Some(func) = extract_function(child, source, &decorators) {
                    module.functions.push(func);
                }
            }
            "class_definition" => {
                if let Some(cls) = extract_class(child, source, &decorators) {
                    module.classes.push(cls);
                }
            }
            _ => {}
        }
    }
}

// ── Function extraction ──────────────────────────────────────────────────

fn extract_function(node: Node, source: &[u8], decorators: &[String]) -> Option<FunctionEntry> {
    let name = node_text(&node.child_by_field_name("name")?, source).to_string();

    if name.starts_with("__")
        && name.ends_with("__")
        && !matches!(name.as_str(), "__init__" | "__post_init__" | "__call__")
    {
        return None;
    }

    let line = node.start_position().row + 1;
    let is_async = detect_async(node, source);

    let params = match node.child_by_field_name("parameters") {
        Some(p) => extract_params(p, source),
        None => Vec::new(),
    };

    let returns = node
        .child_by_field_name("return_type")
        .map(|r| node_text(&r, source).to_string())
        .filter(|s| !s.is_empty());

    Some(FunctionEntry {
        name,
        line,
        decorators: decorators.to_vec(),
        is_async,
        params,
        returns,
    })
}

fn detect_async(node: Node, _source: &[u8]) -> bool {
    // tree-sitter-python puts the `async` token inside the function_definition node
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "async" {
            return true;
        }
    }
    false
}

fn extract_params(node: Node, source: &[u8]) -> Vec<ParamEntry> {
    let mut params = Vec::new();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "identifier" => {
                let name = node_text(&child, source);
                if name != "self" && name != "cls" {
                    params.push(ParamEntry {
                        name: name.to_string(),
                        type_annotation: None,
                    });
                }
            }
            "typed_parameter" | "typed_default_parameter" => {
                if let Some(p) = extract_typed_param(child, source) {
                    if p.name != "self" && p.name != "cls" {
                        params.push(p);
                    }
                }
            }
            "default_parameter" => {
                if let Some(n) = child.child_by_field_name("name") {
                    let name = node_text(&n, source);
                    if name != "self" && name != "cls" {
                        params.push(ParamEntry {
                            name: name.to_string(),
                            type_annotation: None,
                        });
                    }
                }
            }
            "list_splat_pattern" | "dictionary_splat_pattern" => {
                let text = node_text(&child, source).to_string();
                params.push(ParamEntry {
                    name: text,
                    type_annotation: None,
                });
            }
            _ => {}
        }
    }
    params
}

fn extract_typed_param(node: Node, source: &[u8]) -> Option<ParamEntry> {
    let mut name = "";
    let mut type_ann = None;
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "identifier" && name.is_empty() {
            name = node_text(&child, source);
        } else if child.kind() == "type" {
            type_ann = Some(node_text(&child, source).to_string());
        }
    }
    if name.is_empty() {
        return None;
    }
    Some(ParamEntry {
        name: name.to_string(),
        type_annotation: type_ann,
    })
}

// ── Class extraction ──────────────────────────────────────────────────────

fn extract_class(node: Node, source: &[u8], decorators: &[String]) -> Option<ClassEntry> {
    let name = node_text(&node.child_by_field_name("name")?, source).to_string();
    let line = node.start_position().row + 1;
    let bases = extract_bases(node, source);

    let mut methods = Vec::new();
    if let Some(body) = node.child_by_field_name("body") {
        let mut cursor = body.walk();
        for child in body.children(&mut cursor) {
            match child.kind() {
                "function_definition" => {
                    if let Some(func) = extract_function(child, source, &[]) {
                        methods.push(func);
                    }
                }
                "decorated_definition" => {
                    let mut decs: Vec<String> = Vec::new();
                    let mut inner_cursor = child.walk();
                    for inner in child.children(&mut inner_cursor) {
                        if inner.kind() == "decorator" {
                            let text = node_text(&inner, source);
                            decs.push(text.strip_prefix('@').unwrap_or(text).to_string());
                        } else if inner.kind() == "function_definition" {
                            if let Some(func) = extract_function(inner, source, &decs) {
                                methods.push(func);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    Some(ClassEntry {
        name,
        line,
        bases,
        decorators: decorators.to_vec(),
        methods,
    })
}

// ── Constant extraction ──────────────────────────────────────────────────

fn extract_constant(node: Node, source: &[u8]) -> Option<ConstantEntry> {
    let left = node.child_by_field_name("left")?;
    if left.kind() != "identifier" {
        return None;
    }
    let name = node_text(&left, source);

    let check = name.strip_prefix('_').unwrap_or(name);
    if check.is_empty()
        || !check
            .chars()
            .all(|c| c.is_uppercase() || c == '_' || c.is_ascii_digit())
    {
        return None;
    }

    let line = node.start_position().row + 1;
    let value_preview = node.child_by_field_name("right").map(|r| {
        let text = node_text(&r, source);
        crate::tsutil::truncate(text, 60)
    });

    Some(ConstantEntry {
        name: name.to_string(),
        line,
        value_preview,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tree_sitter::Parser;

    fn parse_python(src: &str) -> (tree_sitter::Tree, Vec<u8>) {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_python::LANGUAGE.into())
            .unwrap();
        let bytes = src.as_bytes().to_vec();
        let tree = parser.parse(src, None).unwrap();
        (tree, bytes)
    }

    #[test]
    fn scan_module_finds_imports_and_functions() {
        let src = "import os\nfrom pathlib import Path\n\ndef hello(name: str) -> str:\n    return name\n";
        let (tree, bytes) = parse_python(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.imports.len(), 2);
        assert_eq!(module.functions.len(), 1);
        assert_eq!(module.functions[0].name, "hello");
    }

    #[test]
    fn detects_async_functions() {
        let src = "async def fetch():\n    pass\n\ndef plain():\n    pass\n";
        let (tree, bytes) = parse_python(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.functions.len(), 2);
        assert!(module.functions[0].is_async, "async def must be detected");
        assert!(!module.functions[1].is_async);
    }

    #[test]
    fn scan_module_finds_classes_and_constants() {
        let src = "MAX_RETRIES = 3\n\nclass MyService:\n    def run(self):\n        pass\n";
        let (tree, bytes) = parse_python(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.constants.len(), 1);
        assert_eq!(module.constants[0].name, "MAX_RETRIES");
        assert_eq!(module.classes.len(), 1);
        assert_eq!(module.classes[0].name, "MyService");
    }
}
