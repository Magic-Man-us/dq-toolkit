//! Go AST extraction for the structural index.

use crate::schema::{ClassEntry, ConstantEntry, FunctionEntry, ModuleEntry, ParamEntry};
use crate::tsutil::node_text;
use tree_sitter::Node;

pub fn scan_module(node: Node, source: &[u8], module: &mut ModuleEntry) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "import_declaration" => extract_imports(child, source, module),
            "function_declaration" => {
                if let Some(func) = extract_function(child, source) {
                    module.functions.push(func);
                }
            }
            "method_declaration" => {
                if let Some(func) = extract_method(child, source) {
                    module.functions.push(func);
                }
            }
            "type_declaration" => extract_types(child, source, module),
            "const_declaration" => extract_consts(child, source, module),
            "var_declaration" => extract_vars(child, source, module),
            _ => {}
        }
    }
}

fn extract_imports(node: Node, source: &[u8], module: &mut ModuleEntry) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "import_spec" {
            let text = node_text(&child, source).to_string();
            if !text.is_empty() {
                module.imports.push(text);
            }
        }
    }
    // Single import (no parens)
    if node.child_count() <= 3 {
        let text = node_text(&node, source).to_string();
        if !text.is_empty() && !module.imports.iter().any(|i| text.contains(i.as_str())) {
            let trimmed = text
                .strip_prefix("import")
                .unwrap_or(&text)
                .trim()
                .trim_matches('"')
                .to_string();
            if !trimmed.is_empty() && !trimmed.starts_with('(') {
                module.imports.push(trimmed);
            }
        }
    }
}

fn extract_function(node: Node, source: &[u8]) -> Option<FunctionEntry> {
    let name = node_text(&node.child_by_field_name("name")?, source).to_string();
    let line = node.start_position().row + 1;

    let params = match node.child_by_field_name("parameters") {
        Some(p) => extract_params(p, source),
        None => Vec::new(),
    };

    let returns = node
        .child_by_field_name("result")
        .map(|r| node_text(&r, source).to_string())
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

fn extract_method(node: Node, source: &[u8]) -> Option<FunctionEntry> {
    let name = node_text(&node.child_by_field_name("name")?, source).to_string();
    let line = node.start_position().row + 1;

    // Get receiver type for Type.Method naming
    let receiver = extract_receiver_type(node, source);

    let full_name = if receiver.is_empty() {
        name
    } else {
        format!("{}.{}", receiver, name)
    };

    let params = match node.child_by_field_name("parameters") {
        Some(p) => extract_params(p, source),
        None => Vec::new(),
    };

    let returns = node
        .child_by_field_name("result")
        .map(|r| node_text(&r, source).to_string())
        .filter(|s| !s.is_empty());

    Some(FunctionEntry {
        name: full_name,
        line,
        decorators: Vec::new(),
        is_async: false,
        params,
        returns,
    })
}

fn extract_params(node: Node, source: &[u8]) -> Vec<ParamEntry> {
    let mut params = Vec::new();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "parameter_declaration" {
            let name = child
                .child_by_field_name("name")
                .map(|n| node_text(&n, source).to_string())
                .unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let type_ann = child
                .child_by_field_name("type")
                .map(|t| node_text(&t, source).to_string());
            params.push(ParamEntry {
                name,
                type_annotation: type_ann,
            });
        }
    }
    params
}

fn extract_types(node: Node, source: &[u8], module: &mut ModuleEntry) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "type_spec" {
            let name = match child.child_by_field_name("name") {
                Some(n) => node_text(&n, source).to_string(),
                None => continue,
            };
            let line = child.start_position().row + 1;

            let type_node = match child.child_by_field_name("type") {
                Some(t) => t,
                None => continue,
            };

            match type_node.kind() {
                "struct_type" => {
                    module.classes.push(ClassEntry {
                        name,
                        line,
                        bases: Vec::new(),
                        decorators: Vec::new(),
                        methods: Vec::new(),
                    });
                }
                "interface_type" => {
                    let mut methods = Vec::new();
                    let mut icursor = type_node.walk();
                    for iface_child in type_node.children(&mut icursor) {
                        if iface_child.kind() == "method_spec" {
                            if let Some(func) = extract_interface_method(iface_child, source) {
                                methods.push(func);
                            }
                        }
                    }
                    module.classes.push(ClassEntry {
                        name,
                        line,
                        bases: Vec::new(),
                        decorators: vec!["interface".to_string()],
                        methods,
                    });
                }
                _ => {
                    let value = node_text(&type_node, source);
                    module.constants.push(ConstantEntry {
                        name,
                        line,
                        value_preview: Some(crate::tsutil::truncate(value, 60)),
                    });
                }
            }
        }
    }
}

fn extract_interface_method(node: Node, source: &[u8]) -> Option<FunctionEntry> {
    let name = node_text(&node.child_by_field_name("name")?, source).to_string();
    let line = node.start_position().row + 1;

    let params = match node.child_by_field_name("parameters") {
        Some(p) => extract_params(p, source),
        None => Vec::new(),
    };

    let returns = node
        .child_by_field_name("result")
        .map(|r| node_text(&r, source).to_string())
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

fn extract_consts(node: Node, source: &[u8], module: &mut ModuleEntry) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "const_spec" {
            if let Some(name_node) = child.child_by_field_name("name") {
                let name = node_text(&name_node, source).to_string();
                if name.is_empty() {
                    continue;
                }
                let line = child.start_position().row + 1;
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

fn extract_receiver_type(node: Node, source: &[u8]) -> String {
    let recv = match node.child_by_field_name("receiver") {
        Some(r) => r,
        None => return String::new(),
    };
    let mut cursor = recv.walk();
    for child in recv.children(&mut cursor) {
        if child.kind() == "parameter_declaration" {
            if let Some(t) = child.child_by_field_name("type") {
                let text = node_text(&t, source);
                return text.trim_start_matches('*').to_string();
            }
        }
    }
    String::new()
}

fn extract_vars(node: Node, source: &[u8], module: &mut ModuleEntry) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "var_spec" {
            if let Some(name_node) = child.child_by_field_name("name") {
                let name = node_text(&name_node, source).to_string();
                if name.is_empty() {
                    continue;
                }
                let line = child.start_position().row + 1;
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

#[cfg(test)]
mod tests {
    use super::scan_module;
    use crate::schema::ModuleEntry;
    use tree_sitter::Parser;

    fn parse_go(src: &str) -> (tree_sitter::Tree, Vec<u8>) {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_go::LANGUAGE.into())
            .expect("failed to set go language");
        let bytes = src.as_bytes().to_vec();
        let tree = parser.parse(src, None).expect("failed to parse");
        (tree, bytes)
    }

    #[test]
    fn extract_function_with_params_and_return() {
        let src = "package main\n\nfunc Add(a int, b int) int {\n    return a + b\n}\n";
        let (tree, bytes) = parse_go(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.functions.len(), 1);
        assert_eq!(module.functions[0].name, "Add");
        assert_eq!(module.functions[0].params.len(), 2);
        assert_eq!(module.functions[0].params[0].name, "a");
        assert_eq!(
            module.functions[0].params[0].type_annotation.as_deref(),
            Some("int")
        );
        assert_eq!(module.functions[0].returns.as_deref(), Some("int"));
    }

    #[test]
    fn extract_method_with_pointer_receiver() {
        let src = "package main\n\ntype Server struct{}\n\nfunc (s *Server) Start() error {\n    return nil\n}\n";
        let (tree, bytes) = parse_go(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        let method = module.functions.iter().find(|f| f.name.contains("Start"));
        assert!(method.is_some());
        let method = method.expect("method not found");
        assert_eq!(method.name, "Server.Start");
        assert_eq!(method.returns.as_deref(), Some("error"));
    }

    #[test]
    fn extract_struct_type() {
        let src = "package main\n\ntype User struct {\n    Name string\n    Age  int\n}\n";
        let (tree, bytes) = parse_go(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.classes.len(), 1);
        assert_eq!(module.classes[0].name, "User");
    }

    #[test]
    fn extract_interface_type_tagged_as_interface() {
        let src = "package main\n\ntype Reader interface {\n    Read(p []byte) (int, error)\n}\n";
        let (tree, bytes) = parse_go(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.classes.len(), 1);
        assert_eq!(module.classes[0].name, "Reader");
        assert!(module.classes[0]
            .decorators
            .contains(&"interface".to_string()));
    }

    #[test]
    fn extract_type_alias() {
        let src = "package main\n\ntype ID string\n";
        let (tree, bytes) = parse_go(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert!(module.constants.iter().any(|c| c.name == "ID"));
    }

    #[test]
    fn extract_const_declaration() {
        let src = "package main\n\nconst MaxRetries = 3\n";
        let (tree, bytes) = parse_go(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert!(module.constants.iter().any(|c| c.name == "MaxRetries"));
    }

    #[test]
    fn extract_var_declaration() {
        let src = "package main\n\nvar DefaultHost = \"localhost\"\n";
        let (tree, bytes) = parse_go(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert!(module.constants.iter().any(|c| c.name == "DefaultHost"));
    }

    #[test]
    fn extract_import_single() {
        let src = "package main\n\nimport \"fmt\"\n";
        let (tree, bytes) = parse_go(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert!(!module.imports.is_empty());
        assert!(module.imports.iter().any(|i| i.contains("fmt")));
    }

    #[test]
    fn extract_function_no_params() {
        let src = "package main\n\nfunc DoWork() {\n}\n";
        let (tree, bytes) = parse_go(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert_eq!(module.functions.len(), 1);
        assert_eq!(module.functions[0].name, "DoWork");
        assert!(module.functions[0].params.is_empty());
        assert!(module.functions[0].returns.is_none());
    }

    #[test]
    fn extract_multiple_consts() {
        let src = "package main\n\nconst A = 1\nconst B = 2\n";
        let (tree, bytes) = parse_go(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        assert!(module.constants.iter().any(|c| c.name == "A"));
        assert!(module.constants.iter().any(|c| c.name == "B"));
    }

    #[test]
    fn extract_method_value_receiver() {
        let src = "package main\n\ntype Foo struct{}\n\nfunc (f Foo) Bar() {\n}\n";
        let (tree, bytes) = parse_go(src);
        let mut module = ModuleEntry::default();
        scan_module(tree.root_node(), &bytes, &mut module);
        let method = module.functions.iter().find(|f| f.name.contains("Bar"));
        assert!(method.is_some());
        assert_eq!(method.expect("method not found").name, "Foo.Bar");
    }
}
