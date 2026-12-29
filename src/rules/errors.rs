use tree_sitter::{Node, Tree};

use crate::config::Config;
use crate::diff::ChangedFile;
use crate::lang::{
    Lang, has_comment_in_node, is_comment_kind, is_in_rust_test_scope, is_test_file, node_text,
};
use crate::rules::{Finding, Severity, overlaps_added, walk_tree};

/// SL001: Swallowed errors (empty catch/except/if-err/Err(_)) without explanatory comment.
pub fn check_swallowed_errors(
    file: &ChangedFile,
    lang: Lang,
    tree: &Tree,
    source: &str,
    config: &Config,
    out: &mut Vec<Finding>,
) {
    let bytes = source.as_bytes();
    walk_tree(tree.root_node(), &mut |node| {
        if !overlaps_added(node, &file.added_lines) {
            return;
        }
        match lang {
            Lang::TypeScript | Lang::Tsx | Lang::JavaScript => {
                if node.kind() == "catch_clause" {
                    if let Some(body) = node.child_by_field_name("body")
                        && is_empty_brace_block(body)
                        && !(config.allow_commented_empty_catch && has_comment_in_node(body, bytes))
                    {
                        out.push(Finding::from_node(
                            "SL001",
                            "swallowed-error",
                            Severity::Error,
                            &file.path,
                            node,
                            bytes,
                            lang,
                            "empty catch {} block",
                            "Handle or rethrow the error, or add a comment explaining why it is ignored",
                        ));
                    }
                } else if node.kind() == "call_expression"
                    && is_empty_promise_catch(node, bytes, config.allow_commented_empty_catch)
                {
                    out.push(Finding::from_node(
                        "SL001",
                        "swallowed-error",
                        Severity::Error,
                        &file.path,
                        node,
                        bytes,
                        lang,
                        "empty .catch(() => {}) handler",
                        "Log/rethrow in .catch() or add a comment explaining why failure is ignored",
                    ));
                }
            }
            Lang::Python => {
                if node.kind() == "except_clause" {
                    let Some(body) = find_child_by_kind(node, "block") else {
                        return;
                    };
                    if is_python_noop_block(body, bytes)
                        && !(config.allow_commented_empty_catch && has_comment_in_node(node, bytes))
                    {
                        out.push(Finding::from_node(
                            "SL001",
                            "swallowed-error",
                            Severity::Error,
                            &file.path,
                            node,
                            bytes,
                            lang,
                            "empty except handler (pass/...)",
                            "Handle or re-raise the exception, or add a comment explaining why it is ignored",
                        ));
                    }
                }
            }
            Lang::Go => {
                if node.kind() == "if_statement"
                    && let Some(cond) = node.child_by_field_name("condition")
                    && is_go_err_not_nil(cond, bytes)
                    && let Some(body) = node.child_by_field_name("consequence")
                    && is_empty_brace_block(body)
                    && !(config.allow_commented_empty_catch && has_comment_in_node(body, bytes))
                {
                    out.push(Finding::from_node(
                        "SL001",
                        "swallowed-error",
                        Severity::Error,
                        &file.path,
                        node,
                        bytes,
                        lang,
                        "empty `if err != nil {}` block",
                        "Return/log the error, or add a comment explaining why it is ignored",
                    ));
                }
            }
            Lang::Rust => {
                if node.kind() == "match_arm"
                    && let Some(pat) = node.child_by_field_name("pattern")
                    && let Some(val) = node.child_by_field_name("value")
                    && is_rust_err_wildcard_pattern(pat, bytes)
                    && is_rust_empty_expr(val)
                    && !(config.allow_commented_empty_catch && has_comment_in_node(node, bytes))
                {
                    out.push(Finding::from_node(
                        "SL001",
                        "swallowed-error",
                        Severity::Error,
                        &file.path,
                        node,
                        bytes,
                        lang,
                        "empty `Err(_) => {}` match arm",
                        "Propagate/log the error, or add a comment explaining why it is ignored",
                    ));
                }
            }
        }
    });
}

/// SL002: Stub panics/throws (`todo!()`, `unimplemented!()`, `NotImplementedError`, etc.) in prod code.
pub fn check_stub_panics(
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
            Lang::Rust => {
                if node.kind() == "macro_invocation"
                    && !is_in_rust_test_scope(node, bytes)
                    && let Some(mac) = node.child_by_field_name("macro")
                {
                    let name = node_text(mac, bytes);
                    if matches!(name, "todo" | "unimplemented") {
                        out.push(Finding::from_node(
                            "SL002",
                            "stub-panic",
                            Severity::Error,
                            &file.path,
                            node,
                            bytes,
                            lang,
                            format!("{name}!() left in production code"),
                            "Implement the missing branch or return an explicit error",
                        ));
                    }
                }
            }
            Lang::Python => {
                if node.kind() == "raise_statement" {
                    let txt = node_text(node, bytes);
                    if txt.contains("NotImplementedError")
                        && !is_python_abstract_method(node, bytes)
                    {
                        out.push(Finding::from_node(
                            "SL002",
                            "stub-panic",
                            Severity::Error,
                            &file.path,
                            node,
                            bytes,
                            lang,
                            "raise NotImplementedError in non-abstract code",
                            "Implement the behavior or mark the interface method with @abstractmethod",
                        ));
                    }
                }
            }
            Lang::TypeScript | Lang::Tsx | Lang::JavaScript => {
                if node.kind() == "throw_statement" {
                    let lower = node_text(node, bytes).to_ascii_lowercase();
                    if lower.contains("not implemented") {
                        out.push(Finding::from_node(
                            "SL002",
                            "stub-panic",
                            Severity::Error,
                            &file.path,
                            node,
                            bytes,
                            lang,
                            "throw 'not implemented' stub in production code",
                            "Replace the stub throw with real implementation",
                        ));
                    }
                }
            }
            Lang::Go => {
                if node.kind() == "call_expression"
                    && let Some(func) = node.child_by_field_name("function")
                    && node_text(func, bytes) == "panic"
                    && let Some(args) = node.child_by_field_name("arguments")
                {
                    let lower = node_text(args, bytes).to_ascii_lowercase();
                    if lower.contains("not implemented") || lower.contains("todo") {
                        out.push(Finding::from_node(
                            "SL002",
                            "stub-panic",
                            Severity::Error,
                            &file.path,
                            node,
                            bytes,
                            lang,
                            "panic(\"not implemented\"/\"todo\") stub",
                            "Implement the branch or return an error instead of panicking",
                        ));
                    }
                }
            }
        }
    });
}

fn find_child_by_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    node.children(&mut cursor).find(|c| c.kind() == kind)
}

fn is_empty_brace_block(block: Node<'_>) -> bool {
    let mut cursor = block.walk();
    block
        .named_children(&mut cursor)
        .filter(|c| !is_comment_kind(c.kind()))
        .count()
        == 0
}

fn is_empty_promise_catch(call: Node<'_>, source: &[u8], allow_commented: bool) -> bool {
    let Some(func) = call.child_by_field_name("function") else {
        return false;
    };
    if func.kind() != "member_expression" {
        return false;
    }
    let Some(prop) = func.child_by_field_name("property") else {
        return false;
    };
    if node_text(prop, source) != "catch" {
        return false;
    }
    let Some(args) = call.child_by_field_name("arguments") else {
        return false;
    };
    let mut cursor = args.walk();
    let named_args: Vec<Node<'_>> = args
        .named_children(&mut cursor)
        .filter(|c| !is_comment_kind(c.kind()))
        .collect();
    if named_args.len() != 1 {
        return false;
    }
    let cb = named_args[0];
    if !matches!(
        cb.kind(),
        "arrow_function" | "function_expression" | "function"
    ) {
        return false;
    }
    let Some(body) = cb.child_by_field_name("body") else {
        return false;
    };
    if body.kind() != "statement_block" {
        return false;
    }
    // Allow explicit fire-and-forget `void promise.catch(() => {})`
    if is_void_discarded(call, source) {
        return false;
    }
    // Allow idiomatic resource teardown/cleanup calls like `res.body?.cancel().catch(() => {})`
    if is_cleanup_promise_object(func, source) {
        return false;
    }
    is_empty_brace_block(body) && !(allow_commented && has_comment_in_node(body, source))
}

fn is_void_discarded(call: Node<'_>, source: &[u8]) -> bool {
    let mut cur = call.parent();
    while let Some(p) = cur {
        if p.kind() == "parenthesized_expression" {
            cur = p.parent();
            continue;
        }
        if p.kind() == "unary_expression"
            && let Some(op) = p.child_by_field_name("operator")
        {
            return node_text(op, source).trim() == "void";
        }
        break;
    }
    false
}

fn is_cleanup_promise_object(catch_member: Node<'_>, source: &[u8]) -> bool {
    let Some(obj) = catch_member.child_by_field_name("object") else {
        return false;
    };
    if obj.kind() != "call_expression" {
        return false;
    }
    let Some(inner_fn) = obj.child_by_field_name("function") else {
        return false;
    };
    let method = if inner_fn.kind() == "member_expression" {
        inner_fn
            .child_by_field_name("property")
            .map(|p| node_text(p, source).trim())
            .unwrap_or("")
    } else {
        node_text(inner_fn, source).trim()
    };
    matches!(
        method,
        "cancel"
            | "close"
            | "destroy"
            | "abort"
            | "end"
            | "dispose"
            | "release"
            | "unlock"
            | "disconnect"
            | "cleanup"
            | "unlink"
            | "rm"
    )
}

fn is_python_noop_block(block: Node<'_>, source: &[u8]) -> bool {
    let mut cursor = block.walk();
    let stmts: Vec<Node<'_>> = block
        .named_children(&mut cursor)
        .filter(|c| !is_comment_kind(c.kind()))
        .collect();
    if stmts.is_empty() {
        return true;
    }
    stmts.iter().all(|stmt| match stmt.kind() {
        "pass_statement" => true,
        "expression_statement" => {
            let txt = node_text(*stmt, source).trim();
            txt == "..."
        }
        _ => false,
    })
}

fn is_go_err_not_nil(cond: Node<'_>, source: &[u8]) -> bool {
    if cond.kind() != "binary_expression" {
        return false;
    }
    let op = cond
        .child_by_field_name("operator")
        .map(|n| node_text(n, source))
        .unwrap_or("");
    if op != "!=" {
        return false;
    }
    let left = cond
        .child_by_field_name("left")
        .map(|n| node_text(n, source).trim())
        .unwrap_or("");
    let right = cond
        .child_by_field_name("right")
        .map(|n| node_text(n, source).trim())
        .unwrap_or("");
    (left == "err" && right == "nil") || (left == "nil" && right == "err")
}

fn is_rust_err_wildcard_pattern(pat: Node<'_>, source: &[u8]) -> bool {
    let compact: String = node_text(pat, source)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if !compact.starts_with("Err(") || !compact.ends_with(')') {
        return false;
    }
    let inner = &compact[4..compact.len() - 1];
    inner == "_" || inner.starts_with('_') || inner == ".."
}

fn is_rust_empty_expr(val: Node<'_>) -> bool {
    match val.kind() {
        "block" => is_empty_brace_block(val),
        "unit_expression" => {
            let mut cursor = val.walk();
            val.named_children(&mut cursor)
                .filter(|c| !is_comment_kind(c.kind()))
                .count()
                == 0
        }
        _ => false,
    }
}

fn is_python_abstract_method(node: Node<'_>, source: &[u8]) -> bool {
    let mut cur = node.parent();
    while let Some(n) = cur {
        if n.kind() == "function_definition"
            && let Some(parent) = n.parent()
            && parent.kind() == "decorated_definition"
        {
            let mut cursor = parent.walk();
            for child in parent.children(&mut cursor) {
                if child.kind() == "decorator"
                    && node_text(child, source).contains("abstractmethod")
                {
                    return true;
                }
            }
        }
        if n.kind() == "class_definition"
            && let Some(supers) = n.child_by_field_name("superclasses")
        {
            let txt = node_text(supers, source);
            if txt.contains("Protocol") || txt.contains("ABC") {
                return true;
            }
        }
        cur = n.parent();
    }
    false
}
