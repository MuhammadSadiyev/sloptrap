pub mod bypass;
pub mod errors;
pub mod placeholders;
pub mod structural;
pub mod tests;

use std::collections::{BTreeMap, BTreeSet};

use rayon::prelude::*;
use serde::Serialize;
use tree_sitter::Node;

use crate::config::{Config, InlineSuppressions, RuleSeverity};
use crate::diff::{ChangeStatus, ChangedFile};
use crate::dup_index::{DupIndex, extract_qualifying_functions};
use crate::lang::{Lang, enclosing_scope, is_test_file};
use crate::util::is_minified_or_generated;

#[derive(Debug, Clone, Copy, Serialize)]
pub struct RuleMeta {
    pub id: &'static str,
    pub name: &'static str,
    pub default_severity: &'static str,
    pub languages: &'static str,
    pub description: &'static str,
}

pub const RULES: &[RuleMeta] = &[
    RuleMeta {
        id: "SL001",
        name: "swallowed-error",
        default_severity: "error",
        languages: "ts,js,py,rs,go",
        description: "Empty catch/except/if-err/Err(_) handler without explanatory comment",
    },
    RuleMeta {
        id: "SL002",
        name: "stub-panic",
        default_severity: "error",
        languages: "ts,js,py,rs,go",
        description: "Stub todo!/unimplemented!/NotImplementedError/not-implemented throw in prod code",
    },
    RuleMeta {
        id: "SL010",
        name: "tautological-assert",
        default_severity: "error",
        languages: "ts,js,py,rs,go",
        description: "Always-true assertion such as expect(true).toBe(true) or assert_eq!(x, x)",
    },
    RuleMeta {
        id: "SL011",
        name: "hollow-test",
        default_severity: "warn",
        languages: "ts,js,py,rs,go",
        description: "Newly added test function with no assertions or verification calls",
    },
    RuleMeta {
        id: "SL012",
        name: "disabled-test",
        default_severity: "error",
        languages: "ts,js,py,rs,go",
        description: "Newly added skipped/ignored test (.skip, xit, pytest.mark.skip, #[ignore], unconditional t.Skip)",
    },
    RuleMeta {
        id: "SL013",
        name: "deleted-assertion",
        default_severity: "error",
        languages: "ts,js,py,rs,go",
        description: "Pre-image vs post-image AST assertion drop (>0 -> 0 error; reduction warn)",
    },
    RuleMeta {
        id: "SL020",
        name: "suppression-bypass",
        default_severity: "error",
        languages: "ts,js,py,rs,go",
        description: "Blanket type/lint suppression (@ts-ignore, bare noqa/type:ignore/nolint, #[allow(warnings)])",
    },
    RuleMeta {
        id: "SL021",
        name: "lazy-any",
        default_severity: "warn",
        languages: "ts,tsx",
        description: "Newly added `as any`, `as unknown as`, or `: any` (excluding .d.ts)",
    },
    RuleMeta {
        id: "SL030",
        name: "truncation-marker",
        default_severity: "error",
        languages: "ts,js,py,rs,go",
        description: "AI truncation or placeholder comment (e.g. `// ... rest of`, `# TODO: implement`)",
    },
    RuleMeta {
        id: "SL031",
        name: "debug-leftover",
        default_severity: "error",
        languages: "ts,js,py,rs,go",
        description: "debugger/breakpoint()/dbg!() (error) or console.log (warn) in non-test code",
    },
    RuleMeta {
        id: "SL040",
        name: "duplicate-helper",
        default_severity: "warn",
        languages: "ts,js,py,rs,go",
        description: "New non-trivial function duplicates an existing repo helper (alpha-renamed AST hash)",
    },
    RuleMeta {
        id: "SL042",
        name: "protected-path-touch",
        default_severity: "error",
        languages: "all",
        description: "Modification to a path matching `protected_paths` in sloptrap.toml",
    },
    RuleMeta {
        id: "SL043",
        name: "comment-only-churn",
        default_severity: "warn",
        languages: "ts,js,py,rs,go",
        description: "Pre-image and post-image non-comment AST tokens are identical",
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Warn,
    Error,
}

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub rule_id: String,
    pub rule_name: String,
    pub severity: Severity,
    pub path: String,
    pub line: usize,
    pub end_line: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enclosing_scope: Option<String>,
    pub evidence: String,
    pub action: String,
}

impl Finding {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        rule_id: &str,
        rule_name: &str,
        severity: Severity,
        path: &str,
        line: usize,
        end_line: usize,
        enclosing_scope: Option<String>,
        evidence: impl Into<String>,
        action: impl Into<String>,
    ) -> Self {
        Self {
            rule_id: rule_id.to_string(),
            rule_name: rule_name.to_string(),
            severity,
            path: path.to_string(),
            line: line.max(1),
            end_line: end_line.max(line.max(1)),
            enclosing_scope,
            evidence: compact_one_line(&evidence.into(), 100),
            action: compact_one_line(&action.into(), 120),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_node(
        rule_id: &str,
        rule_name: &str,
        severity: Severity,
        path: &str,
        node: Node<'_>,
        source: &[u8],
        lang: Lang,
        evidence: impl Into<String>,
        action: impl Into<String>,
    ) -> Self {
        let line = node.start_position().row + 1;
        let end_line = node.end_position().row + 1;
        let scope = enclosing_scope(node, source, lang);
        Self::new(
            rule_id, rule_name, severity, path, line, end_line, scope, evidence, action,
        )
    }
}

pub fn compact_one_line(s: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(s.len().min(max_chars + 4));
    let mut prev_ws = false;
    for ch in s.trim().chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    if out.chars().count() > max_chars {
        let truncated: String = out.chars().take(max_chars.saturating_sub(3)).collect();
        format!("{truncated}...")
    } else {
        out
    }
}

/// Returns true if any 1-indexed line in `node`'s span appears in `added_lines`.
pub fn overlaps_added(node: Node<'_>, added_lines: &BTreeSet<usize>) -> bool {
    let start = node.start_position().row + 1;
    let end = node.end_position().row + 1;
    added_lines.range(start..=end).next().is_some()
}

/// Recursively walks every node in a tree in pre-order.
pub fn walk_tree<F: FnMut(Node<'_>)>(root: Node<'_>, f: &mut F) {
    let mut cursor = root.walk();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        f(node);
        cursor.reset(node);
        if cursor.goto_first_child() {
            let mut children = Vec::new();
            loop {
                children.push(cursor.node());
                if !cursor.goto_next_sibling() {
                    break;
                }
            }
            for child in children.into_iter().rev() {
                stack.push(child);
            }
        }
    }
}

fn map_severity(config: &Config, rule_id: &str, default_sev: Severity) -> Option<Severity> {
    match config.rules.get(rule_id) {
        Some(RuleSeverity::Off) => None,
        Some(RuleSeverity::Warn) => Some(Severity::Warn),
        Some(RuleSeverity::Error) => Some(Severity::Error),
        None => Some(default_sev),
    }
}

fn is_rule_enabled(config: &Config, rule_id: &str) -> bool {
    !matches!(config.rules.get(rule_id), Some(RuleSeverity::Off))
}

fn should_run_warn_rule(config: &Config, rule_id: &str, blocking_only: bool) -> bool {
    if !is_rule_enabled(config, rule_id) {
        return false;
    }
    if blocking_only {
        matches!(config.rules.get(rule_id), Some(RuleSeverity::Error))
    } else {
        true
    }
}

/// Optional execution controls for `analyze_files_with_options`.
#[derive(Debug, Default)]
pub struct AnalyzeOptions<'a> {
    pub dup_index: Option<&'a DupIndex>,
    /// When true (hook stop gate without `--strict`), skips warn-only rules (`SL011`, `SL021`, `SL040`, `SL043`)
    /// unless explicitly promoted to `error` in `sloptrap.toml`.
    pub blocking_only: bool,
    /// Per-file turn-start assertion counts (`path -> test_key -> count`) for dirty-WIP `SL013` protection.
    pub baseline_test_assertions: Option<&'a BTreeMap<String, BTreeMap<String, usize>>>,
}

/// Analyzes all changed files in parallel (without cross-file duplicate lookup).
pub fn analyze_files(files: &[ChangedFile], config: &Config) -> Vec<Finding> {
    analyze_files_with_options(files, config, &AnalyzeOptions::default())
}

/// Analyzes all changed files in parallel with optional `SL040` duplicate-helper index.
pub fn analyze_files_with_dup(
    files: &[ChangedFile],
    config: &Config,
    dup_index: Option<&DupIndex>,
) -> Vec<Finding> {
    analyze_files_with_options(
        files,
        config,
        &AnalyzeOptions {
            dup_index,
            blocking_only: false,
            baseline_test_assertions: None,
        },
    )
}

/// Analyzes all changed files in parallel using explicit `AnalyzeOptions`.
pub fn analyze_files_with_options(
    files: &[ChangedFile],
    config: &Config,
    opts: &AnalyzeOptions<'_>,
) -> Vec<Finding> {
    let mut findings: Vec<Finding> = files
        .par_iter()
        .flat_map_iter(|file| analyze_single_file(file, config, opts))
        .collect();

    findings.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.rule_id.cmp(&b.rule_id))
    });
    findings
}

fn analyze_single_file(
    file: &ChangedFile,
    config: &Config,
    opts: &AnalyzeOptions<'_>,
) -> Vec<Finding> {
    let dup_index = opts.dup_index;
    let blocking_only = opts.blocking_only;
    let mut raw = Vec::new();

    // SL042 runs FIRST on ALL changed paths before binary/oversized/minified/lang skips.
    if is_rule_enabled(config, "SL042") {
        structural::check_protected_path(file, config, &mut raw);
    }

    // Apply exclude globs, skip deleted, binary, oversized, unsupported languages.
    if config.is_excluded(&file.path)
        || matches!(file.status, ChangeStatus::Deleted)
        || file.binary_in_git
        || file.oversized
    {
        return filter_and_apply_overrides(raw, config, None);
    }

    let Some(lang) = Lang::from_path(&file.path) else {
        return filter_and_apply_overrides(raw, config, None);
    };

    let Some(post_content) = file.post_content.as_deref() else {
        return filter_and_apply_overrides(raw, config, None);
    };

    if post_content.len() > config.max_file_bytes
        || is_minified_or_generated(post_content, config.max_line_len)
    {
        return filter_and_apply_overrides(raw, config, None);
    }

    let suppressions = InlineSuppressions::parse(post_content);
    let Some(post_tree) = lang.parse(post_content) else {
        return filter_and_apply_overrides(raw, config, Some(&suppressions));
    };

    let pre_tree = file.pre_content.as_deref().and_then(|pre| {
        if pre.len() > config.max_file_bytes || is_minified_or_generated(pre, config.max_line_len) {
            None
        } else {
            lang.parse(pre)
        }
    });

    if !file.added_lines.is_empty() {
        if is_rule_enabled(config, "SL001") {
            errors::check_swallowed_errors(file, lang, &post_tree, post_content, config, &mut raw);
        }
        if is_rule_enabled(config, "SL002") {
            errors::check_stub_panics(file, lang, &post_tree, post_content, &mut raw);
        }
        if is_rule_enabled(config, "SL010") {
            tests::check_tautological_asserts(file, lang, &post_tree, post_content, &mut raw);
        }
        if should_run_warn_rule(config, "SL011", blocking_only) {
            tests::check_hollow_tests(
                file,
                lang,
                pre_tree.as_ref(),
                file.pre_content.as_deref(),
                &post_tree,
                post_content,
                &mut raw,
            );
        }
        if is_rule_enabled(config, "SL012") {
            tests::check_disabled_tests(file, lang, &post_tree, post_content, &mut raw);
        }
        if is_rule_enabled(config, "SL020") {
            bypass::check_suppression_bypasses(file, lang, &post_tree, post_content, &mut raw);
        }
        if should_run_warn_rule(config, "SL021", blocking_only) {
            bypass::check_lazy_any(file, lang, &post_tree, post_content, &mut raw);
        }
        if is_rule_enabled(config, "SL030") {
            placeholders::check_truncation_markers(file, lang, &post_tree, post_content, &mut raw);
        }
        if is_rule_enabled(config, "SL031") {
            placeholders::check_debug_leftovers(file, lang, &post_tree, post_content, &mut raw);
        }
        if should_run_warn_rule(config, "SL040", blocking_only)
            && let Some(idx) = dup_index
            && !Lang::is_dts(&file.path)
            && !is_test_file(&file.path, lang)
        {
            let pre_existing: std::collections::HashSet<(String, String)> =
                match (pre_tree.as_ref(), file.pre_content.as_deref()) {
                    (Some(pt), Some(pc)) => extract_qualifying_functions(pt, pc, lang)
                        .into_iter()
                        .map(|f| (f.name, f.hash))
                        .collect(),
                    _ => std::collections::HashSet::new(),
                };
            for func in extract_qualifying_functions(&post_tree, post_content, lang) {
                if pre_existing.contains(&(func.name.clone(), func.hash.clone())) {
                    continue;
                }
                if file
                    .added_lines
                    .range(func.line..=func.end_line)
                    .next()
                    .is_none()
                {
                    continue;
                }
                if let Some(m) =
                    idx.find_duplicate(&func.lang_family, &func.hash, &file.path, func.line)
                {
                    raw.push(Finding::new(
                        "SL040",
                        "duplicate-helper",
                        Severity::Warn,
                        &file.path,
                        func.line,
                        func.end_line,
                        Some(func.name.clone()),
                        format!(
                            "function '{}' duplicates '{}' at {}:{}",
                            func.name, m.name, m.path, m.line
                        ),
                        format!(
                            "Reuse '{}' from {}:{} instead of duplicating it",
                            m.name, m.path, m.line
                        ),
                    ));
                }
            }
        }
    }

    if is_rule_enabled(config, "SL013")
        && let (Some(pre_t), Some(pre_c)) = (pre_tree.as_ref(), file.pre_content.as_deref())
    {
        let baseline_counts = opts
            .baseline_test_assertions
            .and_then(|m| m.get(&file.path));
        tests::check_deleted_assertions(
            file,
            lang,
            pre_t,
            pre_c,
            &post_tree,
            post_content,
            baseline_counts,
            &mut raw,
        );
    }

    if should_run_warn_rule(config, "SL043", blocking_only)
        && let (Some(pre_t), Some(pre_c)) = (pre_tree.as_ref(), file.pre_content.as_deref())
    {
        structural::check_comment_only_churn(
            file,
            lang,
            pre_t,
            pre_c,
            &post_tree,
            post_content,
            &mut raw,
        );
    }

    filter_and_apply_overrides(raw, config, Some(&suppressions))
}

fn filter_and_apply_overrides(
    raw: Vec<Finding>,
    config: &Config,
    suppressions: Option<&InlineSuppressions>,
) -> Vec<Finding> {
    raw.into_iter()
        .filter_map(|mut f| {
            if suppressions.is_some_and(|s| s.is_suppressed(&f.rule_id, f.line)) {
                return None;
            }
            let sev = map_severity(config, &f.rule_id, f.severity)?;
            f.severity = sev;
            Some(f)
        })
        .collect()
}
