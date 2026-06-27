use tree_sitter::Node;

pub fn node_text<'a>(node: &Node, source: &'a [u8]) -> &'a str {
    node.utf8_text(source).unwrap_or("").trim()
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        let mut boundary = max;
        while boundary > 0 && !s.is_char_boundary(boundary) {
            boundary -= 1;
        }
        format!("{}...", &s[..boundary])
    }
}

pub fn extract_bases(node: Node, source: &[u8]) -> Vec<String> {
    let args = match node.child_by_field_name("superclasses") {
        Some(n) => n,
        None => return Vec::new(),
    };
    let mut bases = Vec::new();
    let mut cursor = args.walk();
    for child in args.children(&mut cursor) {
        match child.kind() {
            "identifier" => {
                let text = node_text(&child, source);
                if !text.is_empty() {
                    bases.push(text.to_string());
                }
            }
            "attribute" => {
                let text = if let Some(attr) = child.child_by_field_name("attribute") {
                    node_text(&attr, source)
                } else {
                    node_text(&child, source)
                };
                if !text.is_empty() {
                    bases.push(text.to_string());
                }
            }
            "subscript" => {
                let text = node_text(&child, source);
                if !text.is_empty() {
                    bases.push(text.to_string());
                }
            }
            _ => {}
        }
    }
    bases
}
