use std::collections::HashSet;

use blake3::Hasher;
use tree_sitter::{Node, Tree};

use crate::config::Config;
use crate::diff::{ChangeStatus, ChangedFile};
use crate::lang::{Lang, is_comment_kind, node_text};
use crate::rules::{Finding, Severity, walk_tree};

/// SL042: Protected path modification.
/// Runs BEFORE binary/oversized/minified/language skips.
pub fn check_protected_path(file: &ChangedFile, config: &Config, out: &mut Vec<Finding>) {
    let matched = if config.is_protected(&file.path) {
        Some(file.path.as_str())
    } else if let Some(old) = file.old_path.as_deref()
        && config.is_protected(old)
    {
        Some(old)
    } else {
        None
    };

    if let Some(p) = matched {
        let verb = match file.status {
            ChangeStatus::Added => "added",
            ChangeStatus::Modified => "modified",
            ChangeStatus::Deleted => "deleted",
            ChangeStatus::Renamed => "renamed",
        };
        out.push(Finding::new(
            "SL042",
            "protected-path-touch",
            Severity::Error,
            &file.path,
            1,
            1,
            None,
            format!("protected path {verb}: {p}"),
            "Revert this file or confirm explicitly before touching protected paths",
        ));
    }
}

/// SL043: Pre-image AST vs post-image AST comment-only/formatting churn detector.
pub fn check_comment_only_churn(
    file: &ChangedFile,
    _lang: Lang,
    pre_tree: &Tree,
    pre_source: &str,
    post_tree: &Tree,
    post_source: &str,
    out: &mut Vec<Finding>,
) {
    if pre_source == post_source {
        return;
    }
    let pre_root = pre_tree.root_node();
    let post_root = post_tree.root_node();
    if pre_root.has_error() || post_root.has_error() {
        return;
    }

    let pre_hash = hash_non_comment_tokens(pre_root, pre_source.as_bytes());
    let post_hash = hash_non_comment_tokens(post_root, post_source.as_bytes());
    if pre_hash != post_hash {
        return;
    }

    // Allow pure doc-comment additions when no lines were deleted.
    if file.deleted_lines.is_empty()
        && all_added_lines_are_doc_comments(post_source, &file.added_lines)
    {
        return;
    }

    let line = file.added_lines.iter().next().copied().unwrap_or(1);
    out.push(Finding::new(
        "SL043",
        "comment-only-churn",
        Severity::Warn,
        &file.path,
        line,
        line,
        None,
        format!(
            "0 functional AST changes (+{}/-{} lines)",
            file.added_lines.len(),
            file.deleted_lines.len()
        ),
        "Revert comment-only or formatting churn outside the task scope",
    ));
}

fn hash_non_comment_tokens(root: Node<'_>, source: &[u8]) -> [u8; 32] {
    let mut hasher = Hasher::new();
    walk_tree(root, &mut |node| {
        if node.child_count() == 0 && !is_comment_kind(node.kind()) {
            let txt = node_text(node, source);
            if !txt.trim().is_empty() {
                hasher.update(&node.kind_id().to_le_bytes());
                hasher.update(&(txt.len() as u32).to_le_bytes());
                hasher.update(txt.as_bytes());
            }
        }
    });
    *hasher.finalize().as_bytes()
}

fn all_added_lines_are_doc_comments(
    post_source: &str,
    added_lines: &std::collections::BTreeSet<usize>,
) -> bool {
    if added_lines.is_empty() {
        return false;
    }
    let lines: Vec<&str> = post_source.lines().collect();
    let seen: HashSet<usize> = added_lines.iter().copied().collect();
    seen.into_iter().all(|ln| {
        let text = lines
            .get(ln.saturating_sub(1))
            .copied()
            .unwrap_or("")
            .trim();
        text.is_empty()
            || text.starts_with("///")
            || text.starts_with("//!")
            || text.starts_with("/**")
            || text.starts_with('*')
            || text.starts_with("*/")
    })
}
