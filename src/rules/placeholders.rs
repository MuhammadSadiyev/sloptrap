use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Tree;

use crate::diff::ChangedFile;
use crate::lang::{Lang, is_comment_kind, is_in_rust_test_scope, is_test_file, node_text};
use crate::rules::{Finding, Severity, overlaps_added, walk_tree};

static TRUNCATION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)(",
        r"\.\.\.\s*rest\s+of",
        r"|\.\.\.\s*remaining",
        r"|rest\s+of\s+(?:the\s+)?(?:code|implementation|file|logic|function|method)",
        r"|existing\s+code(?:\s+(?:unchanged|remains|here))?",
        r"|unchanged\s+code",
        r"|omitted\s+for\s+brevity",
        r"|(?:todo|fixme)\s*:\s*implement(?:\s+(?:this|me|here|it))?\s*(?:\*/)?\s*$",
        r"|placeholder\s+implementation",
        r")"
    ))
    .unwrap()
});

/// SL030: AI truncation markers and placeholder comments. AST comment nodes ONLY.
pub fn check_truncation_markers(
    file: &ChangedFile,
    lang: Lang,
    tree: &Tree,
    source: &str,
    out: &mut Vec<Finding>,
) {
    let bytes = source.as_bytes();
    walk_tree(tree.root_node(), &mut |node| {
        if !is_comment_kind(node.kind()) || !overlaps_added(node, &file.added_lines) {
            return;
        }
        let txt = node_text(node, bytes);
        if let Some(m) = TRUNCATION_RE.find(txt) {
            out.push(Finding::from_node(
                "SL030",
                "truncation-marker",
                Severity::Error,
                &file.path,
                node,
                bytes,
                lang,
                format!("truncation/placeholder comment: `{}`", m.as_str().trim()),
                "Replace the placeholder comment with the complete implementation",
            ));
        }
    });
}

/// SL031: Debug leftovers in non-test code.
/// - `debugger`, `breakpoint()`, `pdb.set_trace()`, `ipdb.set_trace()`, `dbg!()` -> Error
/// - `console.log(...)` -> Warn
pub fn check_debug_leftovers(
    file: &ChangedFile,
    lang: Lang,
    tree: &Tree,
    source: &str,
    out: &mut Vec<Finding>,
) {
    if is_test_file(&file.path, lang) {
        return;
    }
    let bytes = source.as_bytes();
    walk_tree(tree.root_node(), &mut |node| {
        if !overlaps_added(node, &file.added_lines) {
            return;
        }
        match lang {
            Lang::TypeScript | Lang::Tsx | Lang::JavaScript => {
                if node.kind() == "debugger_statement" {
                    out.push(Finding::from_node(
                        "SL031",
                        "debug-leftover",
                        Severity::Error,
                        &file.path,
                        node,
                        bytes,
                        lang,
                        "`debugger` statement left in code",
                        "Remove the debugger statement before finishing",
                    ));
                } else if node.kind() == "call_expression"
                    && let Some(func) = node.child_by_field_name("function")
                    && node_text(func, bytes).trim() == "console.log"
                {
                    out.push(Finding::from_node(
                        "SL031",
                        "debug-leftover",
                        Severity::Warn,
                        &file.path,
                        node,
                        bytes,
                        lang,
                        "`console.log(...)` left in non-test code",
                        "Remove the debug log or use the project's structured logger",
                    ));
                }
            }
            Lang::Python => {
                if node.kind() == "call"
                    && let Some(func) = node.child_by_field_name("function")
                {
                    let name = node_text(func, bytes).trim();
                    if matches!(name, "breakpoint" | "pdb.set_trace" | "ipdb.set_trace") {
                        out.push(Finding::from_node(
                            "SL031",
                            "debug-leftover",
                            Severity::Error,
                            &file.path,
                            node,
                            bytes,
                            lang,
                            format!("`{name}()` left in production code"),
                            "Remove the debugger breakpoint before finishing",
                        ));
                    }
                }
            }
            Lang::Rust => {
                if node.kind() == "macro_invocation"
                    && !is_in_rust_test_scope(node, bytes)
                    && let Some(mac) = node.child_by_field_name("macro")
                    && node_text(mac, bytes).trim() == "dbg"
                {
                    out.push(Finding::from_node(
                        "SL031",
                        "debug-leftover",
                        Severity::Error,
                        &file.path,
                        node,
                        bytes,
                        lang,
                        "`dbg!()` macro left in production code",
                        "Remove `dbg!()` or replace with proper logging/tracing",
                    ));
                }
            }
            Lang::Go => {}
        }
    });
}
