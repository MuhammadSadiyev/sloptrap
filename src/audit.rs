use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

use rayon::prelude::*;
use serde::Serialize;

use crate::config::Config;
use crate::diff::{ChangeStatus, ChangedFile, DiffError, batch_read_blobs, find_repo_root};
use crate::lang::Lang;
use crate::rules::{Finding, Severity, analyze_files_with_dup};
use crate::util::{is_binary_bytes, normalize_newlines, normalize_rel_path};

const NULL_OID: &str = "0000000000000000000000000000000000000000";
const MAX_MYERS_DISTANCE: usize = 2000;

#[derive(Debug, Clone)]
struct RawFileChange {
    old_oid: String,
    new_oid: String,
    status: ChangeStatus,
    path: String,
    old_path: Option<String>,
}

#[derive(Debug, Clone)]
struct RawCommit {
    sha: String,
    short_sha: String,
    timestamp: i64,
    subject: String,
    files: Vec<RawFileChange>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuditRuleSummary {
    pub rule_id: String,
    pub rule_name: String,
    pub severity: Severity,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuditCommitSummary {
    pub sha: String,
    pub short_sha: String,
    pub timestamp: i64,
    pub subject: String,
    pub errors: usize,
    pub warnings: usize,
    pub rules: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuditReport {
    pub version: &'static str,
    pub commits_scanned: usize,
    pub files_scanned: usize,
    pub affected_commits: usize,
    pub errors: usize,
    pub warnings: usize,
    pub elapsed_ms: u128,
    pub by_rule: Vec<AuditRuleSummary>,
    pub top_commits: Vec<AuditCommitSummary>,
}

/// Runs `sloptrap audit` using a 2-subprocess architecture:
/// 1. Single `git log -n <N> --no-merges --raw --no-abbrev`
/// 2. Single `git cat-file --batch` for all deduplicated blob OIDs
///
/// Then runs pure-Rust line diff + AST analysis in parallel via `rayon` (SL040 skipped).
pub fn run_audit(
    dir: &Path,
    commits: usize,
    since: Option<&str>,
    config: &Config,
) -> Result<AuditReport, DiffError> {
    let started = Instant::now();
    let repo_root = find_repo_root(dir).ok_or(DiffError::NotAGitRepo)?;

    let raw_log = run_git_log_raw(&repo_root, commits, since)?;
    let parsed_commits = parse_git_log_raw(&raw_log);

    // Deduplicate all blob OIDs for non-excluded, supported source files (plus SL042-protected paths).
    let mut oid_set: BTreeSet<String> = BTreeSet::new();
    for c in &parsed_commits {
        for f in &c.files {
            let needs_content = !config.is_excluded(&f.path) && Lang::from_path(&f.path).is_some();
            if !needs_content {
                continue;
            }
            if !is_null_oid(&f.old_oid) && !matches!(f.status, ChangeStatus::Added) {
                oid_set.insert(f.old_oid.clone());
            }
            if !is_null_oid(&f.new_oid) && !matches!(f.status, ChangeStatus::Deleted) {
                oid_set.insert(f.new_oid.clone());
            }
        }
    }

    let oids: Vec<String> = oid_set.into_iter().collect();
    let blobs = if oids.is_empty() {
        std::collections::HashMap::new()
    } else {
        batch_read_blobs(&repo_root, &oids)?
    };

    // Analyze every commit in parallel via rayon (dup_index = None => SL040 skipped in audit).
    let per_commit: Vec<(RawCommit, usize, Vec<Finding>)> = parsed_commits
        .into_par_iter()
        .map(|commit| {
            let mut changed_files = Vec::with_capacity(commit.files.len());
            for fc in &commit.files {
                let protected_hit = config.is_protected(&fc.path)
                    || fc
                        .old_path
                        .as_deref()
                        .is_some_and(|o| config.is_protected(o));
                let is_supported =
                    !config.is_excluded(&fc.path) && Lang::from_path(&fc.path).is_some();
                if !protected_hit && !is_supported {
                    continue;
                }

                let pre_content = if is_supported
                    && !is_null_oid(&fc.old_oid)
                    && !matches!(fc.status, ChangeStatus::Added)
                {
                    blobs
                        .get(&fc.old_oid)
                        .and_then(|b| bytes_to_scannable_text(b, config.max_file_bytes))
                } else {
                    None
                };

                let (post_content, binary_in_git, oversized) = if is_supported
                    && !is_null_oid(&fc.new_oid)
                    && !matches!(fc.status, ChangeStatus::Deleted)
                {
                    match blobs.get(&fc.new_oid) {
                        Some(bytes) => {
                            if bytes.len() > config.max_file_bytes {
                                (None, false, true)
                            } else if is_binary_bytes(bytes) {
                                (None, true, false)
                            } else if let Ok(raw) = std::str::from_utf8(bytes) {
                                (Some(normalize_newlines(raw)), false, false)
                            } else {
                                (None, true, false)
                            }
                        }
                        None => (None, false, false),
                    }
                } else {
                    (None, false, false)
                };

                let (added_lines, deleted_lines) =
                    match (pre_content.as_deref(), post_content.as_deref()) {
                        (None, Some(post)) => {
                            ((1..=post.lines().count()).collect(), BTreeSet::new())
                        }
                        (Some(pre), Some(post)) => diff_line_numbers(pre, post),
                        (Some(pre), None) => (BTreeSet::new(), (1..=pre.lines().count()).collect()),
                        (None, None) => (BTreeSet::new(), BTreeSet::new()),
                    };

                changed_files.push(ChangedFile {
                    path: fc.path.clone(),
                    old_path: fc.old_path.clone(),
                    status: fc.status,
                    added_lines,
                    deleted_lines,
                    pre_content,
                    post_content,
                    binary_in_git,
                    oversized,
                });
            }

            let file_count = changed_files.len();
            let findings = analyze_files_with_dup(&changed_files, config, None);
            (commit, file_count, findings)
        })
        .collect();

    let commits_scanned = per_commit.len();
    let mut files_scanned = 0usize;
    let mut total_errors = 0usize;
    let mut total_warnings = 0usize;
    let mut affected_commits = 0usize;
    let mut rule_map: BTreeMap<(String, String, Severity), usize> = BTreeMap::new();
    let mut commit_summaries = Vec::new();

    for (commit, fcount, findings) in per_commit {
        files_scanned += fcount;
        if findings.is_empty() {
            continue;
        }
        affected_commits += 1;
        let mut c_err = 0usize;
        let mut c_warn = 0usize;
        let mut rule_ids: BTreeSet<String> = BTreeSet::new();

        for f in findings {
            match f.severity {
                Severity::Error => {
                    c_err += 1;
                    total_errors += 1;
                }
                Severity::Warn => {
                    c_warn += 1;
                    total_warnings += 1;
                }
            }
            rule_ids.insert(f.rule_id.clone());
            *rule_map
                .entry((f.rule_id, f.rule_name, f.severity))
                .or_insert(0) += 1;
        }

        commit_summaries.push(AuditCommitSummary {
            sha: commit.sha,
            short_sha: commit.short_sha,
            timestamp: commit.timestamp,
            subject: commit.subject,
            errors: c_err,
            warnings: c_warn,
            rules: rule_ids.into_iter().collect(),
        });
    }

    let mut by_rule: Vec<AuditRuleSummary> = rule_map
        .into_iter()
        .map(|((rule_id, rule_name, severity), count)| AuditRuleSummary {
            rule_id,
            rule_name,
            severity,
            count,
        })
        .collect();
    by_rule.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| b.count.cmp(&a.count))
            .then_with(|| a.rule_id.cmp(&b.rule_id))
    });

    commit_summaries.sort_by(|a, b| {
        b.errors
            .cmp(&a.errors)
            .then_with(|| b.warnings.cmp(&a.warnings))
            .then_with(|| b.timestamp.cmp(&a.timestamp))
    });
    commit_summaries.truncate(10);

    Ok(AuditReport {
        version: env!("CARGO_PKG_VERSION"),
        commits_scanned,
        files_scanned,
        affected_commits,
        errors: total_errors,
        warnings: total_warnings,
        elapsed_ms: started.elapsed().as_millis(),
        by_rule,
        top_commits: commit_summaries,
    })
}

fn is_commit_ref(repo_root: &Path, spec: &str) -> bool {
    let target = format!("{spec}^{{commit}}");
    Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", &target])
        .current_dir(repo_root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn run_git_log_raw(
    repo_root: &Path,
    commits: usize,
    since: Option<&str>,
) -> Result<String, DiffError> {
    let mut args = vec![
        "-c".to_string(),
        "core.quotepath=false".to_string(),
        "log".to_string(),
        format!("-n{commits}"),
        "--no-merges".to_string(),
        "--raw".to_string(),
        "--no-abbrev".to_string(),
        "--format=%x1eCOMMIT%x00%H%x00%h%x00%ct%x00%s".to_string(),
    ];

    if let Some(s) = since {
        if is_commit_ref(repo_root, s) {
            args.push(format!("{s}..HEAD"));
        } else {
            args.push(format!("--since={s}"));
        }
    }

    let out = Command::new("git")
        .args(&args)
        .current_dir(repo_root)
        .output()
        .map_err(|e| DiffError::GitFailed(format!("failed to run git log: {e}")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if stderr
            .to_ascii_lowercase()
            .contains("does not have any commits")
        {
            return Ok(String::new());
        }
        return Err(DiffError::GitFailed(stderr));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn parse_git_log_raw(raw: &str) -> Vec<RawCommit> {
    let mut commits = Vec::new();
    for chunk in raw.split('\x1e') {
        let chunk = chunk.trim_start_matches(&['\r', '\n'][..]);
        if chunk.is_empty() {
            continue;
        }
        let mut lines = chunk.lines();
        let Some(header) = lines.next() else {
            continue;
        };
        let Some(rest) = header.strip_prefix("COMMIT\0") else {
            continue;
        };
        let mut parts = rest.splitn(4, '\0');
        let sha = parts.next().unwrap_or("").to_string();
        let raw_short = parts.next().unwrap_or("");
        let short_sha = if raw_short.len() > 7 {
            raw_short[..7].to_string()
        } else {
            raw_short.to_string()
        };
        let timestamp = parts.next().unwrap_or("0").parse::<i64>().unwrap_or(0);
        let subject = parts.next().unwrap_or("").to_string();

        let mut files = Vec::new();
        for line in lines {
            let line = line.trim_end_matches('\r');
            if !line.starts_with(':') {
                continue;
            }
            if let Some(fc) = parse_raw_entry(line) {
                files.push(fc);
            }
        }
        commits.push(RawCommit {
            sha,
            short_sha,
            timestamp,
            subject,
            files,
        });
    }
    commits
}

/// Parses `:oldmode newmode oldoid newoid status\tpath[\tnewpath]`.
fn parse_raw_entry(line: &str) -> Option<RawFileChange> {
    let (meta, paths_str) = line.split_once('\t')?;
    let mut fields = meta[1..].split_whitespace();
    let _old_mode = fields.next()?;
    let _new_mode = fields.next()?;
    let old_oid = fields.next()?.to_string();
    let new_oid = fields.next()?.to_string();
    let status_tok = fields.next()?;
    let status_ch = status_tok.chars().next()?;

    let (status, path, old_path) = match status_ch {
        'A' => (ChangeStatus::Added, normalize_rel_path(paths_str), None),
        'D' => (ChangeStatus::Deleted, normalize_rel_path(paths_str), None),
        'M' | 'T' => (ChangeStatus::Modified, normalize_rel_path(paths_str), None),
        'R' | 'C' => {
            let (old_p, new_p) = paths_str.split_once('\t')?;
            (
                if status_ch == 'R' {
                    ChangeStatus::Renamed
                } else {
                    ChangeStatus::Added
                },
                normalize_rel_path(new_p),
                Some(normalize_rel_path(old_p)),
            )
        }
        _ => return None,
    };

    Some(RawFileChange {
        old_oid,
        new_oid,
        status,
        path,
        old_path,
    })
}

fn is_null_oid(oid: &str) -> bool {
    oid.is_empty() || oid == NULL_OID || oid.bytes().all(|b| b == b'0')
}

fn bytes_to_scannable_text(bytes: &[u8], max_bytes: usize) -> Option<String> {
    if bytes.len() > max_bytes || is_binary_bytes(bytes) {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    Some(normalize_newlines(text))
}

/// Pure-Rust line diff returning 1-indexed `(added_lines, deleted_lines)`.
/// Uses common prefix/suffix trimming + Myers O(ND) on 64-bit line hashes.
pub fn diff_line_numbers(pre: &str, post: &str) -> (BTreeSet<usize>, BTreeSet<usize>) {
    let a_lines: Vec<&str> = pre.lines().collect();
    let b_lines: Vec<&str> = post.lines().collect();

    let mut prefix = 0usize;
    while prefix < a_lines.len() && prefix < b_lines.len() && a_lines[prefix] == b_lines[prefix] {
        prefix += 1;
    }

    let mut a_end = a_lines.len();
    let mut b_end = b_lines.len();
    while a_end > prefix && b_end > prefix && a_lines[a_end - 1] == b_lines[b_end - 1] {
        a_end -= 1;
        b_end -= 1;
    }

    let mut added = BTreeSet::new();
    let mut deleted = BTreeSet::new();

    let a_mid = &a_lines[prefix..a_end];
    let b_mid = &b_lines[prefix..b_end];

    if a_mid.is_empty() {
        for i in 0..b_mid.len() {
            added.insert(prefix + i + 1);
        }
        return (added, deleted);
    }
    if b_mid.is_empty() {
        for i in 0..a_mid.len() {
            deleted.insert(prefix + i + 1);
        }
        return (added, deleted);
    }

    let a_hashes: Vec<u64> = a_mid.iter().map(|l| hash_line(l)).collect();
    let b_hashes: Vec<u64> = b_mid.iter().map(|l| hash_line(l)).collect();

    if let Some((del_rel, add_rel)) = myers_diff(&a_hashes, &b_hashes) {
        for i in del_rel {
            deleted.insert(prefix + i + 1);
        }
        for j in add_rel {
            added.insert(prefix + j + 1);
        }
    } else {
        // Edit distance exceeded safe cap: mark middle slice conservatively.
        for i in 0..a_mid.len() {
            deleted.insert(prefix + i + 1);
        }
        for j in 0..b_mid.len() {
            added.insert(prefix + j + 1);
        }
    }

    (added, deleted)
}

fn hash_line(line: &str) -> u64 {
    let h = blake3::hash(line.as_bytes());
    let b = h.as_bytes();
    u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

fn myers_diff(a: &[u64], b: &[u64]) -> Option<(Vec<usize>, Vec<usize>)> {
    let n = a.len();
    let m = b.len();
    let max_d = (n + m).min(MAX_MYERS_DISTANCE);
    let offset = max_d as isize;
    let size = 2 * max_d + 1;
    let mut v = vec![0isize; size];
    let mut trace: Vec<Vec<isize>> = Vec::new();

    let mut found_d = None;
    for d in 0..=max_d {
        let d_i = d as isize;
        trace.push(v.clone());
        let mut k = -d_i;
        while k <= d_i {
            let idx = (k + offset) as usize;
            let mut x = if k == -d_i || (k != d_i && v[idx - 1] < v[idx + 1]) {
                v[idx + 1]
            } else {
                v[idx - 1] + 1
            };
            let mut y = x - k;
            while (x as usize) < n && (y as usize) < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[idx] = x;
            if x as usize >= n && y as usize >= m {
                found_d = Some(d);
                break;
            }
            k += 2;
        }
        if found_d.is_some() {
            break;
        }
    }

    let final_d = found_d?;
    let mut x = n as isize;
    let mut y = m as isize;
    let mut deleted = Vec::new();
    let mut added = Vec::new();

    for d in (1..=final_d).rev() {
        let prev_v = &trace[d];
        let d_i = d as isize;
        let k = x - y;
        let idx = (k + offset) as usize;
        let prev_k = if k == -d_i || (k != d_i && prev_v[idx - 1] < prev_v[idx + 1]) {
            k + 1
        } else {
            k - 1
        };
        let prev_x = prev_v[(prev_k + offset) as usize];
        let prev_y = prev_x - prev_k;

        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
        }
        if x == prev_x {
            added.push(prev_y as usize);
        } else {
            deleted.push(prev_x as usize);
        }
        x = prev_x;
        y = prev_y;
    }

    deleted.reverse();
    added.reverse();
    Some((deleted, added))
}

pub fn format_audit_human(report: &AuditReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "sloptrap audit -- last {} commit(s) ({} file(s), {}ms, 0 LLM tokens)\n",
        report.commits_scanned, report.files_scanned, report.elapsed_ms
    ));
    out.push_str("------------------------------------------------------------------------\n");

    if report.errors == 0 && report.warnings == 0 {
        out.push_str("CLEAN: 0 error(s), 0 warning(s) across scanned commits.\n");
    } else {
        out.push_str(&format!(
            "{} error(s) | {} warning(s) | {} affected commit(s)\n",
            report.errors, report.warnings, report.affected_commits
        ));

        if !report.by_rule.is_empty() {
            out.push_str("\nBY RULE\n");
            for r in &report.by_rule {
                let sev = match r.severity {
                    Severity::Error => "error",
                    Severity::Warn => "warn ",
                };
                out.push_str(&format!(
                    "  {:<6} {:<20} {:<5} {:>4}\n",
                    r.rule_id, r.rule_name, sev, r.count
                ));
            }
        }

        if !report.top_commits.is_empty() {
            out.push_str("\nTOP AFFECTED COMMITS\n");
            for c in &report.top_commits {
                let rule_list = c.rules.join(", ");
                let subj = truncate(&c.subject, 44);
                out.push_str(&format!(
                    "  {}  {:>2} err, {:>2} warn  [{}]  {}\n",
                    c.short_sha, c.errors, c.warnings, rule_list, subj
                ));
            }
        }
    }

    out.push_str("\nRun 'sloptrap init' to trap these before your agent stops.\n");
    out
}

pub fn format_audit_json(report: &AuditReport) -> String {
    serde_json::to_string_pretty(report).unwrap_or_else(|_| "{}".to_string()) + "\n"
}

fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let t: String = s.chars().take(max_chars.saturating_sub(3)).collect();
        format!("{t}...")
    }
}
