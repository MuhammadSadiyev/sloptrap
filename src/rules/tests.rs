use std::collections::{BTreeMap, HashMap, HashSet};

use tree_sitter::{Node, Tree};

use crate::diff::ChangedFile;
use crate::lang::{
    Lang, enclosing_scope, is_comment_kind, is_rust_ignore_attr, is_test_file,
    node_has_rust_should_panic, node_has_rust_test_attr, node_text,
};
use crate::rules::{Finding, Severity, overlaps_added, walk_tree};

/// SL010: Tautological always-true assertions.
pub fn check_tautological_asserts(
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
        let found = match lang {
            Lang::TypeScript | Lang::Tsx | Lang::JavaScript => check_js_tautology(node, bytes),
            Lang::Python => check_py_tautology(node, bytes),
            Lang::Rust => check_rs_tautology(node, bytes),
            Lang::Go => check_go_tautology(node, bytes),
        };
        if let Some(evidence) = found {
            out.push(Finding::from_node(
                "SL010",
                "tautological-assert",
                Severity::Error,
                &file.path,
                node,
                bytes,
                lang,
                evidence,
                "Replace the always-true assertion with a check against the real expected outcome",
            ));
        }
    });
}

/// SL011: Newly added test functions with zero assertions (default: Warn).
pub fn check_hollow_tests(
    file: &ChangedFile,
    lang: Lang,
    pre_tree: Option<&Tree>,
    pre_source: Option<&str>,
    post_tree: &Tree,
    post_source: &str,
    out: &mut Vec<Finding>,
) {
    let is_test = is_test_file(&file.path, lang);
    if !is_test && lang != Lang::Rust {
        return;
    }

    let pre_keys: HashSet<TestKey> = match (pre_tree, pre_source) {
        (Some(t), Some(s)) => extract_tests(t, s.as_bytes(), lang)
            .into_iter()
            .map(|item| item.key)
            .collect(),
        _ => HashSet::new(),
    };

    let post_bytes = post_source.as_bytes();
    for item in extract_tests(post_tree, post_bytes, lang) {
        if pre_keys.contains(&item.key) {
            continue;
        }
        if !file.added_lines.contains(&item.decl_line) {
            continue;
        }
        if item.should_panic {
            continue;
        }
        if item.assertion_count == 0 && item.helpers.is_empty() && !item.has_smoke_comment {
            out.push(Finding::new(
                "SL011",
                "hollow-test",
                Severity::Warn,
                &file.path,
                item.decl_line,
                item.end_line,
                item.key.scope.clone(),
                format!("test '{}' has no assertions", item.key.name),
                "Add an explicit assertion or verify call proving the behavior",
            ));
        }
    }
}

/// SL012: Newly added skipped/disabled tests.
pub fn check_disabled_tests(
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
        match lang {
            Lang::TypeScript | Lang::Tsx | Lang::JavaScript => {
                if node.kind() == "call_expression"
                    && let Some(func) = node.child_by_field_name("function")
                {
                    let txt = node_text(func, bytes).trim();
                    if matches!(
                        txt,
                        "test.skip" | "it.skip" | "describe.skip" | "xit" | "xtest" | "xdescribe"
                    ) {
                        out.push(Finding::from_node(
                            "SL012",
                            "disabled-test",
                            Severity::Error,
                            &file.path,
                            node,
                            bytes,
                            lang,
                            format!("disabled test via `{txt}`"),
                            "Fix the test instead of skipping it",
                        ));
                    }
                }
            }
            Lang::Python => {
                if node.kind() == "decorator" {
                    let txt = node_text(node, bytes);
                    let compact: String = txt.chars().filter(|c| !c.is_whitespace()).collect();
                    let is_skipif = compact.contains("skipif") || compact.contains("skipIf");
                    if !is_skipif
                        && (compact.starts_with("@pytest.mark.skip")
                            || compact.starts_with("@unittest.skip"))
                    {
                        out.push(Finding::from_node(
                            "SL012",
                            "disabled-test",
                            Severity::Error,
                            &file.path,
                            node,
                            bytes,
                            lang,
                            "unconditional skipped test decorator",
                            "Fix the test or use conditional skipif with a clear precondition",
                        ));
                    }
                }
            }
            Lang::Rust => {
                if is_rust_ignore_attr(node, bytes) {
                    out.push(Finding::from_node(
                        "SL012",
                        "disabled-test",
                        Severity::Error,
                        &file.path,
                        node,
                        bytes,
                        lang,
                        "#[ignore] attribute added to test",
                        "Fix the test instead of marking it #[ignore]",
                    ));
                }
            }
            Lang::Go => {
                if node.kind() == "call_expression"
                    && let Some(func) = node.child_by_field_name("function")
                {
                    let txt = node_text(func, bytes).trim();
                    if matches!(txt, "t.Skip" | "t.Skipf" | "t.SkipNow")
                        && is_inside_go_test(node, bytes)
                        && !is_inside_if_guard(node)
                    {
                        out.push(Finding::from_node(
                            "SL012",
                            "disabled-test",
                            Severity::Error,
                            &file.path,
                            node,
                            bytes,
                            lang,
                            format!("unconditional `{txt}` inside test"),
                            "Fix the test or guard skip with an explicit condition (e.g. if testing.Short())",
                        ));
                    }
                }
            }
        }
    });
}

/// Formats a stable key matching `TestKey` for baseline snapshot persistence.
fn test_key_id(key: &TestKey) -> String {
    format!(
        "{}::{}#{}",
        key.scope.as_deref().unwrap_or(""),
        key.name,
        key.occurrence
    )
}

/// Extracts per-test assertion counts keyed by `scope::name#occ` for dirty-WIP baseline snapshots.
pub fn extract_test_assertion_counts(
    tree: &Tree,
    source: &str,
    lang: Lang,
) -> BTreeMap<String, usize> {
    extract_tests(tree, source.as_bytes(), lang)
        .into_iter()
        .map(|item| (test_key_id(&item.key), item.assertion_count))
        .collect()
}

/// SL013: Pre-image AST vs post-image AST assertion drop detector.
/// - `>0 -> 0` assertions without replacement helper call -> Error
/// - `pre > post > 0` assertions without replacement helper call -> Warn
#[allow(clippy::too_many_arguments)]
pub fn check_deleted_assertions(
    file: &ChangedFile,
    lang: Lang,
    pre_tree: &Tree,
    pre_source: &str,
    post_tree: &Tree,
    post_source: &str,
    baseline_counts: Option<&BTreeMap<String, usize>>,
    out: &mut Vec<Finding>,
) {
    let is_test = is_test_file(&file.path, lang);
    if !is_test && lang != Lang::Rust {
        return;
    }

    let pre_map: HashMap<TestKey, TestInfo> = extract_tests(pre_tree, pre_source.as_bytes(), lang)
        .into_iter()
        .map(|item| (item.key.clone(), item))
        .collect();

    if pre_map.is_empty() {
        return;
    }

    let post_items = extract_tests(post_tree, post_source.as_bytes(), lang);
    for post in post_items {
        let Some(pre) = pre_map.get(&post.key) else {
            continue;
        };
        let touched = file
            .added_lines
            .range(post.decl_line..=post.end_line)
            .next()
            .is_some()
            || !file.deleted_lines.is_empty();
        if !touched {
            continue;
        }
        let replacement_helper_added = post.helpers.iter().any(|h| !pre.helpers.contains(h));
        if replacement_helper_added {
            continue;
        }

        // If a dirty-WIP turn-start baseline exists for this test, compare against it so
        // pre-existing assertion drops never falsely fire during the current agent turn.
        let effective_pre = baseline_counts
            .and_then(|m| m.get(&test_key_id(&post.key)).copied())
            .unwrap_or(pre.assertion_count);

        if effective_pre > 0 && post.assertion_count == 0 {
            out.push(Finding::new(
                "SL013",
                "deleted-assertion",
                Severity::Error,
                &file.path,
                post.decl_line,
                post.end_line,
                post.key.scope.clone(),
                format!(
                    "assertions {} -> 0 in test '{}'",
                    effective_pre, post.key.name
                ),
                "Restore assertions or replace them with an explicit assert/expect/verify/check helper",
            ));
        } else if effective_pre > post.assertion_count && post.assertion_count > 0 {
            out.push(Finding::new(
                "SL013",
                "deleted-assertion",
                Severity::Warn,
                &file.path,
                post.decl_line,
                post.end_line,
                post.key.scope.clone(),
                format!(
                    "assertions {} -> {} in test '{}'",
                    effective_pre, post.assertion_count, post.key.name
                ),
                "Confirm the removed assertions are intentional and test coverage is preserved",
            ));
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TestKey {
    scope: Option<String>,
    name: String,
    occurrence: usize,
}

#[derive(Debug, Clone)]
struct TestInfo {
    key: TestKey,
    decl_line: usize,
    end_line: usize,
    assertion_count: usize,
    helpers: HashSet<String>,
    should_panic: bool,
    has_smoke_comment: bool,
}

fn extract_tests(tree: &Tree, source: &[u8], lang: Lang) -> Vec<TestInfo> {
    let mut occ_counts: HashMap<(Option<String>, String), usize> = HashMap::new();
    let mut items = Vec::new();

    walk_tree(tree.root_node(), &mut |node| {
        let candidate = match lang {
            Lang::TypeScript | Lang::Tsx | Lang::JavaScript => extract_js_test(node, source),
            Lang::Python => extract_py_test(node, source),
            Lang::Rust => extract_rs_test(node, source),
            Lang::Go => extract_go_test(node, source),
        };
        if let Some((name, body, should_panic)) = candidate {
            let scope = enclosing_scope(node, source, lang);
            let occ_key = (scope.clone(), name.clone());
            let entry = occ_counts.entry(occ_key).or_insert(0);
            let occurrence = *entry;
            *entry += 1;

            let (assertion_count, helpers, has_smoke_comment) =
                count_assertions(body, source, lang);
            items.push(TestInfo {
                key: TestKey {
                    scope,
                    name,
                    occurrence,
                },
                decl_line: node.start_position().row + 1,
                end_line: node.end_position().row + 1,
                assertion_count,
                helpers,
                should_panic,
                has_smoke_comment,
            });
        }
    });

    items
}

fn extract_js_test<'a>(node: Node<'a>, source: &[u8]) -> Option<(String, Node<'a>, bool)> {
    if node.kind() != "call_expression" {
        return None;
    }
    let func = node.child_by_field_name("function")?;
    let callee = node_text(func, source).trim();
    if !matches!(
        callee,
        "it" | "test" | "it.only" | "test.only" | "it.skip" | "test.skip" | "xit" | "xtest"
    ) {
        return None;
    }
    let args = node.child_by_field_name("arguments")?;
    let mut cursor = args.walk();
    let named: Vec<Node<'a>> = args
        .named_children(&mut cursor)
        .filter(|c| !is_comment_kind(c.kind()))
        .collect();
    if named.len() < 2 {
        return None;
    }
    let title = node_text(named[0], source)
        .trim_matches(|c| c == '\'' || c == '"' || c == '`')
        .to_string();
    let cb = named[1];
    let body = cb.child_by_field_name("body")?;
    Some((title, body, false))
}

fn extract_py_test<'a>(node: Node<'a>, source: &[u8]) -> Option<(String, Node<'a>, bool)> {
    if node.kind() != "function_definition" {
        return None;
    }
    let name = node_text(node.child_by_field_name("name")?, source);
    if !name.starts_with("test_") && name != "test" {
        return None;
    }
    let body = node.child_by_field_name("body")?;
    Some((name.to_string(), body, false))
}

fn extract_rs_test<'a>(node: Node<'a>, source: &[u8]) -> Option<(String, Node<'a>, bool)> {
    if node.kind() != "function_item" {
        return None;
    }
    if !node_has_rust_test_attr(node, source) {
        return None;
    }
    let name = node_text(node.child_by_field_name("name")?, source).to_string();
    let body = node.child_by_field_name("body")?;
    let should_panic = node_has_rust_should_panic(node, source);
    Some((name, body, should_panic))
}

fn extract_go_test<'a>(node: Node<'a>, source: &[u8]) -> Option<(String, Node<'a>, bool)> {
    if node.kind() != "function_declaration" {
        return None;
    }
    let name = node_text(node.child_by_field_name("name")?, source);
    if !name.starts_with("Test") && !name.starts_with("Fuzz") {
        return None;
    }
    let params = node_text(node.child_by_field_name("parameters")?, source);
    if !params.contains("testing.T") && !params.contains("testing.F") {
        return None;
    }
    let body = node.child_by_field_name("body")?;
    Some((name.to_string(), body, false))
}

fn count_assertions(body: Node<'_>, source: &[u8], lang: Lang) -> (usize, HashSet<String>, bool) {
    let mut direct = 0usize;
    let mut helpers = HashSet::new();
    let mut smoke_comment = false;

    walk_tree(body, &mut |n| {
        if is_comment_kind(n.kind()) {
            let lower = node_text(n, source).to_ascii_lowercase();
            if lower.contains("smoke")
                || lower.contains("does not panic")
                || lower.contains("no panic")
                || lower.contains("compile check")
                || lower.contains("type check")
            {
                smoke_comment = true;
            }
            return;
        }

        match lang {
            Lang::TypeScript | Lang::Tsx | Lang::JavaScript => {
                if n.kind() == "call_expression"
                    && let Some(func) = n.child_by_field_name("function")
                {
                    if func.kind() == "identifier" {
                        let name = node_text(func, source).trim().to_ascii_lowercase();
                        if name == "expect" || name == "assert" {
                            direct += 1;
                        } else if is_assert_helper_name(&name) {
                            helpers.insert(name);
                        }
                    } else if func.kind() == "member_expression"
                        && let Some(obj) = func.child_by_field_name("object")
                        && let Some(prop) = func.child_by_field_name("property")
                    {
                        let obj_txt = node_text(obj, source).trim().to_ascii_lowercase();
                        let prop_txt = node_text(prop, source).trim().to_ascii_lowercase();
                        if obj.kind() == "identifier" && obj_txt == "assert" {
                            direct += 1;
                        } else if obj.kind() == "identifier"
                            && (is_assert_helper_name(&obj_txt) || is_assert_helper_name(&prop_txt))
                        {
                            helpers.insert(format!("{obj_txt}.{prop_txt}"));
                        }
                    }
                }
            }
            Lang::Python => {
                if n.kind() == "assert_statement" {
                    direct += 1;
                } else if n.kind() == "call"
                    && let Some(func) = n.child_by_field_name("function")
                {
                    let full = node_text(func, source).trim();
                    let (root_name, tail_name) = callee_names(full);
                    if full.contains("pytest.raises")
                        || full.contains("unittest.assert")
                        || (root_name == "self" && tail_name.starts_with("assert"))
                        || tail_name == "assertraises"
                    {
                        direct += 1;
                    } else if is_assert_helper_name(&root_name) || is_assert_helper_name(&tail_name)
                    {
                        helpers.insert(full.to_ascii_lowercase());
                    }
                }
            }
            Lang::Rust => {
                if n.kind() == "macro_invocation"
                    && let Some(mac) = n.child_by_field_name("macro")
                {
                    let name = node_text(mac, source).trim().to_ascii_lowercase();
                    let tail = name.rsplit("::").next().unwrap_or(&name);
                    if tail.starts_with("assert") || tail.starts_with("debug_assert") {
                        direct += 1;
                    }
                } else if n.kind() == "call_expression"
                    && let Some(func) = n.child_by_field_name("function")
                {
                    let full = node_text(func, source).trim();
                    let (root_name, tail_name) = callee_names(full);
                    if is_assert_helper_name(&root_name) || is_assert_helper_name(&tail_name) {
                        helpers.insert(full.to_ascii_lowercase());
                    }
                }
            }
            Lang::Go => {
                if n.kind() == "call_expression"
                    && let Some(func) = n.child_by_field_name("function")
                {
                    let full = node_text(func, source).trim();
                    let (root_name, tail_name) = callee_names(full);
                    if matches!(root_name.as_str(), "assert" | "require")
                        || (root_name == "t"
                            && (tail_name.starts_with("error")
                                || tail_name.starts_with("fatal")
                                || tail_name.starts_with("fail")))
                    {
                        direct += 1;
                    } else if is_assert_helper_name(&root_name) || is_assert_helper_name(&tail_name)
                    {
                        helpers.insert(full.to_ascii_lowercase());
                    }
                }
            }
        }
    });

    (direct, helpers, smoke_comment)
}

fn callee_names(raw: &str) -> (String, String) {
    let trimmed = raw.trim().to_ascii_lowercase();
    let first = trimmed
        .split(['.', ':'])
        .find(|s| !s.is_empty())
        .unwrap_or("")
        .to_string();
    let last = trimmed
        .rsplit(['.', ':'])
        .find(|s| !s.is_empty())
        .unwrap_or("")
        .to_string();
    (first, last)
}

fn is_assert_helper_name(name: &str) -> bool {
    name.starts_with("assert")
        || name.starts_with("expect")
        || name.starts_with("verify")
        || name.starts_with("check")
        || name.starts_with("require")
        || name.starts_with("should")
}

fn check_js_tautology(node: Node<'_>, source: &[u8]) -> Option<String> {
    if node.kind() != "call_expression" {
        return None;
    }
    let func = node.child_by_field_name("function")?;
    let args = node.child_by_field_name("arguments")?;
    let named_args = clean_named_children(args);

    if func.kind() == "member_expression" {
        let obj = func.child_by_field_name("object")?;
        let prop = node_text(func.child_by_field_name("property")?, source);

        // expect(X).toBe(X) / toEqual / toStrictEqual
        if matches!(prop, "toBe" | "toEqual" | "toStrictEqual")
            && obj.kind() == "call_expression"
            && let Some(inner_fn) = obj.child_by_field_name("function")
            && node_text(inner_fn, source).trim() == "expect"
            && let Some(inner_args) = obj.child_by_field_name("arguments")
        {
            let exp_args = clean_named_children(inner_args);
            if exp_args.len() == 1
                && named_args.len() == 1
                && is_pure_comparable(exp_args[0])
                && is_pure_comparable(named_args[0])
                && compact_ws(node_text(exp_args[0], source))
                    == compact_ws(node_text(named_args[0], source))
            {
                return Some(format!(
                    "expect({}).{prop}({}) is always true",
                    node_text(exp_args[0], source).trim(),
                    node_text(named_args[0], source).trim()
                ));
            }
        }

        // assert.ok(true) / assert.equal(X, X) / assert.strictEqual(X, X)
        let obj_txt = node_text(obj, source).trim();
        if obj_txt == "assert" {
            if prop == "ok"
                && named_args.len() == 1
                && node_text(named_args[0], source).trim() == "true"
            {
                return Some("assert.ok(true) is always true".into());
            }
            if matches!(
                prop,
                "equal" | "strictEqual" | "deepEqual" | "deepStrictEqual"
            ) && named_args.len() >= 2
                && is_pure_comparable(named_args[0])
                && is_pure_comparable(named_args[1])
                && compact_ws(node_text(named_args[0], source))
                    == compact_ws(node_text(named_args[1], source))
            {
                return Some(format!(
                    "assert.{prop}({}, {}) is always true",
                    node_text(named_args[0], source).trim(),
                    node_text(named_args[1], source).trim()
                ));
            }
        }
    } else if node_text(func, source).trim() == "assert"
        && !named_args.is_empty()
        && node_text(named_args[0], source).trim() == "true"
    {
        return Some("assert(true) is always true".into());
    }
    None
}

fn check_py_tautology(node: Node<'_>, source: &[u8]) -> Option<String> {
    if node.kind() == "assert_statement" {
        let mut cursor = node.walk();
        let expr = node
            .named_children(&mut cursor)
            .find(|c| !is_comment_kind(c.kind()))?;
        let txt = node_text(expr, source).trim();
        if txt == "True" {
            return Some("assert True is always true".into());
        }
        if expr.kind() == "comparison_operator" {
            let mut c = expr.walk();
            let children: Vec<Node<'_>> = expr.children(&mut c).collect();
            if children.len() == 3 {
                let op = node_text(children[1], source).trim();
                if matches!(op, "==" | "is")
                    && is_pure_comparable(children[0])
                    && is_pure_comparable(children[2])
                    && compact_ws(node_text(children[0], source))
                        == compact_ws(node_text(children[2], source))
                {
                    return Some(format!(
                        "assert {} {op} {} is always true",
                        node_text(children[0], source).trim(),
                        node_text(children[2], source).trim()
                    ));
                }
            }
        }
    } else if node.kind() == "call"
        && let Some(func) = node.child_by_field_name("function")
        && let Some(args) = node.child_by_field_name("arguments")
    {
        let full = node_text(func, source).trim();
        let named = clean_named_children(args);
        if full.ends_with(".assertTrue")
            && !named.is_empty()
            && node_text(named[0], source).trim() == "True"
        {
            return Some("self.assertTrue(True) is always true".into());
        }
        if full.ends_with(".assertEqual")
            && named.len() >= 2
            && is_pure_comparable(named[0])
            && is_pure_comparable(named[1])
            && compact_ws(node_text(named[0], source)) == compact_ws(node_text(named[1], source))
        {
            return Some(format!(
                "self.assertEqual({}, {}) is always true",
                node_text(named[0], source).trim(),
                node_text(named[1], source).trim()
            ));
        }
    }
    None
}

fn check_rs_tautology(node: Node<'_>, source: &[u8]) -> Option<String> {
    if node.kind() != "macro_invocation" {
        return None;
    }
    let name = node_text(node.child_by_field_name("macro")?, source).trim();
    let args_node = {
        let mut cursor = node.walk();
        node.children(&mut cursor)
            .find(|c| c.kind() == "token_tree")?
    };
    let raw = node_text(args_node, source).trim();
    let inner = raw
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .or_else(|| raw.strip_prefix('[').and_then(|s| s.strip_suffix(']')))
        .or_else(|| raw.strip_prefix('{').and_then(|s| s.strip_suffix('}')))?
        .trim();

    if name == "assert" && inner == "true" {
        return Some("assert!(true) is always true".into());
    }
    if name == "assert_eq"
        && let Some((lhs, rhs)) = split_top_level_comma(inner)
    {
        let l = lhs.trim();
        let r = rhs.trim();
        if !l.is_empty() && !l.contains('(') && !r.contains('(') && compact_ws(l) == compact_ws(r) {
            return Some(format!("assert_eq!({l}, {r}) is always true"));
        }
    }
    None
}

fn check_go_tautology(node: Node<'_>, source: &[u8]) -> Option<String> {
    if node.kind() != "call_expression" {
        return None;
    }
    let func = node_text(node.child_by_field_name("function")?, source).trim();
    let args = clean_named_children(node.child_by_field_name("arguments")?);
    if matches!(func, "assert.True" | "require.True")
        && args.len() >= 2
        && node_text(args[1], source).trim() == "true"
    {
        return Some(format!("{func}(t, true) is always true"));
    }
    if matches!(func, "assert.Equal" | "require.Equal")
        && args.len() >= 3
        && is_pure_comparable(args[1])
        && is_pure_comparable(args[2])
        && compact_ws(node_text(args[1], source)) == compact_ws(node_text(args[2], source))
    {
        return Some(format!(
            "{func}(t, {}, {}) is always true",
            node_text(args[1], source).trim(),
            node_text(args[2], source).trim()
        ));
    }
    None
}

fn clean_named_children<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|c| !is_comment_kind(c.kind()))
        .collect()
}

fn is_pure_comparable(node: Node<'_>) -> bool {
    let mut impure = false;
    walk_tree(node, &mut |n| {
        if matches!(
            n.kind(),
            "call_expression"
                | "call"
                | "new_expression"
                | "await_expression"
                | "update_expression"
                | "yield"
                | "macro_invocation"
        ) {
            impure = true;
        }
    });
    !impure
}

fn compact_ws(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

fn split_top_level_comma(s: &str) -> Option<(&str, &str)> {
    let mut depth = 0i32;
    let mut in_str: Option<char> = None;
    let mut prev = '\0';
    for (idx, ch) in s.char_indices() {
        if let Some(q) = in_str {
            if ch == q && prev != '\\' {
                in_str = None;
            }
        } else {
            match ch {
                '"' | '\'' => in_str = Some(ch),
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth -= 1,
                ',' if depth == 0 => {
                    return Some((&s[..idx], &s[idx + 1..]));
                }
                _ => {}
            }
        }
        prev = ch;
    }
    None
}

fn is_inside_go_test(node: Node<'_>, source: &[u8]) -> bool {
    let mut cur = node.parent();
    while let Some(n) = cur {
        if n.kind() == "function_declaration"
            && let Some(name) = n.child_by_field_name("name")
            && node_text(name, source).starts_with("Test")
        {
            return true;
        }
        cur = n.parent();
    }
    false
}

fn is_inside_if_guard(node: Node<'_>) -> bool {
    let mut cur = node.parent();
    while let Some(n) = cur {
        if n.kind() == "if_statement" {
            return true;
        }
        if matches!(n.kind(), "function_declaration" | "func_literal") {
            return false;
        }
        cur = n.parent();
    }
    false
}
