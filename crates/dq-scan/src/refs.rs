use crate::navindex::RefEntry;
use tree_sitter::Node;

pub const PYTHON_REF_KINDS: &[&str] = &["identifier"];
pub const RUST_REF_KINDS: &[&str] = &["identifier", "type_identifier", "field_identifier"];
pub const TS_REF_KINDS: &[&str] = &["identifier", "type_identifier", "property_identifier"];
pub const GO_REF_KINDS: &[&str] = &["identifier", "type_identifier", "field_identifier"];

pub fn collect_refs(root: Node, source: &[u8], kinds: &[&str], rel_path: &str) -> Vec<RefEntry> {
    let mut out: Vec<RefEntry> = Vec::new();
    let mut cursor = root.walk();
    let mut stack: Vec<Node> = vec![root];
    while let Some(node) = stack.pop() {
        if kinds.contains(&node.kind()) {
            if let Ok(text) = node.utf8_text(source) {
                let text = text.trim();
                if !text.is_empty() {
                    let pos = node.start_position();
                    out.push(RefEntry {
                        name: text.to_string(),
                        path: rel_path.to_string(),
                        line: pos.row + 1,
                        col: pos.column + 1,
                    });
                }
            }
        }
        for child in node.children(&mut cursor) {
            stack.push(child);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tree_sitter::Parser;

    #[test]
    fn collects_python_identifier_occurrences() {
        let src = b"def foo():\n    return bar(baz)\n";
        let mut p = Parser::new();
        p.set_language(&tree_sitter_python::LANGUAGE.into())
            .unwrap();
        let tree = p.parse(src, None).unwrap();
        let refs = collect_refs(tree.root_node(), src, PYTHON_REF_KINDS, "a.py");
        let names: Vec<&str> = refs.iter().map(|r| r.name.as_str()).collect();
        assert!(names.contains(&"bar"));
        assert!(names.contains(&"baz"));
        let bar = refs.iter().find(|r| r.name == "bar").unwrap();
        assert_eq!(bar.path, "a.py");
        assert_eq!(bar.line, 2);
    }
}
