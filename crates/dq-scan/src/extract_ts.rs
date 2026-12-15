//! TypeScript/TSX and JavaScript/JSX AST extraction for the structural index.
//!
//! The TypeScript grammar extends JavaScript's, so one extractor reads both: JS trees use
//! the same declaration kinds minus the type-only ones. The differences that matter are
//! handled where they occur: JS parameters are bare patterns rather than
//! `required_parameter` nodes, and a JS `extends` holds an expression, not an `extends_clause`.

use crate::schema::{ClassEntry, ConstantEntry, FunctionEntry, ModuleEntry, ParamEntry};
use crate::tsutil::node_text;
use tree_sitter::Node;

pub fn scan_module(node: Node, source: &[u8], module: &mut ModuleEntry) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "import_statement" => {
                let text = node_text(&child, source);
                if !text.is_empty() {
                    module.imports.push(text.to_string());
                }
            }
            "export_statement" => {
                scan_export(child, source, module);
            }
            "function_declaration" => {
                if let Some(func) = extract_function(child, source) {
                    module.functions.push(func);
                }
            }
            "class_declaration" => {
                if let Some(cls) = extract_class(child, source) {
                    module.classes.push(cls);
                }
            }
            "interface_declaration" => {
                if let Some(cls) = extract_interface(child, source) {
                    module.classes.push(cls);
                }
            }
            "type_alias_declaration" => {
                if let Some(c) = extract_type_alias(child, source) {
                    module.constants.push(c);
                }
            }
            "enum_declaration" => {
                if let Some(cls) = extract_enum(child, source) {
                    module.classes.push(cls);
                }
            }
            "lexical_declaration" => {
                extract_lexical_constants(child, source, module);
            }
            "expression_statement" => {
                if let Some(func) = assigned_function(child, source) {
                    module.functions.push(func);
                }
            }
            _ => {}
        }
    }
}

/// A function assigned at the top level, the CommonJS and prototype style:
/// `res.render = function render(…) {}`, `exports.parse = (s) => …`,
/// `module.exports = function createApp() {}`. Named by the function's own name when it
/// has one, else by the last property of the target; a nameless `module.exports = …` is skipped.
fn assigned_function(stmt: Node, source: &[u8]) -> Option<FunctionEntry> {
    let assign = stmt
        .named_child(0)
        .filter(|n| n.kind() == "assignment_expression")?;
    let left = assign.child_by_field_name("left")?;
    let right = assign.child_by_field_name("right")?;
    let own = right
        .child_by_field_name("name")
        .map(|n| node_text(&n, source).to_string());
    let target = node_text(&left, source);
    let name = own.or_else(|| {
        (target != "module.exports")
            .then(|| target.rsplit('.').next().unwrap_or(target).to_string())
    })?;
    if name.is_empty() {
        return None;
    }
    function_value(&name, stmt.start_position().row + 1, right, source)
}

fn scan_export(node: Node, source: &[u8], module: &mut ModuleEntry) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "function_declaration" => {
                if let Some(func) = extract_function(child, source) {
                    module.functions.push(func);
                }
            }
            "class_declaration" => {
                if let Some(cls) = extract_class(child, source) {
                    module.classes.push(cls);
                }
            }
            "interface_declaration" => {
                if let Some(cls) = extract_interface(child, source) {
                    module.classes.push(cls);
                }
            }
            "type_alias_declaration" => {
                if let Some(c) = extract_type_alias(child, source) {
                    module.constants.push(c);
                }
            }
            "enum_declaration" => {
                if let Some(cls) = extract_enum(child, source) {
                    module.classes.push(cls);
                }
            }
            "lexical_declaration" => {
                extract_lexical_constants(child, source, module);
            }
            _ => {}
        }
    }
}

// ── Function extraction ──────────────────────────────────────────────────

fn extract_function(node: Node, source: &[u8]) -> Option<FunctionEntry> {
    let name = node_text(&node.child_by_field_name("name")?, source).to_string();
    let line = node.start_position().row + 1;

    let is_async = {
        let mut cursor = node.walk();
        let result = node
            .children(&mut cursor)
            .any(|c| node_text(&c, source) == "async");
        result
    };

    let params = match node.child_by_field_name("parameters") {
        Some(p) => extract_params(p, source),
        None => Vec::new(),
    };

    let returns = node
        .child_by_field_name("return_type")
        .map(|r| {
            node_text(&r, source)
                .trim_start_matches(':')
                .trim()
                .to_string()
        })
        .filter(|s| !s.is_empty());

    Some(FunctionEntry {
        name,
        line,
        decorators: Vec::new(),
        is_async,
        params,
        returns,
    })
}

fn extract_params(node: Node, source: &[u8]) -> Vec<ParamEntry> {
    let mut params = Vec::new();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "required_parameter" | "optional_parameter" => {
                let name = child
                    .child_by_field_name("pattern")
                    .map(|p| node_text(&p, source).to_string())
                    .unwrap_or_default();
                if name.is_empty() {
                    continue;
                }

                let type_ann = child.child_by_field_name("type").map(|t| {
                    node_text(&t, source)
                        .trim_start_matches(':')
                        .trim()
                        .to_string()
                });

                params.push(ParamEntry {
                    name,
                    type_annotation: type_ann,
                });
            }
            "rest_parameter" => {
                let text = node_text(&child, source).to_string();
                params.push(ParamEntry {
                    name: text,
                    type_annotation: None,
                });
            }
            // JavaScript: `x`, `x = 1` (named by its left side), destructuring, `...rest`.
            "identifier" | "object_pattern" | "array_pattern" | "rest_pattern" => {
                params.push(ParamEntry {
                    name: node_text(&child, source).to_string(),
                    type_annotation: None,
                });
            }
            "assignment_pattern" => {
                if let Some(left) = child.child_by_field_name("left") {
                    params.push(ParamEntry {
                        name: node_text(&left, source).to_string(),
                        type_annotation: None,
                    });
                }
            }
            _ => {}
        }
    }
    params
}

// ── Class extraction ─────────────────────────────────────────────────────

fn extract_class(node: Node, source: &[u8]) -> Option<ClassEntry> {
    let name = node_text(&node.child_by_field_name("name")?, source).to_string();
    let line = node.start_position().row + 1;

    let bases = extract_heritage(node, source);
    let decorators = extract_decorators(node, source);

    let mut methods = Vec::new();
    if let Some(body) = node.child_by_field_name("body") {
        let mut cursor = body.walk();
        for child in body.children(&mut cursor) {
            if child.kind() == "method_definition" {
                if let Some(func) = extract_method(child, source) {
                    methods.push(func);
                }
            }
        }
    }

    Some(ClassEntry {
        name,
        line,
        bases,
        decorators,
        methods,
    })
}

fn extract_heritage(node: Node, source: &[u8]) -> Vec<String> {
    let mut bases = Vec::new();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "class_heritage" {
            let mut inner_cursor = child.walk();
            for inner in child.children(&mut inner_cursor) {
                // JavaScript: `class A extends B` puts the base expression directly here.
                if matches!(inner.kind(), "identifier" | "member_expression") {
                    bases.push(node_text(&inner, source).to_string());
                    continue;
                }
                if inner.kind() == "extends_clause" || inner.kind() == "implements_clause" {
                    let mut type_cursor = inner.walk();
                    for type_child in inner.children(&mut type_cursor) {
                        let kind = type_child.kind();
                        if kind == "identifier"
                            || kind == "type_identifier"
                            || kind == "generic_type"
                        {
                            let text = node_text(&type_child, source);
                            if !text.is_empty() && text != "extends" && text != "implements" {
                                bases.push(text.to_string());
                            }
                        }
                    }
                }
            }
        }
    }
    bases
}

fn extract_decorators(node: Node, source: &[u8]) -> Vec<String> {
    let mut decorators = Vec::new();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "decorator" {
            let text = node_text(&child, source);
            decorators.push(text.strip_prefix('@').unwrap_or(text).to_string());
        }
    }
    decorators
}

fn extract_method(node: Node, source: &[u8]) -> Option<FunctionEntry> {
    let name = node_text(&node.child_by_field_name("name")?, source).to_string();
    let line = node.start_position().row + 1;

    let is_async = {
        let mut cursor = node.walk();
        let result = node
            .children(&mut cursor)
            .any(|c| node_text(&c, source) == "async");
        result
    };

    let params = match node.child_by_field_name("parameters") {
        Some(p) => extract_params(p, source),
        None => Vec::new(),
    };

    let returns = node
        .child_by_field_name("return_type")
        .map(|r| {
            node_text(&r, source)
                .trim_start_matches(':')
                .trim()
                .to_string()
        })
        .filter(|s| !s.is_empty());

    Some(FunctionEntry {
        name,
        line,
        decorators: Vec::new(),
        is_async,
        params,
        returns,
    })
}

// ── Interface extraction ─────────────────────────────────────────────────

fn extract_interface(node: Node, source: &[u8]) -> Option<ClassEntry> {
    let name = node_text(&node.child_by_field_name("name")?, source).to_string();
    let line = node.start_position().row + 1;

    let bases = extract_extends(node, source);

    let mut methods = Vec::new();
    if let Some(body) = node.child_by_field_name("body") {
        let mut cursor = body.walk();
        for child in body.children(&mut cursor) {
            if child.kind() == "method_signature" {
                if let Some(func) = extract_method_signature(child, source) {
                    methods.push(func);
                }
            }
        }
    }

    Some(ClassEntry {
        name,
        line,
        bases,
        decorators: Vec::new(),
        methods,
    })
}

fn extract_extends(node: Node, source: &[u8]) -> Vec<String> {
    let mut bases = Vec::new();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "extends_type_clause" {
            let mut inner_cursor = child.walk();
            for inner in child.children(&mut inner_cursor) {
                let kind = inner.kind();
                if kind == "type_identifier" || kind == "generic_type" {
                    let text = node_text(&inner, source);
                    if !text.is_empty() {
                        bases.push(text.to_string());
                    }
                }
            }
        }
    }
    bases
}

fn extract_method_signature(node: Node, source: &[u8]) -> Option<FunctionEntry> {
    let name = node_text(&node.child_by_field_name("name")?, source).to_string();
    let line = node.start_position().row + 1;

    let params = match node.child_by_field_name("parameters") {
        Some(p) => extract_params(p, source),
        None => Vec::new(),
    };

    let returns = node
        .child_by_field_name("return_type")
        .map(|r| {
            node_text(&r, source)
                .trim_start_matches(':')
                .trim()
                .to_string()
        })
        .filter(|s| !s.is_empty());

    Some(FunctionEntry {
        name,
        line,
        decorators: Vec::new(),
        is_async: false,
        params,
        returns,
    })
}

// ── Enum extraction ──────────────────────────────────────────────────────

fn extract_enum(node: Node, source: &[u8]) -> Option<ClassEntry> {
    let name = node_text(&node.child_by_field_name("name")?, source).to_string();
    let line = node.start_position().row + 1;

    Some(ClassEntry {
        name,
        line,
        bases: Vec::new(),
        decorators: Vec::new(),
        methods: Vec::new(),
    })
}

// ── Type alias extraction ────────────────────────────────────────────────

fn extract_type_alias(node: Node, source: &[u8]) -> Option<ConstantEntry> {
    let name = node_text(&node.child_by_field_name("name")?, source).to_string();
    let line = node.start_position().row + 1;

    let value = node
        .child_by_field_name("value")
        .map(|v| crate::tsutil::truncate(node_text(&v, source), 60));

    Some(ConstantEntry {
        name,
        line,
        value_preview: value,
    })
}

// ── Lexical constant extraction ──────────────────────────────────────────

fn extract_lexical_constants(node: Node, source: &[u8], module: &mut ModuleEntry) {
    // const FOO = ... or const { a, b } = ...
    let text = node_text(&node, source);
    if !text.starts_with("const") {
        return;
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "variable_declarator" {
            if let Some(name_node) = child.child_by_field_name("name") {
                let name = node_text(&name_node, source).to_string();
                // Only capture ALL_CAPS constants or exported named constants
                if name.is_empty() {
                    continue;
                }
                let line = child.start_position().row + 1;
                // `const f = (a) => …` and `const f = function (a) { … }` are functions.
                if let Some(func) = child
                    .child_by_field_name("value")
                    .and_then(|v| function_value(&name, line, v, source))
                {
                    module.functions.push(func);
                    continue;
                }
                let value_preview = child
                    .child_by_field_name("value")
                    .map(|v| crate::tsutil::truncate(node_text(&v, source), 60));
                module.constants.push(ConstantEntry {
                    name,
                    line,
                    value_preview,
                });
            }
        }
    }
}

/// A function bound to a `const`: an arrow function or a function expression. Arrow
/// functions with one bare parameter (`x => …`) name it in `parameter`, not `parameters`.
fn function_value(name: &str, line: usize, value: Node, source: &[u8]) -> Option<FunctionEntry> {
    if !matches!(
        value.kind(),
        "arrow_function" | "function_expression" | "function"
    ) {
        return None;
    }
    let is_async = {
        let mut cursor = value.walk();
        let result = value
            .children(&mut cursor)
            .any(|c| node_text(&c, source) == "async");
        result
    };
    let params = match (
        value.child_by_field_name("parameters"),
        value.child_by_field_name("parameter"),
    ) {
        (Some(p), _) => extract_params(p, source),
        (None, Some(p)) => vec![ParamEntry {
            name: node_text(&p, source).to_string(),
            type_annotation: None,
        }],
        (None, None) => Vec::new(),
    };
    let returns = value
        .child_by_field_name("return_type")
        .map(|r| {
            node_text(&r, source)
                .trim_start_matches(':')
                .trim()
                .to_string()
        })
        .filter(|s| !s.is_empty());
    Some(FunctionEntry {
        name: name.to_string(),
        line,
        decorators: Vec::new(),
        is_async,
        params,
        returns,
    })
}

#[cfg(test)]
mod tests {
    use super::scan_module;
    use crate::schema::ModuleEntry;
    use tree_sitter::Parser;

    fn parse_js(src: &str) -> (tree_sitter::Tree, Vec<u8>) {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_javascript::LANGUAGE.into())
            .expect("failed to set javascript language");
        let tree = parser.parse(src, None).expect("failed to parse");
        (tree, src.as_bytes().to_vec())
    }

    fn scan_js(src: &str) -> ModuleEntry {
        let (tree, bytes) = parse_js(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        module
    }

    fn param_names(f: &crate::schema::FunctionEntry) -> Vec<&str> {
        f.params.iter().map(|p| p.name.as_str()).collect()
    }

    #[test]
    fn js_function_declarations_with_every_parameter_shape() {
        let m = scan_js(
            "import fs from 'fs';\nexport async function load(path, opts = {}, { strict }, [first], ...rest) {}\nfunction plain() {}\n",
        );
        assert_eq!(m.imports, vec!["import fs from 'fs';"]);
        let load = m.functions.iter().find(|f| f.name == "load").unwrap();
        assert!(load.is_async);
        assert_eq!(load.line, 2);
        assert_eq!(
            param_names(load),
            vec!["path", "opts", "{ strict }", "[first]", "...rest"]
        );
        assert!(m
            .functions
            .iter()
            .any(|f| f.name == "plain" && f.params.is_empty()));
    }

    #[test]
    fn js_const_functions_are_functions_and_other_consts_stay_constants() {
        let m = scan_js(
            "const add = (a, b) => a + b;\nconst double = x => x * 2;\nexport const fetchAll = async function (url) {};\nconst LIMIT = 10;\n",
        );
        let names: Vec<&str> = m.functions.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["add", "double", "fetchAll"]);
        assert_eq!(param_names(&m.functions[0]), vec!["a", "b"]);
        assert_eq!(param_names(&m.functions[1]), vec!["x"]);
        assert!(m.functions[2].is_async);
        assert_eq!(m.constants.len(), 1);
        assert_eq!(m.constants[0].name, "LIMIT");
    }

    #[test]
    fn js_classes_with_extends_and_methods() {
        let m = scan_js(
            "class Base {}\nexport class Store extends events.EventEmitter {\n  constructor(db) { super(); }\n  async get(id) {}\n}\nclass Child extends Base {}\n",
        );
        let store = m.classes.iter().find(|c| c.name == "Store").unwrap();
        assert_eq!(store.bases, vec!["events.EventEmitter"]);
        let methods: Vec<&str> = store.methods.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(methods, vec!["constructor", "get"]);
        assert_eq!(param_names(&store.methods[1]), vec!["id"]);
        let child = m.classes.iter().find(|c| c.name == "Child").unwrap();
        assert_eq!(child.bases, vec!["Base"]);
    }

    #[test]
    fn js_assigned_functions_commonjs_and_prototype_style() {
        let m = scan_js(
            "res.render = function render(view, options) {};\nexports.parse = (str) => str;\nApp.prototype.listen = function () {};\nmodule.exports = function createApp() {};\nmodule.exports = () => {};\nconfig.port = 3000;\n",
        );
        let names: Vec<&str> = m.functions.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["render", "parse", "listen", "createApp"]);
        assert_eq!(param_names(&m.functions[0]), vec!["view", "options"]);
        assert_eq!(m.functions[0].line, 1);
    }

    #[test]
    fn jsx_components_parse() {
        let m = scan_js(
            "export function App({ title }) {\n  return <div className=\"app\">{title}</div>;\n}\nconst Item = ({ label }) => <li>{label}</li>;\n",
        );
        let names: Vec<&str> = m.functions.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["App", "Item"]);
    }

    #[test]
    fn ts_const_arrow_functions_are_functions_too() {
        let (tree, bytes) = parse_ts("export const greet = (name: string): string => name;\n");
        let mut m = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut m);
        assert_eq!(m.functions.len(), 1);
        assert_eq!(m.functions[0].name, "greet");
        assert_eq!(param_names(&m.functions[0]), vec!["name"]);
        assert_eq!(m.functions[0].returns.as_deref(), Some("string"));
        assert!(m.constants.is_empty());
    }

    fn parse_ts(src: &str) -> (tree_sitter::Tree, Vec<u8>) {
        let mut parser = Parser::new();
        let language = tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into();
        parser
            .set_language(&language)
            .expect("failed to set typescript language");
        let bytes = src.as_bytes().to_vec();
        let tree = parser.parse(src, None).expect("failed to parse");
        (tree, bytes)
    }

    #[test]
    fn extract_function_declaration() {
        let src = "function greet(name: string): string {\n    return name;\n}\n";
        let (tree, bytes) = parse_ts(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.functions.len(), 1);
        assert_eq!(module.functions[0].name, "greet");
        assert_eq!(module.functions[0].params.len(), 1);
        assert_eq!(module.functions[0].params[0].name, "name");
        assert!(module.functions[0].returns.is_some());
    }

    #[test]
    fn extract_async_function() {
        let src = "async function fetchData(url: string): Promise<string> {\n    return '';\n}\n";
        let (tree, bytes) = parse_ts(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.functions.len(), 1);
        assert!(module.functions[0].is_async);
    }

    #[test]
    fn extract_import_statement() {
        let src = "import { Foo, Bar } from './module';\n";
        let (tree, bytes) = parse_ts(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.imports.len(), 1);
        assert!(module.imports[0].contains("Foo"));
    }

    #[test]
    fn extract_class_with_methods() {
        let src =
            "class MyService {\n    async start(): void {\n    }\n    stop(): void {\n    }\n}\n";
        let (tree, bytes) = parse_ts(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.classes.len(), 1);
        assert_eq!(module.classes[0].name, "MyService");
        assert_eq!(module.classes[0].methods.len(), 2);
        assert_eq!(module.classes[0].methods[0].name, "start");
        assert!(module.classes[0].methods[0].is_async);
    }

    #[test]
    fn extract_class_with_heritage() {
        let src = "class Dog extends Animal {\n    bark(): void {\n    }\n}\n";
        let (tree, bytes) = parse_ts(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.classes.len(), 1);
        assert!(module.classes[0].bases.contains(&"Animal".to_string()));
    }

    #[test]
    fn extract_interface_with_methods() {
        let src = "interface Repository {\n    find(id: string): Promise<Entity>;\n    save(entity: Entity): void;\n}\n";
        let (tree, bytes) = parse_ts(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.classes.len(), 1);
        assert_eq!(module.classes[0].name, "Repository");
        assert_eq!(module.classes[0].methods.len(), 2);
        assert_eq!(module.classes[0].methods[0].name, "find");
        assert!(module.classes[0].methods[0].returns.is_some());
    }

    #[test]
    fn extract_interface_extends() {
        let src = "interface Admin extends User {\n    role: string;\n}\n";
        let (tree, bytes) = parse_ts(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.classes.len(), 1);
        assert!(module.classes[0].bases.contains(&"User".to_string()));
    }

    #[test]
    fn extract_type_alias() {
        let src = "type UserId = string;\n";
        let (tree, bytes) = parse_ts(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.constants.len(), 1);
        assert_eq!(module.constants[0].name, "UserId");
    }

    #[test]
    fn extract_enum_declaration() {
        let src = "enum Direction {\n    Up,\n    Down,\n}\n";
        let (tree, bytes) = parse_ts(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.classes.len(), 1);
        assert_eq!(module.classes[0].name, "Direction");
    }

    #[test]
    fn extract_lexical_constant() {
        let src = "const MAX_RETRIES = 3;\n";
        let (tree, bytes) = parse_ts(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.constants.len(), 1);
        assert_eq!(module.constants[0].name, "MAX_RETRIES");
    }

    #[test]
    fn extract_exported_function() {
        let src = "export function hello(): string {\n    return 'hi';\n}\n";
        let (tree, bytes) = parse_ts(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.functions.len(), 1);
        assert_eq!(module.functions[0].name, "hello");
    }

    #[test]
    fn extract_exported_class() {
        let src = "export class AppController {\n    handle(): void {\n    }\n}\n";
        let (tree, bytes) = parse_ts(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.classes.len(), 1);
        assert_eq!(module.classes[0].name, "AppController");
    }

    #[test]
    fn extract_exported_interface() {
        let src = "export interface Config {\n    port: number;\n}\n";
        let (tree, bytes) = parse_ts(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.classes.len(), 1);
        assert_eq!(module.classes[0].name, "Config");
    }

    #[test]
    fn extract_exported_type_alias() {
        let src = "export type Result<T> = T | Error;\n";
        let (tree, bytes) = parse_ts(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.constants.len(), 1);
        assert_eq!(module.constants[0].name, "Result");
    }

    #[test]
    fn extract_exported_enum() {
        let src = "export enum Status {\n    Active,\n    Inactive,\n}\n";
        let (tree, bytes) = parse_ts(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.classes.len(), 1);
        assert_eq!(module.classes[0].name, "Status");
    }

    #[test]
    fn extract_exported_const() {
        let src = "export const API_URL = 'https://example.com';\n";
        let (tree, bytes) = parse_ts(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.constants.len(), 1);
        assert_eq!(module.constants[0].name, "API_URL");
    }

    #[test]
    fn extract_rest_parameter() {
        let src = "function sum(...nums: number[]): number {\n    return 0;\n}\n";
        let (tree, bytes) = parse_ts(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.functions.len(), 1);
        assert!(!module.functions[0].params.is_empty());
    }

    #[test]
    fn extract_optional_parameter() {
        let src = "function greet(name?: string): void {\n}\n";
        let (tree, bytes) = parse_ts(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.functions.len(), 1);
        assert_eq!(module.functions[0].params.len(), 1);
        assert_eq!(module.functions[0].params[0].name, "name");
    }

    #[test]
    fn extract_method_signature_params_and_return() {
        let src = "interface Repo {\n    get(id: string): Promise<Item>;\n}\n";
        let (tree, bytes) = parse_ts(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.classes[0].methods.len(), 1);
        assert_eq!(module.classes[0].methods[0].params.len(), 1);
        assert!(module.classes[0].methods[0].returns.is_some());
    }
}
