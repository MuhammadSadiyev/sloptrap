use tree_sitter::{Language, Node, Parser, Tree};

use crate::util::normalize_rel_path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lang {
    TypeScript,
    Tsx,
    JavaScript,
    Python,
    Rust,
    Go,
}

impl Lang {
    pub fn from_path(path: &str) -> Option<Self> {
        let lower = path.to_ascii_lowercase();
        let dot = lower.rfind('.')?;
        match &lower[dot..] {
            ".ts" | ".mts" | ".cts" => Some(Self::TypeScript),
            ".tsx" => Some(Self::Tsx),
            ".js" | ".mjs" | ".cjs" | ".jsx" => Some(Self::JavaScript),
            ".py" | ".pyi" => Some(Self::Python),
            ".rs" => Some(Self::Rust),
            ".go" => Some(Self::Go),
            _ => None,
        }
    }

    pub fn is_dts(path: &str) -> bool {
        let lower = path.to_ascii_lowercase();
        lower.ends_with(".d.ts") || lower.ends_with(".d.mts") || lower.ends_with(".d.cts")
    }

    pub fn is_js_or_ts(self) -> bool {
        matches!(self, Self::TypeScript | Self::Tsx | Self::JavaScript)
    }

    pub fn is_ts(self) -> bool {
        matches!(self, Self::TypeScript | Self::Tsx)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::TypeScript => "typescript",
            Self::Tsx => "tsx",
            Self::JavaScript => "javascript",
            Self::Python => "python",
            Self::Rust => "rust",
            Self::Go => "go",
        }
    }

    pub fn language(self) -> Language {
        match self {
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Self::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::Go => tree_sitter_go::LANGUAGE.into(),
        }
    }

    pub fn parse(self, source: &str) -> Option<Tree> {
        let mut parser = Parser::new();
        parser.set_language(&self.language()).ok()?;
        parser.parse(source, None)
    }
}

/// Extracts UTF-8 slice for an AST node.
pub fn node_text<'a>(node: Node<'_>, source: &'a [u8]) -> &'a str {
    node.utf8_text(source).unwrap_or("")
}

/// Returns true if `path` follows standard test file conventions for `lang`.
pub fn is_test_file(path: &str, lang: Lang) -> bool {
    let norm = normalize_rel_path(path).to_ascii_lowercase();
    let file_name = norm.rsplit('/').next().unwrap_or(norm.as_str());
    let in_test_dir = norm.split('/').any(|seg| {
        matches!(
            seg,
            "test" | "tests" | "__tests__" | "spec" | "specs" | "e2e"
        )
    });

    match lang {
        Lang::TypeScript | Lang::Tsx | Lang::JavaScript => {
            in_test_dir
                || file_name.contains(".test.")
                || file_name.contains(".spec.")
                || file_name.starts_with("test_")
        }
        Lang::Python => {
            in_test_dir
                || file_name.starts_with("test_")
                || file_name.ends_with("_test.py")
                || file_name == "conftest.py"
        }
        Lang::Rust => {
            in_test_dir
                || file_name.ends_with("_test.rs")
                || file_name.ends_with("_tests.rs")
                || file_name == "tests.rs"
        }
        Lang::Go => file_name.ends_with("_test.go"),
    }
}

/// Returns true if the node contains any comment descendant or inline comment text.
pub fn has_comment_in_node(node: Node<'_>, source: &[u8]) -> bool {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if is_comment_kind(child.kind()) || has_comment_in_node(child, source) {
            return true;
        }
    }
    let text = node_text(node, source);
    text.contains("//") || text.contains("/*") || text.contains('#')
}

pub fn is_comment_kind(kind: &str) -> bool {
    matches!(
        kind,
        "comment" | "line_comment" | "block_comment" | "html_comment"
    )
}

/// Builds a stable enclosing scope name (e.g. `ClassName::method` or `fn_name`).
pub fn enclosing_scope(node: Node<'_>, source: &[u8], lang: Lang) -> Option<String> {
    let mut parts = Vec::new();
    let mut cur = node.parent();
    while let Some(n) = cur {
        if let Some(name) = scope_name_for_node(n, source, lang) {
            parts.push(name);
        }
        cur = n.parent();
    }
    if parts.is_empty() {
        return None;
    }
    parts.reverse();
    Some(parts.join("::"))
}

fn scope_name_for_node(node: Node<'_>, source: &[u8], lang: Lang) -> Option<String> {
    match lang {
        Lang::TypeScript | Lang::Tsx | Lang::JavaScript => match node.kind() {
            "function_declaration"
            | "generator_function_declaration"
            | "method_definition"
            | "class_declaration" => node
                .child_by_field_name("name")
                .map(|n| node_text(n, source).to_string()),
            "variable_declarator" => {
                let value = node.child_by_field_name("value")?;
                if matches!(
                    value.kind(),
                    "arrow_function" | "function_expression" | "function"
                ) {
                    node.child_by_field_name("name")
                        .map(|n| node_text(n, source).to_string())
                } else {
                    None
                }
            }
            _ => None,
        },
        Lang::Python => match node.kind() {
            "function_definition" | "class_definition" => node
                .child_by_field_name("name")
                .map(|n| node_text(n, source).to_string()),
            _ => None,
        },
        Lang::Rust => match node.kind() {
            "function_item" => node
                .child_by_field_name("name")
                .map(|n| node_text(n, source).to_string()),
            "impl_item" => node
                .child_by_field_name("type")
                .map(|n| node_text(n, source).to_string()),
            "mod_item" => node
                .child_by_field_name("name")
                .map(|n| node_text(n, source).to_string()),
            "trait_item" => node
                .child_by_field_name("name")
                .map(|n| node_text(n, source).to_string()),
            _ => None,
        },
        Lang::Go => match node.kind() {
            "function_declaration" => node
                .child_by_field_name("name")
                .map(|n| node_text(n, source).to_string()),
            "method_declaration" => {
                let name = node_text(node.child_by_field_name("name")?, source);
                if let Some(recv) = node.child_by_field_name("receiver") {
                    let recv_txt = node_text(recv, source);
                    let ty = recv_txt
                        .trim_matches(|c: char| c == '(' || c == ')')
                        .split_whitespace()
                        .last()
                        .unwrap_or("")
                        .trim_start_matches('*');
                    if !ty.is_empty() {
                        return Some(format!("{ty}::{name}"));
                    }
                }
                Some(name.to_string())
            }
            _ => None,
        },
    }
}

/// Returns true if a Rust AST node sits inside a `#[cfg(test)]` module or a `#[test]` function.
pub fn is_in_rust_test_scope(node: Node<'_>, source: &[u8]) -> bool {
    let mut cur = Some(node);
    while let Some(n) = cur {
        if matches!(n.kind(), "mod_item" | "function_item") && node_has_rust_test_attr(n, source) {
            return true;
        }
        cur = n.parent();
    }
    false
}

/// Returns true if a Rust item (`fn` or `mod`) has a preceding `#[test]`, `#[*::test]`, or `#[cfg(test)]` attribute.
pub fn node_has_rust_test_attr(item: Node<'_>, source: &[u8]) -> bool {
    let mut prev = item.prev_sibling();
    while let Some(sib) = prev {
        if sib.kind() == "attribute_item" {
            let txt = node_text(sib, source);
            let compact: String = txt.chars().filter(|c| !c.is_whitespace()).collect();
            if compact.contains("#[cfg(test)]")
                || compact.contains("test]")
                || compact.contains("test(")
            {
                return true;
            }
            prev = sib.prev_sibling();
        } else if sib.kind() == "line_comment" || sib.kind() == "block_comment" {
            prev = sib.prev_sibling();
        } else {
            break;
        }
    }
    false
}

/// Returns true if a Rust item has a preceding `#[should_panic...]` attribute.
pub fn node_has_rust_should_panic(item: Node<'_>, source: &[u8]) -> bool {
    let mut prev = item.prev_sibling();
    while let Some(sib) = prev {
        if sib.kind() == "attribute_item" {
            let txt = node_text(sib, source);
            if txt.contains("should_panic") {
                return true;
            }
            prev = sib.prev_sibling();
        } else if sib.kind() == "line_comment" || sib.kind() == "block_comment" {
            prev = sib.prev_sibling();
        } else {
            break;
        }
    }
    false
}

/// Returns true if a Rust item has a preceding `#[ignore]` or `#[ignore = "..."]` attribute.
pub fn is_rust_ignore_attr(attr_node: Node<'_>, source: &[u8]) -> bool {
    if attr_node.kind() != "attribute_item" {
        return false;
    }
    let txt = node_text(attr_node, source);
    let compact: String = txt.chars().filter(|c| !c.is_whitespace()).collect();
    compact == "#[ignore]" || compact.starts_with("#[ignore=")
}
