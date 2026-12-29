use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use blake3::Hasher;
use serde::{Deserialize, Serialize};

use crate::config::{Config, NoSnapshotPolicy};
use crate::diff::{
    ChangeStatus, ChangedFile, DiffMode, collect_changes, collect_since_base_and_untracked,
    collect_working_tree_selective, read_head_oid, read_porcelain_status,
};
use crate::lang::{Lang, is_test_file};
use crate::rules::tests::extract_test_assertion_counts;
use crate::rules::{AnalyzeOptions, Finding, Severity, analyze_files_with_options};
use crate::util::{atomic_write, canonical_repo_path, is_minified_or_generated};

pub const STATE_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_STATE_TTL_SECS: u64 = 7 * 86_400;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDigest {
    pub blake3: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionState {
    pub schema_version: u32,
    pub updated_at_secs: u64,
    pub head_oid: Option<String>,
    pub was_clean: bool,
    pub dirty_files: BTreeMap<String, FileDigest>,
    pub baseline_findings: BTreeMap<String, usize>,
    pub baseline_test_assertions: BTreeMap<String, BTreeMap<String, usize>>,
    pub turn_blocks: u32,
    pub last_finding_fingerprint: Option<String>,
    pub turn_id: Option<String>,
}

#[derive(Debug)]
pub enum StopDecision {
    Allow {
        stderr_note: Option<String>,
    },
    Block {
        findings: Vec<Finding>,
        elapsed_ms: u128,
    },
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn sanitize_session_id(session_id: &str) -> String {
    let cleaned: String = session_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(96)
        .collect();
    if cleaned.is_empty() {
        "default".to_string()
    } else {
        cleaned
    }
}

pub fn state_root_dir(cache_root: &Path) -> PathBuf {
    cache_root.join("state")
}

/// Returns a worktree-safe state file path isolated by `(blake3(canonical_repo_root), session_id)`.
pub fn state_file_path(repo_root: &Path, session_id: &str, cache_root: &Path) -> PathBuf {
    let canon = canonical_repo_path(repo_root);
    let repo_hash = &blake3::hash(canon.as_bytes()).to_hex()[..32];
    let sess = sanitize_session_id(session_id);
    state_root_dir(cache_root)
        .join(repo_hash)
        .join(format!("{sess}.json"))
}

/// Lazily deletes `.json` state files older than `max_age_secs` (7 days default). Fail-open.
pub fn cleanup_expired_states(state_root: &Path, max_age_secs: u64) -> usize {
    let mut removed = 0usize;
    let Ok(repos) = std::fs::read_dir(state_root) else {
        return 0;
    };
    let now = SystemTime::now();
    for repo_entry in repos.flatten() {
        let repo_path = repo_entry.path();
        if !repo_path.is_dir() {
            continue;
        }
        let Ok(files) = std::fs::read_dir(&repo_path) else {
            continue;
        };
        for file_entry in files.flatten() {
            let p = file_entry.path();
            if p.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let expired = std::fs::metadata(&p)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|mtime| now.duration_since(mtime).ok())
                .is_some_and(|age| age.as_secs() > max_age_secs);
            if expired && std::fs::remove_file(&p).is_ok() {
                removed += 1;
            }
        }
        // Best-effort prune empty repo state subdir.
        let _ = std::fs::remove_dir(&repo_path);
    }
    removed
}

fn load_state(path: &Path) -> Option<SessionState> {
    let bytes = std::fs::read(path).ok()?;
    let state: SessionState = serde_json::from_slice(&bytes).ok()?;
    if state.schema_version != STATE_SCHEMA_VERSION {
        return None;
    }
    Some(state)
}

fn save_state(path: &Path, state: &SessionState) {
    if let Ok(json) = serde_json::to_vec(state) {
        let _ = atomic_write(path, &json);
    }
}

fn digest_text(content: &str) -> FileDigest {
    let bytes = content.as_bytes();
    FileDigest {
        blake3: blake3::hash(bytes).to_hex().to_string(),
        size: bytes.len() as u64,
    }
}

/// Computes a line-shift-resilient fingerprint using:
/// `(path, rule_id, enclosing_scope, normalized_snippet_hash)`.
pub fn finding_fingerprint(finding: &Finding, post_content: Option<&str>) -> String {
    let snippet_hash = normalized_snippet_hash(post_content, finding.line, finding.end_line);
    let mut hasher = Hasher::new();
    hasher.update(finding.path.as_bytes());
    hasher.update(&[0u8]);
    hasher.update(finding.rule_id.as_bytes());
    hasher.update(&[0u8]);
    hasher.update(finding.enclosing_scope.as_deref().unwrap_or("").as_bytes());
    hasher.update(&[0u8]);
    hasher.update(&snippet_hash);
    hasher.finalize().to_hex()[..32].to_string()
}

fn normalized_snippet_hash(post_content: Option<&str>, line: usize, end_line: usize) -> [u8; 32] {
    let mut hasher = Hasher::new();
    if let Some(content) = post_content {
        let lines: Vec<&str> = content.lines().collect();
        let start = line.saturating_sub(1);
        let stop = end_line.min(line.saturating_add(4)).min(lines.len());
        for ln in lines.get(start..stop).unwrap_or(&[]) {
            for ch in ln.chars() {
                if !ch.is_whitespace() {
                    let mut buf = [0u8; 4];
                    hasher.update(ch.encode_utf8(&mut buf).as_bytes());
                }
            }
            hasher.update(b"\n");
        }
    }
    *hasher.finalize().as_bytes()
}

/// Produces a deterministic hash for a set of blocking finding fingerprints.
pub fn batch_fingerprint(fingerprints: &[String]) -> String {
    let mut sorted = fingerprints.to_vec();
    sorted.sort();
    let mut hasher = Hasher::new();
    for fp in sorted {
        hasher.update(fp.as_bytes());
        hasher.update(&[0u8]);
    }
    hasher.finalize().to_hex()[..32].to_string()
}

fn build_file_content_map(files: &[ChangedFile]) -> BTreeMap<&str, &str> {
    files
        .iter()
        .filter_map(|f| Some((f.path.as_str(), f.post_content.as_deref()?)))
        .collect()
}

/// Captures the turn-start baseline snapshot.
/// Fast path: when `git status --porcelain` is empty, skips Tree-sitter entirely (`<10ms`).
pub fn capture_start_snapshot(
    repo_root: &Path,
    session_id: &str,
    turn_id: Option<String>,
    config: &Config,
    strict: bool,
    cache_root: &Path,
) {
    let _ = cleanup_expired_states(&state_root_dir(cache_root), DEFAULT_STATE_TTL_SECS);
    let path = state_file_path(repo_root, session_id, cache_root);
    let head_oid = read_head_oid(repo_root);

    let (has_tracked, untracked) = match read_porcelain_status(repo_root) {
        Ok(res) => res,
        Err(_) => return,
    };

    // Fast path: clean working tree -> write empty snapshot without running Tree-sitter!
    if !has_tracked && untracked.is_empty() {
        let state = SessionState {
            schema_version: STATE_SCHEMA_VERSION,
            updated_at_secs: now_secs(),
            head_oid,
            was_clean: true,
            dirty_files: BTreeMap::new(),
            baseline_findings: BTreeMap::new(),
            baseline_test_assertions: BTreeMap::new(),
            turn_blocks: 0,
            last_finding_fingerprint: None,
            turn_id,
        };
        save_state(&path, &state);
        return;
    }

    let Ok(changes) = collect_changes(repo_root, &DiffMode::WorkingTree, config) else {
        return;
    };

    let mut dirty_files = BTreeMap::new();
    let mut baseline_test_assertions = BTreeMap::new();
    for cf in &changes {
        if let Some(content) = cf.post_content.as_deref() {
            dirty_files.insert(cf.path.clone(), digest_text(content));
            if let Some(lang) = Lang::from_path(&cf.path)
                && (is_test_file(&cf.path, lang) || lang == Lang::Rust)
                && content.len() <= config.max_file_bytes
                && !is_minified_or_generated(content, config.max_line_len)
                && let Some(tree) = lang.parse(content)
            {
                let counts = extract_test_assertion_counts(&tree, content, lang);
                if !counts.is_empty() {
                    baseline_test_assertions.insert(cf.path.clone(), counts);
                }
            }
        } else if matches!(cf.status, ChangeStatus::Deleted) {
            dirty_files.insert(
                cf.path.clone(),
                FileDigest {
                    blake3: "DELETED".to_string(),
                    size: 0,
                },
            );
        }
    }

    let opts = AnalyzeOptions {
        dup_index: None,
        blocking_only: !strict,
        baseline_test_assertions: None,
    };
    let findings = analyze_files_with_options(&changes, config, &opts);
    let content_map = build_file_content_map(&changes);

    let mut baseline_findings: BTreeMap<String, usize> = BTreeMap::new();
    for f in &findings {
        if strict || f.severity == Severity::Error {
            let fp = finding_fingerprint(f, content_map.get(f.path.as_str()).copied());
            *baseline_findings.entry(fp).or_insert(0) += 1;
        }
    }

    let state = SessionState {
        schema_version: STATE_SCHEMA_VERSION,
        updated_at_secs: now_secs(),
        head_oid,
        was_clean: false,
        dirty_files,
        baseline_findings,
        baseline_test_assertions,
        turn_blocks: 0,
        last_finding_fingerprint: None,
        turn_id,
    };
    save_state(&path, &state);
}

/// Evaluates the Stop gate against the turn-start snapshot and circuit breaker.
pub fn evaluate_stop_gate(
    repo_root: &Path,
    session_id: &str,
    cursor_loop_count: Option<u32>,
    config: &Config,
    strict: bool,
    cache_root: &Path,
) -> StopDecision {
    let started = Instant::now();
    let state_path = state_file_path(repo_root, session_id, cache_root);
    let maybe_state = load_state(&state_path);

    let mut state = match maybe_state {
        Some(s) => s,
        None => {
            let (has_tracked, untracked) = match read_porcelain_status(repo_root) {
                Ok(res) => res,
                Err(_) => return StopDecision::Allow { stderr_note: None },
            };
            if !has_tracked && untracked.is_empty() {
                return StopDecision::Allow { stderr_note: None };
            }
            if config.hook_no_snapshot == NoSnapshotPolicy::WarnOnly {
                return StopDecision::Allow {
                    stderr_note: Some(
                        "sloptrap: no pre-turn snapshot for dirty working tree; skipping block (fail-open)"
                            .to_string(),
                    ),
                };
            }
            SessionState {
                schema_version: STATE_SCHEMA_VERSION,
                updated_at_secs: now_secs(),
                head_oid: read_head_oid(repo_root),
                was_clean: true,
                dirty_files: BTreeMap::new(),
                baseline_findings: BTreeMap::new(),
                baseline_test_assertions: BTreeMap::new(),
                turn_blocks: 0,
                last_finding_fingerprint: None,
                turn_id: None,
            }
        }
    };

    // Detect mid-turn git commit: compare snapshot.head_oid..working_tree!
    let current_head = read_head_oid(repo_root);
    let committed_mid_turn = match (state.head_oid.as_deref(), current_head.as_deref()) {
        (Some(base), Some(cur)) => base != cur,
        _ => false,
    };

    let all_changes = if committed_mid_turn {
        let base_oid = state.head_oid.clone().unwrap();
        collect_since_base_and_untracked(repo_root, &base_oid, config)
    } else {
        collect_working_tree_selective(repo_root, config, !strict)
    };

    let Ok(changes) = all_changes else {
        return StopDecision::Allow { stderr_note: None };
    };

    if changes.is_empty() {
        return StopDecision::Allow { stderr_note: None };
    }

    // Filter out dirty WIP files whose content has NOT changed since turn start.
    let active_changes: Vec<ChangedFile> = changes
        .into_iter()
        .filter(|cf| {
            let Some(prev_digest) = state.dirty_files.get(&cf.path) else {
                return true;
            };
            match cf.post_content.as_deref() {
                Some(content) => {
                    let cur = digest_text(content);
                    cur != *prev_digest
                }
                None if matches!(cf.status, ChangeStatus::Deleted) => {
                    prev_digest.blake3 != "DELETED"
                }
                None => false,
            }
        })
        .collect();

    if active_changes.is_empty() {
        return StopDecision::Allow { stderr_note: None };
    }

    // Hook mode never runs SL040 (dup_index = None) and skips warn-only rules unless --strict.
    let opts = AnalyzeOptions {
        dup_index: None,
        blocking_only: !strict,
        baseline_test_assertions: Some(&state.baseline_test_assertions),
    };
    let findings = analyze_files_with_options(&active_changes, config, &opts);
    let content_map = build_file_content_map(&active_changes);

    // Subtract baseline_findings multiset using (path, rule_id, enclosing_scope, normalized_snippet_hash).
    let mut remaining_baseline = state.baseline_findings.clone();
    let mut blocking = Vec::new();
    let mut blocking_fps = Vec::new();

    for f in findings {
        if !(strict || f.severity == Severity::Error) {
            continue;
        }
        let fp = finding_fingerprint(&f, content_map.get(f.path.as_str()).copied());
        if let Some(count) = remaining_baseline.get_mut(&fp)
            && *count > 0
        {
            *count -= 1;
            continue;
        }
        blocking_fps.push(fp);
        blocking.push(f);
    }

    if blocking.is_empty() {
        return StopDecision::Allow { stderr_note: None };
    }

    // Circuit breaker:
    // 1. Same exact batch fingerprint repeated consecutively -> release immediately.
    // 2. Total blocks in this turn >= max_hook_blocks (default 2) -> release immediately.
    let current_batch_fp = batch_fingerprint(&blocking_fps);
    if state.last_finding_fingerprint.as_deref() == Some(current_batch_fp.as_str()) {
        return StopDecision::Allow {
            stderr_note: Some(
                "sloptrap: circuit breaker released (same finding repeated; handing control back to user)"
                    .to_string(),
            ),
        };
    }
    if state.turn_blocks >= config.max_hook_blocks
        || cursor_loop_count.is_some_and(|c| c >= config.max_hook_blocks)
    {
        return StopDecision::Allow {
            stderr_note: Some(format!(
                "sloptrap: circuit breaker released (max_blocks={} reached; handing control back to user)",
                config.max_hook_blocks
            )),
        };
    }

    state.turn_blocks += 1;
    state.last_finding_fingerprint = Some(current_batch_fp);
    state.updated_at_secs = now_secs();
    save_state(&state_path, &state);

    StopDecision::Block {
        findings: blocking,
        elapsed_ms: started.elapsed().as_millis(),
    }
}
