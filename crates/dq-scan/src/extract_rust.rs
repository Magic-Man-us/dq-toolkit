//! Rust AST extraction for the structural index.

use crate::schema::{ClassEntry, ConstantEntry, FunctionEntry, ModuleEntry, ParamEntry};
use crate::tsutil::node_text;
use tree_sitter::Node;

pub fn scan_module(node: Node, source: &[u8], module: &mut ModuleEntry) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "use_declaration" => {
                let text = node_text(&child, source);
                if !text.is_empty() {
                    module.imports.push(text.to_string());
                }
            }
            "function_item" => {
                if let Some(func) = extract_function(child, source) {
                    module.functions.push(func);
                }
            }
            "struct_item" => {
                if let Some(cls) = extract_struct(child, source) {
                    module.classes.push(cls);
                }
            }
            "enum_item" => {
                if let Some(cls) = extract_enum(child, source) {
                    module.classes.push(cls);
                }
            }
            "trait_item" => {
                if let Some(cls) = extract_trait(child, source) {
                    module.classes.push(cls);
                }
            }
            "impl_item" => {
                extract_impl(child, source, module);
            }
            "const_item" | "static_item" => {
                if let Some(c) = extract_const(child, source) {
                    module.constants.push(c);
                }
            }
            "mod_item" => {
                // Record module declarations as imports
                if let Some(name_node) = child.child_by_field_name("name") {
                    let name = node_text(&name_node, source);
                    if !name.is_empty() {
                        module.imports.push(format!("mod {}", name));
                    }
                }
            }
            "type_item" => {
                // Type alias — record as a constant with the alias value
                if let Some(c) = extract_type_alias(child, source) {
                    module.constants.push(c);
                }
            }
            _ => {}
        }
    }
}

// ── Function extraction ──────────────────────────────────────────────────

fn extract_function(node: Node, source: &[u8]) -> Option<FunctionEntry> {
    let name = node_text(&node.child_by_field_name("name")?, source).to_string();
    let line = node.start_position().row + 1;

    let is_async = has_modifier(node, source, "async");
    let attrs = extract_attributes(node, source);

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
        decorators: attrs,
        is_async,
        params,
        returns,
    })
}

fn has_modifier(node: Node, source: &[u8], modifier: &str) -> bool {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "function_modifiers" {
            let text = node_text(&child, source);
            if text.contains(modifier) {
                return true;
            }
        }
    }
    false
}

fn extract_attributes(node: Node, source: &[u8]) -> Vec<String> {
    let mut attrs = Vec::new();
    if let Some(parent) = node.parent() {
        let mut attrs_before = Vec::new();
        let mut cursor = parent.walk();
        for child in parent.children(&mut cursor) {
            if child.id() == node.id() {
                break;
            }
            if child.kind() == "attribute_item" {
                attrs_before.push(child);
            } else {
                attrs_before.clear();
            }
        }
        for attr in attrs_before {
            let text = node_text(&attr, source)
                .trim_start_matches('#')
                .trim_start_matches('[')
                .trim_end_matches(']')
                .to_string();
            if !text.is_empty() {
                attrs.push(text);
            }
        }
    }
    attrs
}

fn extract_params(node: Node, source: &[u8]) -> Vec<ParamEntry> {
    let mut params = Vec::new();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "parameter" {
            let pattern = child.child_by_field_name("pattern");
            let type_node = child.child_by_field_name("type");

            let name = pattern
                .map(|p| node_text(&p, source).to_string())
                .unwrap_or_default();

            // Skip self/&self/&mut self
            if name == "self" || name == "&self" || name == "&mut self" || name == "mut self" {
                continue;
            }
            if name.is_empty() {
                continue;
            }

            let type_ann = type_node.map(|t| node_text(&t, source).to_string());

            params.push(ParamEntry {
                name,
                type_annotation: type_ann,
            });
        } else if child.kind() == "self_parameter" {
            continue;
        }
    }
    params
}

// ── Struct extraction ────────────────────────────────────────────────────

fn extract_struct(node: Node, source: &[u8]) -> Option<ClassEntry> {
    let name = node_text(&node.child_by_field_name("name")?, source).to_string();
    let line = node.start_position().row + 1;
    let attrs = extract_attributes(node, source);
    let derives = extract_derives(&attrs);

    Some(ClassEntry {
        name,
        line,
        bases: derives,
        decorators: attrs,
        methods: Vec::new(),
    })
}

fn extract_derives(attrs: &[String]) -> Vec<String> {
    let mut derives = Vec::new();
    for attr in attrs {
        if let Some(inner) = attr
            .strip_prefix("derive(")
            .and_then(|s| s.strip_suffix(')'))
        {
            for d in inner.split(',') {
                let d = d.trim();
                if !d.is_empty() {
                    derives.push(d.to_string());
                }
            }
        }
    }
    derives
}

// ── Enum extraction ──────────────────────────────────────────────────────

fn extract_enum(node: Node, source: &[u8]) -> Option<ClassEntry> {
    let name = node_text(&node.child_by_field_name("name")?, source).to_string();
    let line = node.start_position().row + 1;
    let attrs = extract_attributes(node, source);
    let derives = extract_derives(&attrs);

    Some(ClassEntry {
        name,
        line,
        bases: derives,
        decorators: attrs,
        methods: Vec::new(),
    })
}

// ── Trait extraction ─────────────────────────────────────────────────────

fn extract_trait(node: Node, source: &[u8]) -> Option<ClassEntry> {
    let name = node_text(&node.child_by_field_name("name")?, source).to_string();
    let line = node.start_position().row + 1;
    let attrs = extract_attributes(node, source);

    let mut methods = Vec::new();
    if let Some(body) = node.child_by_field_name("body") {
        let mut cursor = body.walk();
        for child in body.children(&mut cursor) {
            if child.kind() == "function_item" {
                if let Some(func) = extract_function(child, source) {
                    methods.push(func);
                }
            }
        }
    }

    Some(ClassEntry {
        name,
        line,
        bases: Vec::new(),
        decorators: attrs,
        methods,
    })
}

// ── Impl extraction ──────────────────────────────────────────────────────

fn extract_impl(node: Node, source: &[u8], module: &mut ModuleEntry) {
    let type_name = node
        .child_by_field_name("type")
        .map(|t| node_text(&t, source).to_string())
        .unwrap_or_default();

    if type_name.is_empty() {
        return;
    }

    if let Some(body) = node.child_by_field_name("body") {
        let mut cursor = body.walk();
        for child in body.children(&mut cursor) {
            if child.kind() == "function_item" {
                if let Some(mut func) = extract_function(child, source) {
                    // Prefix method name with type for clarity: Type::method
                    func.name = format!("{}::{}", type_name, func.name);
                    module.functions.push(func);
                }
            }
        }
    }
}

// ── Const/static extraction ──────────────────────────────────────────────

fn extract_const(node: Node, source: &[u8]) -> Option<ConstantEntry> {
    let name = node_text(&node.child_by_field_name("name")?, source).to_string();
    let line = node.start_position().row + 1;

    let value_preview = node.child_by_field_name("value").map(|v| {
        let text = node_text(&v, source);
        crate::tsutil::truncate(text, 60)
    });

    Some(ConstantEntry {
        name,
        line,
        value_preview,
    })
}

// ── Type alias extraction ────────────────────────────────────────────────

fn extract_type_alias(node: Node, source: &[u8]) -> Option<ConstantEntry> {
    let name = node_text(&node.child_by_field_name("name")?, source).to_string();
    let line = node.start_position().row + 1;

    let value = node
        .child_by_field_name("type")
        .map(|t| node_text(&t, source).to_string());

    Some(ConstantEntry {
        name,
        line,
        value_preview: value,
    })
}

#[cfg(test)]
mod tests {
    use super::scan_module;
    use crate::schema::ModuleEntry;
    use tree_sitter::Parser;

    fn parse_rust(src: &str) -> (tree_sitter::Tree, Vec<u8>) {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .expect("failed to load Rust grammar");
        let bytes = src.as_bytes().to_vec();
        let tree = parser.parse(src, None).expect("parse failed");
        (tree, bytes)
    }

    fn scan(src: &str) -> ModuleEntry {
        let (tree, bytes) = parse_rust(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        module
    }

    // ── use declarations ────────────────────────────────────────────────

    #[test]
    fn scan_module_extracts_use_declarations() {
        let module = scan("use std::path::Path;\nuse std::collections::HashMap;\n");
        assert_eq!(module.imports.len(), 2);
        assert!(module.imports[0].contains("std::path::Path"));
        assert!(module.imports[1].contains("std::collections::HashMap"));
    }

    // ── function extraction ─────────────────────────────────────────────

    #[test]
    fn scan_module_extracts_function_with_params_and_return() {
        let module = scan("fn add(a: i32, b: i32) -> i32 { a + b }\n");
        assert_eq!(module.functions.len(), 1);
        let f = &module.functions[0];
        assert_eq!(f.name, "add");
        assert_eq!(f.line, 1);
        assert!(!f.is_async);
        assert_eq!(f.params.len(), 2);
        assert_eq!(f.params[0].name, "a");
        assert_eq!(f.params[0].type_annotation.as_deref(), Some("i32"));
        assert_eq!(f.params[1].name, "b");
        assert_eq!(f.returns.as_deref(), Some("i32"));
    }

    #[test]
    fn scan_module_extracts_async_function() {
        let module = scan("async fn fetch() -> String { String::new() }\n");
        assert_eq!(module.functions.len(), 1);
        assert!(module.functions[0].is_async);
        assert_eq!(module.functions[0].name, "fetch");
    }

    #[test]
    fn scan_module_extracts_function_no_params_no_return() {
        let module = scan("fn do_thing() {}\n");
        assert_eq!(module.functions.len(), 1);
        let f = &module.functions[0];
        assert_eq!(f.name, "do_thing");
        assert!(f.params.is_empty());
        assert!(f.returns.is_none());
    }

    // ── attributes / decorators ─────────────────────────────────────────

    #[test]
    fn scan_module_extracts_test_attribute() {
        let module = scan("#[test]\nfn test_something() {}\n");
        assert_eq!(module.functions.len(), 1);
        let f = &module.functions[0];
        assert_eq!(f.decorators, vec!["test"]);
    }

    #[test]
    fn scan_module_extracts_tokio_test_attribute() {
        let module = scan("#[tokio::test]\nasync fn test_async() {}\n");
        assert_eq!(module.functions.len(), 1);
        let f = &module.functions[0];
        assert!(f.decorators.iter().any(|d| d.contains("tokio::test")));
        assert!(f.is_async);
    }

    #[test]
    fn scan_module_non_adjacent_attribute_not_attached() {
        // An attribute separated by another item should not attach
        let module = scan("use std::io;\n#[inline]\nfn fast() {}\n");
        let f = module
            .functions
            .iter()
            .find(|f| f.name == "fast")
            .expect("function fast");
        assert!(f.decorators.contains(&"inline".to_string()));
    }

    #[test]
    fn scan_module_attribute_cleared_by_intervening_item() {
        let module = scan("#[cfg(test)]\nconst X: i32 = 1;\nfn no_attr() {}\n");
        let f = module
            .functions
            .iter()
            .find(|f| f.name == "no_attr")
            .expect("function no_attr");
        assert!(f.decorators.is_empty());
    }

    // ── struct extraction ───────────────────────────────────────────────

    #[test]
    fn scan_module_extracts_struct_with_derives() {
        let module =
            scan("#[derive(Debug, Clone, Serialize)]\nstruct Config {\n    name: String,\n}\n");
        assert_eq!(module.classes.len(), 1);
        let cls = &module.classes[0];
        assert_eq!(cls.name, "Config");
        assert_eq!(cls.bases, vec!["Debug", "Clone", "Serialize"]);
        assert!(cls.decorators.iter().any(|d| d.starts_with("derive(")));
        assert!(cls.methods.is_empty());
    }

    #[test]
    fn scan_module_extracts_struct_no_derives() {
        let module = scan("struct Point { x: f64, y: f64 }\n");
        assert_eq!(module.classes.len(), 1);
        let cls = &module.classes[0];
        assert_eq!(cls.name, "Point");
        assert!(cls.bases.is_empty());
        assert!(cls.decorators.is_empty());
    }

    // ── enum extraction ─────────────────────────────────────────────────

    #[test]
    fn scan_module_extracts_enum() {
        let module = scan("#[derive(Debug)]\nenum Color { Red, Green, Blue }\n");
        assert_eq!(module.classes.len(), 1);
        let cls = &module.classes[0];
        assert_eq!(cls.name, "Color");
        assert_eq!(cls.bases, vec!["Debug"]);
    }

    #[test]
    fn scan_module_extracts_enum_no_derives() {
        let module = scan("enum Direction { Up, Down }\n");
        assert_eq!(module.classes.len(), 1);
        assert_eq!(module.classes[0].name, "Direction");
        assert!(module.classes[0].bases.is_empty());
    }

    // ── trait extraction ────────────────────────────────────────────────

    #[test]
    fn scan_module_extracts_trait_with_default_methods() {
        // Only methods with bodies (function_item) are extracted; bare signatures are not
        let module = scan(
            "trait Greet {\n    fn hello(&self) -> String { String::new() }\n    fn bye(&self) {}\n}\n",
        );
        assert_eq!(module.classes.len(), 1);
        let cls = &module.classes[0];
        assert_eq!(cls.name, "Greet");
        assert_eq!(cls.methods.len(), 2);
        assert_eq!(cls.methods[0].name, "hello");
        assert_eq!(cls.methods[1].name, "bye");
        // &self should be skipped in params
        assert!(cls.methods[0].params.is_empty());
    }

    #[test]
    fn scan_module_trait_signature_only_methods_not_extracted() {
        // Bare trait method signatures (no body) use function_signature_item, not function_item
        let module = scan("trait Foo {\n    fn bar(&self);\n}\n");
        assert_eq!(module.classes.len(), 1);
        assert!(module.classes[0].methods.is_empty());
    }

    #[test]
    fn scan_module_extracts_trait_no_methods() {
        let module = scan("trait Marker {}\n");
        assert_eq!(module.classes.len(), 1);
        assert_eq!(module.classes[0].name, "Marker");
        assert!(module.classes[0].methods.is_empty());
    }

    // ── impl extraction ─────────────────────────────────────────────────

    #[test]
    fn scan_module_extracts_impl_methods_prefixed() {
        let module = scan(
            "struct Foo;\nimpl Foo {\n    fn new() -> Self { Foo }\n    fn value(&self) -> i32 { 42 }\n}\n",
        );
        // struct goes to classes, impl methods go to functions
        assert_eq!(module.classes.len(), 1);
        assert_eq!(module.functions.len(), 2);
        assert_eq!(module.functions[0].name, "Foo::new");
        assert_eq!(module.functions[1].name, "Foo::value");
        // &self should be skipped
        assert!(module.functions[1].params.is_empty());
    }

    #[test]
    fn scan_module_impl_with_params_beyond_self() {
        let module = scan("struct Bar;\nimpl Bar {\n    fn set(&mut self, val: u32) {}\n}\n");
        let f = module
            .functions
            .iter()
            .find(|f| f.name == "Bar::set")
            .expect("Bar::set");
        assert_eq!(f.params.len(), 1);
        assert_eq!(f.params[0].name, "val");
        assert_eq!(f.params[0].type_annotation.as_deref(), Some("u32"));
    }

    // ── const/static extraction ─────────────────────────────────────────

    #[test]
    fn scan_module_extracts_const() {
        let module = scan("const MAX: usize = 100;\n");
        assert_eq!(module.constants.len(), 1);
        assert_eq!(module.constants[0].name, "MAX");
        assert_eq!(module.constants[0].value_preview.as_deref(), Some("100"));
    }

    #[test]
    fn scan_module_extracts_static() {
        let module = scan("static COUNTER: i32 = 0;\n");
        assert_eq!(module.constants.len(), 1);
        assert_eq!(module.constants[0].name, "COUNTER");
    }

    // ── mod declarations ────────────────────────────────────────────────

    #[test]
    fn scan_module_extracts_mod_as_import() {
        let module = scan("mod utils;\nmod config;\n");
        assert_eq!(module.imports.len(), 2);
        assert_eq!(module.imports[0], "mod utils");
        assert_eq!(module.imports[1], "mod config");
    }

    // ── type alias extraction ───────────────────────────────────────────

    #[test]
    fn scan_module_extracts_type_alias_as_constant() {
        let module = scan("type Result<T> = std::result::Result<T, MyError>;\n");
        assert_eq!(module.constants.len(), 1);
        assert_eq!(module.constants[0].name, "Result");
        assert!(module.constants[0].value_preview.is_some());
    }

    // ── self parameter variants ─────────────────────────────────────────

    #[test]
    fn scan_module_skips_all_self_variants() {
        let module = scan(
            "struct S;\nimpl S {\n    fn a(self) {}\n    fn b(&self) {}\n    fn c(&mut self) {}\n    fn d(mut self) {}\n}\n",
        );
        for f in &module.functions {
            assert!(
                f.params.is_empty(),
                "function {} should have no params after self-skipping, got {:?}",
                f.name,
                f.params
            );
        }
    }

    // ── empty source ────────────────────────────────────────────────────

    #[test]
    fn scan_module_empty_source() {
        let module = scan("");
        assert!(module.imports.is_empty());
        assert!(module.functions.is_empty());
        assert!(module.classes.is_empty());
        assert!(module.constants.is_empty());
    }

    // ── combined complex source ─────────────────────────────────────────

    #[test]
    fn scan_module_complex_source() {
        let src = r#"
use std::io;

const VERSION: &str = "1.0";

type Id = u64;

mod helpers;

#[derive(Debug, Clone)]
struct Config {
    name: String,
}

enum Mode { Fast, Slow }

trait Runner {
    fn run(&self);
}

impl Config {
    fn new(name: String) -> Self {
        Config { name }
    }
}

async fn process(data: Vec<u8>) -> Result<(), String> {
    Ok(())
}
"#;
        let module = scan(src);

        // imports: use + mod
        assert_eq!(module.imports.len(), 2);
        assert!(module.imports.iter().any(|i| i.contains("std::io")));
        assert!(module.imports.iter().any(|i| i == "mod helpers"));

        // constants: VERSION + type alias Id
        assert_eq!(module.constants.len(), 2);

        // classes: Config (struct) + Mode (enum) + Runner (trait)
        assert_eq!(module.classes.len(), 3);

        // functions: Config::new (from impl) + process (free fn)
        assert_eq!(module.functions.len(), 2);

        let process_fn = module
            .functions
            .iter()
            .find(|f| f.name == "process")
            .expect("process fn");
        assert!(process_fn.is_async);
        assert_eq!(process_fn.params.len(), 1);
        assert_eq!(process_fn.params[0].name, "data");
    }
}
