use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use blake3::Hasher;
use ignore::WalkBuilder;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use tree_sitter::{Node, Tree};

use crate::config::Config;
use crate::lang::{Lang, is_comment_kind, is_in_rust_test_scope, is_test_file, node_text};
use crate::rules::walk_tree;
use crate::util::{
    atomic_write, cache_dir, canonical_repo_path, is_binary_bytes, is_minified_or_generated,
    normalize_newlines, normalize_rel_path,
};

pub const CACHE_SCHEMA_VERSION: u32 = 1;
pub const MIN_STMT_COUNT: usize = 12;
pub const MIN_NODE_COUNT: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexedFunction {
    pub name: String,
    pub line: usize,
    pub end_line: usize,
    pub lang_family: String,
    pub hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedFileEntry {
    mtime_secs: u64,
    mtime_nanos: u32,
    size: u64,
    functions: Vec<IndexedFunction>,
}

#[derive(Debug, Serialize, Deserialize)]
struct CacheFile {
    schema_version: u32,
    files: HashMap<String, CachedFileEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DupMatch {
    pub path: String,
    pub name: String,
    pub line: usize,
}

#[derive(Debug, Default)]
pub struct DupIndex {
    by_hash: HashMap<(String, String), Vec<DupMatch>>,
    cache_hits: usize,
    files_parsed: usize,
}

impl DupIndex {
    /// Builds or incrementally updates the duplicate-helper AST index using the OS cache dir.
    pub fn build_or_update(repo_root: &Path, config: &Config) -> Self {
        Self::build_or_update_in_cache_dir(repo_root, config, &cache_dir())
    }

    /// Builds or incrementally updates the index under an explicit `cache_root` (used by tests/benchmarks).
    pub fn build_or_update_in_cache_dir(
        repo_root: &Path,
        config: &Config,
        cache_root: &Path,
    ) -> Self {
        let cache_path = cache_file_path(repo_root, cache_root);
        let mut prev_files = load_cache(&cache_path);
        let mut next_files: HashMap<String, CachedFileEntry> = HashMap::new();
        let mut stale: Vec<(String, PathBuf, Lang, u64, u32, u64)> = Vec::new();
        let mut cache_hits = 0usize;
        let mut dirty = false;

        let walker = WalkBuilder::new(repo_root)
            .hidden(false)
            .git_ignore(true)
            .git_exclude(true)
            .filter_entry(|entry| {
                let name = entry.file_name().to_string_lossy();
                !matches!(
                    name.as_ref(),
                    ".git"
                        | "node_modules"
                        | "target"
                        | "dist"
                        | "build"
                        | "__pycache__"
                        | ".venv"
                        | "vendor"
                )
            })
            .build();

        let mut seen_paths = HashSet::new();
        for entry in walker.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Ok(rel) = path.strip_prefix(repo_root) else {
                continue;
            };
            let rel_norm = normalize_rel_path(&rel.to_string_lossy());
            let Some(lang) = Lang::from_path(&rel_norm) else {
                continue;
            };
            if Lang::is_dts(&rel_norm)
                || is_test_file(&rel_norm, lang)
                || config.is_excluded(&rel_norm)
            {
                continue;
            }
            let Ok(meta) = std::fs::metadata(path) else {
                continue;
            };
            let size = meta.len();
            if size > config.max_file_bytes as u64 {
                continue;
            }
            let (mtime_secs, mtime_nanos) = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| (d.as_secs(), d.subsec_nanos()))
                .unwrap_or((0, 0));

            seen_paths.insert(rel_norm.clone());

            if let Some(cached) = prev_files.remove(&rel_norm)
                && cached.size == size
                && cached.mtime_secs == mtime_secs
                && cached.mtime_nanos == mtime_nanos
            {
                next_files.insert(rel_norm, cached);
                cache_hits += 1;
            } else {
                stale.push((
                    rel_norm,
                    path.to_path_buf(),
                    lang,
                    mtime_secs,
                    mtime_nanos,
                    size,
                ));
            }
        }

        // Any entries still left in prev_files were deleted or newly ignored.
        if !prev_files.is_empty() || !stale.is_empty() {
            dirty = true;
        }

        let files_parsed = stale.len();
        let parsed_entries: Vec<(String, CachedFileEntry)> = stale
            .into_par_iter()
            .filter_map(|(rel, abs, lang, mtime_secs, mtime_nanos, size)| {
                let bytes = std::fs::read(&abs).ok()?;
                let functions = if is_binary_bytes(&bytes) {
                    Vec::new()
                } else if let Ok(raw) = std::str::from_utf8(&bytes) {
                    let norm = normalize_newlines(raw);
                    if is_minified_or_generated(&norm, config.max_line_len) {
                        Vec::new()
                    } else if let Some(tree) = lang.parse(&norm) {
                        extract_qualifying_functions(&tree, &norm, lang)
                    } else {
                        Vec::new()
                    }
                } else {
                    Vec::new()
                };
                Some((
                    rel,
                    CachedFileEntry {
                        mtime_secs,
                        mtime_nanos,
                        size,
                        functions,
                    },
                ))
            })
            .collect();

        for (rel, entry) in parsed_entries {
            next_files.insert(rel, entry);
        }

        if dirty {
            let payload = CacheFile {
                schema_version: CACHE_SCHEMA_VERSION,
                files: next_files.clone(),
            };
            if let Ok(json) = serde_json::to_vec(&payload) {
                // Fail-open: ignore cache write errors.
                let _ = atomic_write(&cache_path, &json);
            }
        }

        let mut by_hash: HashMap<(String, String), Vec<DupMatch>> = HashMap::new();
        for (path, entry) in next_files {
            for f in entry.functions {
                by_hash
                    .entry((f.lang_family, f.hash))
                    .or_default()
                    .push(DupMatch {
                        path: path.clone(),
                        name: f.name,
                        line: f.line,
                    });
            }
        }

        // Deterministic match ordering for reproducible findings.
        for matches in by_hash.values_mut() {
            matches.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.line.cmp(&b.line)));
        }

        Self {
            by_hash,
            cache_hits,
            files_parsed,
        }
    }

    pub fn cache_hits(&self) -> usize {
        self.cache_hits
    }

    pub fn files_parsed(&self) -> usize {
        self.files_parsed
    }

    /// Finds the first duplicate match at a different file/line from `(exclude_path, exclude_line)`.
    pub fn find_duplicate(
        &self,
        lang_family: &str,
        hash: &str,
        exclude_path: &str,
        exclude_line: usize,
    ) -> Option<&DupMatch> {
        let key = (lang_family.to_string(), hash.to_string());
        let matches = self.by_hash.get(&key)?;
        matches
            .iter()
            .find(|m| m.path != exclude_path || m.line != exclude_line)
    }
}

pub fn lang_family(lang: Lang) -> &'static str {
    match lang {
        Lang::TypeScript | Lang::Tsx | Lang::JavaScript => "js_ts",
        Lang::Python => "python",
        Lang::Rust => "rust",
        Lang::Go => "go",
    }
}

fn cache_file_path(repo_root: &Path, cache_root: &Path) -> PathBuf {
    let canon = canonical_repo_path(repo_root);
    let digest = blake3::hash(canon.as_bytes()).to_hex();
    let short_hash = &digest[..32];
    cache_root
        .join("dup_index")
        .join(format!("{short_hash}_v{CACHE_SCHEMA_VERSION}.json"))
}

fn load_cache(path: &Path) -> HashMap<String, CachedFileEntry> {
    let Ok(bytes) = std::fs::read(path) else {
        return HashMap::new();
    };
    let Ok(parsed) = serde_json::from_slice::<CacheFile>(&bytes) else {
        // Corrupt cache -> fail open and rebuild.
        return HashMap::new();
    };
    if parsed.schema_version != CACHE_SCHEMA_VERSION {
        return HashMap::new();
    }
    parsed.files
}

/// Extracts all qualifying prod functions meeting:
/// `(stmt_count >= 12 || node_count >= 40) && has_branch_or_loop`.
pub fn extract_qualifying_functions(tree: &Tree, source: &str, lang: Lang) -> Vec<IndexedFunction> {
    let bytes = source.as_bytes();
    let fam = lang_family(lang);
    let mut out = Vec::new();

    walk_tree(tree.root_node(), &mut |node| {
        if lang == Lang::Rust && is_in_rust_test_scope(node, bytes) {
            return;
        }
        let Some((name, params, body)) = extract_function_parts(node, bytes, lang) else {
            return;
        };
        let (stmt_count, node_count, has_branch) = measure_body(body, lang);
        if (stmt_count < MIN_STMT_COUNT && node_count < MIN_NODE_COUNT) || !has_branch {
            return;
        }

        let locals = collect_local_bindings(params, body, bytes, lang);
        let hash = canonical_body_hash(body, bytes, &locals, lang);

        out.push(IndexedFunction {
            name,
            line: node.start_position().row + 1,
            end_line: node.end_position().row + 1,
            lang_family: fam.to_string(),
            hash,
        });
    });

    out
}

fn extract_function_parts<'a>(
    node: Node<'a>,
    source: &[u8],
    lang: Lang,
) -> Option<(String, Option<Node<'a>>, Node<'a>)> {
    match lang {
        Lang::TypeScript | Lang::Tsx | Lang::JavaScript => match node.kind() {
            "function_declaration" | "generator_function_declaration" | "method_definition" => {
                let name = node_text(node.child_by_field_name("name")?, source).to_string();
                let params = node.child_by_field_name("parameters");
                let body = node.child_by_field_name("body")?;
                Some((name, params, body))
            }
            "variable_declarator" => {
                let val = node.child_by_field_name("value")?;
                if !matches!(
                    val.kind(),
                    "arrow_function" | "function_expression" | "function"
                ) {
                    return None;
                }
                let name = node_text(node.child_by_field_name("name")?, source).to_string();
                let params = val
                    .child_by_field_name("parameters")
                    .or_else(|| val.child_by_field_name("parameter"));
                let body = val.child_by_field_name("body")?;
                if body.kind() != "statement_block" {
                    return None;
                }
                Some((name, params, body))
            }
            _ => None,
        },
        Lang::Python => {
            if node.kind() != "function_definition" {
                return None;
            }
            let name = node_text(node.child_by_field_name("name")?, source).to_string();
            let params = node.child_by_field_name("parameters");
            let body = node.child_by_field_name("body")?;
            Some((name, params, body))
        }
        Lang::Rust => {
            if node.kind() != "function_item" {
                return None;
            }
            let name = node_text(node.child_by_field_name("name")?, source).to_string();
            let params = node.child_by_field_name("parameters");
            let body = node.child_by_field_name("body")?;
            Some((name, params, body))
        }
        Lang::Go => match node.kind() {
            "function_declaration" | "method_declaration" => {
                let name = node_text(node.child_by_field_name("name")?, source).to_string();
                let params = node.child_by_field_name("parameters");
                let body = node.child_by_field_name("body")?;
                Some((name, params, body))
            }
            _ => None,
        },
    }
}

fn measure_body(body: Node<'_>, lang: Lang) -> (usize, usize, bool) {
    let mut stmt_count = 0usize;
    let mut node_count = 0usize;
    let mut has_branch = false;

    walk_tree(body, &mut |n| {
        if is_comment_kind(n.kind()) {
            return;
        }
        if n.is_named() {
            node_count += 1;
        }
        let kind = n.kind();
        if is_statement_kind(kind, lang) {
            stmt_count += 1;
        }
        if is_branch_or_loop_kind(kind, lang) {
            has_branch = true;
        }
    });

    (stmt_count, node_count, has_branch)
}

fn is_statement_kind(kind: &str, _lang: Lang) -> bool {
    kind.ends_with("_statement")
        || kind.ends_with("_declaration")
        || matches!(
            kind,
            "if_expression"
                | "match_expression"
                | "for_expression"
                | "while_expression"
                | "loop_expression"
                | "let_declaration"
                | "expression_statement"
                | "short_var_declaration"
                | "assignment_statement"
                | "inc_statement"
                | "dec_statement"
                | "return_statement"
        )
}

fn is_branch_or_loop_kind(kind: &str, lang: Lang) -> bool {
    match lang {
        Lang::TypeScript | Lang::Tsx | Lang::JavaScript => matches!(
            kind,
            "if_statement"
                | "switch_statement"
                | "for_statement"
                | "for_in_statement"
                | "while_statement"
                | "do_statement"
                | "ternary_expression"
        ),
        Lang::Python => matches!(
            kind,
            "if_statement"
                | "match_statement"
                | "for_statement"
                | "while_statement"
                | "conditional_expression"
                | "list_comprehension"
                | "set_comprehension"
                | "dictionary_comprehension"
                | "generator_expression"
        ),
        Lang::Rust => matches!(
            kind,
            "if_expression"
                | "match_expression"
                | "for_expression"
                | "while_expression"
                | "loop_expression"
        ),
        Lang::Go => matches!(
            kind,
            "if_statement"
                | "expression_switch_statement"
                | "type_switch_statement"
                | "select_statement"
                | "for_statement"
        ),
    }
}

fn collect_local_bindings(
    params: Option<Node<'_>>,
    body: Node<'_>,
    source: &[u8],
    lang: Lang,
) -> HashSet<String> {
    let mut locals = HashSet::new();

    if let Some(p_node) = params {
        collect_param_names(p_node, source, lang, &mut locals);
    }

    walk_tree(body, &mut |n| match lang {
        Lang::TypeScript | Lang::Tsx | Lang::JavaScript => {
            if n.kind() == "variable_declarator"
                && let Some(name_node) = n.child_by_field_name("name")
            {
                collect_pattern_idents(name_node, source, &mut locals);
            } else if n.kind() == "catch_clause"
                && let Some(param) = n.child_by_field_name("parameter")
            {
                collect_pattern_idents(param, source, &mut locals);
            }
        }
        Lang::Python => {
            if n.kind() == "assignment"
                && let Some(left) = n.child_by_field_name("left")
                && left.kind() == "identifier"
            {
                locals.insert(node_text(left, source).to_string());
            } else if n.kind() == "for_statement"
                && let Some(left) = n.child_by_field_name("left")
            {
                collect_pattern_idents(left, source, &mut locals);
            }
        }
        Lang::Rust => {
            if n.kind() == "let_declaration"
                && let Some(pat) = n.child_by_field_name("pattern")
            {
                collect_pattern_idents(pat, source, &mut locals);
            } else if n.kind() == "for_expression"
                && let Some(pat) = n.child_by_field_name("pattern")
            {
                collect_pattern_idents(pat, source, &mut locals);
            }
        }
        Lang::Go => {
            if n.kind() == "short_var_declaration"
                && let Some(left) = n.child_by_field_name("left")
            {
                collect_pattern_idents(left, source, &mut locals);
            } else if n.kind() == "var_spec" {
                let mut c = n.walk();
                for child in n.children_by_field_name("name", &mut c) {
                    locals.insert(node_text(child, source).to_string());
                }
            }
        }
    });

    // Never alpha-rename keywords/self/this/cls.
    locals.remove("self");
    locals.remove("this");
    locals.remove("cls");
    locals.remove("_");
    locals
}

fn collect_param_names(params: Node<'_>, source: &[u8], lang: Lang, out: &mut HashSet<String>) {
    match lang {
        Lang::TypeScript | Lang::Tsx | Lang::JavaScript => {
            if params.kind() == "identifier" {
                out.insert(node_text(params, source).to_string());
                return;
            }
            let mut cursor = params.walk();
            for child in params.named_children(&mut cursor) {
                if let Some(pat) = child.child_by_field_name("pattern") {
                    collect_pattern_idents(pat, source, out);
                } else if matches!(
                    child.kind(),
                    "identifier" | "object_pattern" | "array_pattern"
                ) {
                    collect_pattern_idents(child, source, out);
                }
            }
        }
        Lang::Python => {
            let mut cursor = params.walk();
            for child in params.named_children(&mut cursor) {
                if child.kind() == "identifier" {
                    out.insert(node_text(child, source).to_string());
                } else if let Some(name) = child.child_by_field_name("name") {
                    collect_pattern_idents(name, source, out);
                }
            }
        }
        Lang::Rust => {
            let mut cursor = params.walk();
            for child in params.named_children(&mut cursor) {
                if child.kind() == "parameter"
                    && let Some(pat) = child.child_by_field_name("pattern")
                {
                    collect_pattern_idents(pat, source, out);
                }
            }
        }
        Lang::Go => {
            let mut cursor = params.walk();
            for child in params.named_children(&mut cursor) {
                if child.kind() == "parameter_declaration" {
                    let mut c2 = child.walk();
                    for name in child.children_by_field_name("name", &mut c2) {
                        out.insert(node_text(name, source).to_string());
                    }
                }
            }
        }
    }
}

fn collect_pattern_idents(node: Node<'_>, source: &[u8], out: &mut HashSet<String>) {
    walk_tree(node, &mut |n| {
        if n.kind() == "identifier" {
            // Skip type annotations inside patterns.
            if let Some(p) = n.parent()
                && matches!(
                    p.kind(),
                    "type_annotation" | "generic_type" | "scoped_type_identifier"
                )
            {
                return;
            }
            out.insert(node_text(n, source).to_string());
        }
    });
}

fn canonical_body_hash(
    body: Node<'_>,
    source: &[u8],
    locals: &HashSet<String>,
    lang: Lang,
) -> String {
    let mut hasher = Hasher::new();
    let mut rename_map: HashMap<String, u32> = HashMap::new();
    let mut next_id = 0u32;

    hash_node(
        body,
        source,
        locals,
        lang,
        &mut rename_map,
        &mut next_id,
        &mut hasher,
    );
    hasher.finalize().to_hex()[..32].to_string()
}

fn hash_node(
    node: Node<'_>,
    source: &[u8],
    locals: &HashSet<String>,
    lang: Lang,
    rename_map: &mut HashMap<String, u32>,
    next_id: &mut u32,
    hasher: &mut Hasher,
) {
    if is_comment_kind(node.kind()) {
        return;
    }

    if node.child_count() == 0 {
        let raw = node_text(node, source);
        if raw.trim().is_empty() {
            return;
        }
        hasher.update(&[0u8]);
        hasher.update(&node.kind_id().to_le_bytes());

        if is_local_var_position(node, lang) && locals.contains(raw) {
            let id = *rename_map.entry(raw.to_string()).or_insert_with(|| {
                let assigned = *next_id;
                *next_id += 1;
                assigned
            });
            hasher.update(b"__V");
            hasher.update(&id.to_le_bytes());
        } else {
            hasher.update(&(raw.len() as u32).to_le_bytes());
            hasher.update(raw.as_bytes());
        }
        return;
    }

    hasher.update(&[1u8]);
    hasher.update(&node.kind_id().to_le_bytes());

    let mut cursor = node.walk();
    if cursor.goto_first_child() {
        loop {
            hash_node(
                cursor.node(),
                source,
                locals,
                lang,
                rename_map,
                next_id,
                hasher,
            );
            if !cursor.goto_next_sibling() {
                break;
            }
        }
    }

    hasher.update(&[2u8]);
}

/// Returns true ONLY for identifier positions representing local variables (never callees,
/// member properties/fields, type identifiers, or macro names).
fn is_local_var_position(node: Node<'_>, lang: Lang) -> bool {
    if node.kind() != "identifier" {
        return false;
    }
    let Some(parent) = node.parent() else {
        return true;
    };

    // Preserve direct callee names (e.g. `fetchUsers(x)` vs `deleteOrders(x)`).
    if matches!(parent.kind(), "call_expression" | "call" | "new_expression")
        && let Some(func) = parent
            .child_by_field_name("function")
            .or_else(|| parent.child_by_field_name("constructor"))
        && func.id() == node.id()
    {
        return false;
    }

    // Preserve Rust macro names.
    if parent.kind() == "macro_invocation"
        && parent
            .child_by_field_name("macro")
            .is_some_and(|m| m.id() == node.id())
    {
        return false;
    }

    // Preserve member/property/attribute/field RHS names.
    if matches!(
        parent.kind(),
        "member_expression"
            | "attribute"
            | "field_expression"
            | "selector_expression"
            | "scoped_identifier"
    ) {
        let is_rhs = parent
            .child_by_field_name("property")
            .or_else(|| parent.child_by_field_name("attribute"))
            .or_else(|| parent.child_by_field_name("field"))
            .or_else(|| parent.child_by_field_name("name"))
            .is_some_and(|rhs| rhs.id() == node.id());
        if is_rhs {
            return false;
        }
    }

    // Preserve object key names in JS/TS/Python.
    if lang.is_js_or_ts()
        && parent.kind() == "pair"
        && parent
            .child_by_field_name("key")
            .is_some_and(|k| k.id() == node.id())
    {
        return false;
    }

    true
}
