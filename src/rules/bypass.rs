use tree_sitter::Tree;

use crate::diff::ChangedFile;
use crate::lang::{Lang, is_comment_kind, is_in_rust_test_scope, is_test_file, node_text};
use crate::rules::{Finding, Severity, overlaps_added, walk_tree};

/// SL020: Blanket type/lint suppression bypass comments and attributes.
pub fn check_suppression_bypasses(
    file: &ChangedFile,
    lang: Lang,
    tree: &Tree,
    source: &str,
    out: &mut Vec<Finding>,
) {
    let bytes = source.as_bytes();
    walk_tree(tree.root_node(), &mut |node| {
        if !overlaps_added(node, &file.added_lines) {
            return;
        }

        if is_comment_kind(node.kind()) {
            let txt = node_text(node, bytes);
            if let Some(evidence) = match_suppression_comment(txt, lang) {
                out.push(Finding::from_node(
                    "SL020",
                    "suppression-bypass",
                    Severity::Error,
                    &file.path,
                    node,
                    bytes,
                    lang,
                    evidence,
                    "Fix the underlying type/lint error or scope the suppression to a specific rule with a reason",
                ));
            }
            return;
        }

        if lang == Lang::Rust
            && matches!(node.kind(), "attribute_item" | "inner_attribute_item")
            && !is_in_rust_test_scope(node, bytes)
        {
            let compact: String = node_text(node, bytes)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            let is_blanket = matches!(
                compact.as_str(),
                "#[allow(warnings)]"
                    | "#![allow(warnings)]"
                    | "#[allow(clippy::all)]"
                    | "#![allow(clippy::all)]"
            );
            let is_unused_lint = matches!(
                compact.as_str(),
                "#[allow(dead_code)]"
                    | "#![allow(dead_code)]"
                    | "#[allow(unused)]"
                    | "#![allow(unused)]"
            );
            if is_unused_lint
                && (is_test_file(&file.path, lang)
                    || has_same_line_comment(source, node.start_position().row + 1))
            {
                return;
            }
            if is_blanket || is_unused_lint {
                out.push(Finding::from_node(
                    "SL020",
                    "suppression-bypass",
                    Severity::Error,
                    &file.path,
                    node,
                    bytes,
                    lang,
                    format!("blanket Rust lint suppression `{compact}`"),
                    "Fix the warning or allow only a narrowly justified lint",
                ));
            }
        }
    });
}

fn has_same_line_comment(source: &str, line_1based: usize) -> bool {
    let Some(line) = source.lines().nth(line_1based.saturating_sub(1)) else {
        return false;
    };
    let trimmed = line.trim();
    if let Some(after) = trimmed.find(']') {
        let rest = trimmed[after + 1..].trim();
        return rest.starts_with("//") || rest.starts_with("/*");
    }
    false
}

fn match_suppression_comment(raw: &str, lang: Lang) -> Option<String> {
    let body = raw
        .trim()
        .trim_start_matches("//")
        .trim_start_matches("/*")
        .trim_start_matches('*')
        .trim_start_matches('#')
        .trim_end_matches("*/")
        .trim();

    match lang {
        Lang::TypeScript | Lang::Tsx | Lang::JavaScript => {
            if body.contains("@ts-ignore") {
                return Some("@ts-ignore suppresses TypeScript errors".into());
            }
            if body.contains("@ts-nocheck") {
                return Some("@ts-nocheck disables TypeScript checking for the file".into());
            }
            if let Some(idx) = body.find("@ts-expect-error") {
                let after = body[idx + "@ts-expect-error".len()..]
                    .trim_start_matches(|c: char| c.is_whitespace() || c == ':' || c == '-');
                if !after.chars().any(|c| c.is_alphanumeric()) {
                    return Some("bare @ts-expect-error without explanation".into());
                }
            }
            if let Some(idx) = body.find("eslint-disable") {
                let after_kw = &body[idx + "eslint-disable".len()..];
                let rest = if let Some(r) = after_kw.strip_prefix("-next-line") {
                    r
                } else if let Some(r) = after_kw.strip_prefix("-line") {
                    r
                } else {
                    after_kw
                };
                let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '-');
                if rest.is_empty() || rest.starts_with("--") {
                    return Some("blanket eslint-disable without rule name".into());
                }
            }
            if let Some(idx) = body.find("biome-ignore") {
                let after = body[idx + "biome-ignore".len()..].trim();
                if after.is_empty() || after.starts_with(':') {
                    return Some("bare biome-ignore without rule name".into());
                }
            }
            None
        }
        Lang::Python => {
            let lower = body.to_ascii_lowercase();
            if let Some(idx) = lower.find("type:") {
                let after_type = lower[idx + 5..].trim_start();
                if let Some(after_ignore) = after_type.strip_prefix("ignore") {
                    let trimmed = after_ignore.trim_start();
                    if !trimmed.starts_with('[') {
                        return Some("bare `# type: ignore` without error code".into());
                    }
                }
            }
            if let Some(idx) = lower.find("noqa") {
                // Ensure word boundary before/after noqa
                let before_ok = idx == 0 || !lower.as_bytes()[idx - 1].is_ascii_alphanumeric();
                let after = &lower[idx + 4..];
                if before_ok {
                    let trimmed = after.trim_start();
                    if let Some(after_colon) = trimmed.strip_prefix(':') {
                        if !after_colon
                            .trim()
                            .chars()
                            .any(|c| c.is_ascii_alphanumeric())
                        {
                            return Some("bare `# noqa:` without rule code".into());
                        }
                    } else if trimmed.is_empty() || trimmed.starts_with('#') {
                        return Some("bare `# noqa` without rule code".into());
                    }
                }
            }
            None
        }
        Lang::Go => {
            if let Some(idx) = body.find("nolint") {
                let after = &body[idx + "nolint".len()..];
                if after.trim().is_empty()
                    || (after.starts_with(':') && after[1..].trim().is_empty())
                    || after.starts_with(" //")
                    || after.starts_with(" -")
                {
                    return Some("bare `//nolint` without linter name".into());
                }
            }
            None
        }
        Lang::Rust => None,
    }
}

/// SL021: Lazy `any` type escapes in TypeScript/TSX (excluding `.d.ts`). Default: Warn.
pub fn check_lazy_any(
    file: &ChangedFile,
    lang: Lang,
    tree: &Tree,
    source: &str,
    out: &mut Vec<Finding>,
) {
    if !lang.is_ts() || Lang::is_dts(&file.path) {
        return;
    }
    let bytes = source.as_bytes();
    walk_tree(tree.root_node(), &mut |node| {
        if !overlaps_added(node, &file.added_lines) {
            return;
        }
        match node.kind() {
            "as_expression" => {
                let mut cursor = node.walk();
                let children: Vec<_> = node.named_children(&mut cursor).collect();
                if children.len() == 2 {
                    let lhs = children[0];
                    let rhs = children[1];
                    if node_text(rhs, bytes).trim() == "any" {
                        out.push(Finding::from_node(
                            "SL021",
                            "lazy-any",
                            Severity::Warn,
                            &file.path,
                            node,
                            bytes,
                            lang,
                            "`as any` cast bypasses TypeScript type safety",
                            "Use a specific type, type guard, or `unknown` with runtime narrowing",
                        ));
                    } else if lhs.kind() == "as_expression"
                        && let Some(inner_rhs) = lhs.named_child(1)
                        && node_text(inner_rhs, bytes).trim() == "unknown"
                    {
                        out.push(Finding::from_node(
                            "SL021",
                            "lazy-any",
                            Severity::Warn,
                            &file.path,
                            node,
                            bytes,
                            lang,
                            "`as unknown as ...` double-cast bypasses type safety",
                            "Validate the value with a type guard instead of double-casting",
                        ));
                    }
                }
            }
            "type_annotation" => {
                let mut cursor = node.walk();
                if let Some(ty) = node.named_children(&mut cursor).next()
                    && ty.kind() == "predefined_type"
                    && node_text(ty, bytes).trim() == "any"
                {
                    out.push(Finding::from_node(
                        "SL021",
                        "lazy-any",
                        Severity::Warn,
                        &file.path,
                        node,
                        bytes,
                        lang,
                        "`: any` annotation weakens type checking",
                        "Replace `any` with an explicit type, generic, or `unknown`",
                    ));
                }
            }
            _ => {}
        }
    });
}
