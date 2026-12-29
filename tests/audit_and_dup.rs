use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use sloptrap::audit::{diff_line_numbers, run_audit};
use sloptrap::config::Config;
use sloptrap::diff::{ChangeStatus, ChangedFile};
use sloptrap::dup_index::{CACHE_SCHEMA_VERSION, DupIndex};
use sloptrap::rules::{Severity, analyze_files_with_dup};
use tempfile::TempDir;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_sloptrap")
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("failed to execute git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn init_repo() -> TempDir {
    let tmp = TempDir::new().unwrap();
    git(tmp.path(), &["init"]);
    git(tmp.path(), &["config", "user.name", "Test"]);
    git(tmp.path(), &["config", "user.email", "test@example.com"]);
    git(tmp.path(), &["config", "core.autocrlf", "false"]);
    tmp
}

const HELPER_ORIGINAL: &str = r#"
export function normalizeScores(scores: number[], factor: number): number[] {
  const result: number[] = [];
  for (let i = 0; i < scores.length; i++) {
    const raw = scores[i];
    if (raw < 0) {
      result.push(0);
      continue;
    }
    const scaled = raw * factor;
    if (scaled > 100) {
      result.push(100);
    } else {
      result.push(Math.round(scaled));
    }
  }
  return result;
}
"#;

const HELPER_RENAMED: &str = r#"
export function clampValues(items: number[], scale: number): number[] {
  const out: number[] = [];
  for (let idx = 0; idx < items.length; idx++) {
    const val = items[idx];
    if (val < 0) {
      out.push(0);
      continue;
    }
    const next = val * scale;
    if (next > 100) {
      out.push(100);
    } else {
      out.push(Math.round(next));
    }
  }
  return out;
}
"#;

const HELPER_DIFF_CALLEE: &str = r#"
export function processOrders(items: number[], scale: number): number[] {
  const out: number[] = [];
  for (let idx = 0; idx < items.length; idx++) {
    const val = items[idx];
    if (val < 0) {
      out.push(0);
      continue;
    }
    const next = val * scale;
    if (next > 100) {
      out.push(100);
    } else {
      out.push(Math.floor(next));
    }
  }
  return out;
}
"#;

#[test]
fn sl040_detects_alpha_renamed_duplicate_and_skips_different_callees() {
    let repo = TempDir::new().unwrap();
    let cache = TempDir::new().unwrap();
    let cfg = Config::default();

    std::fs::create_dir_all(repo.path().join("src")).unwrap();
    std::fs::write(repo.path().join("src/orig.ts"), HELPER_ORIGINAL).unwrap();
    std::fs::write(repo.path().join("src/dup.ts"), HELPER_RENAMED).unwrap();
    std::fs::write(repo.path().join("src/other.ts"), HELPER_DIFF_CALLEE).unwrap();
    // Test file must be ignored by dup index
    std::fs::write(repo.path().join("src/orig.test.ts"), HELPER_ORIGINAL).unwrap();

    let idx = DupIndex::build_or_update_in_cache_dir(repo.path(), &cfg, cache.path());
    assert_eq!(idx.files_parsed(), 3, "test file must not be indexed");
    assert_eq!(idx.cache_hits(), 0);

    // 1. Renamed duplicate -> SL040 Warn
    let dup_file = ChangedFile {
        path: "src/dup.ts".to_string(),
        old_path: None,
        status: ChangeStatus::Added,
        added_lines: (1..=HELPER_RENAMED.lines().count()).collect(),
        deleted_lines: BTreeSet::new(),
        pre_content: None,
        post_content: Some(HELPER_RENAMED.to_string()),
        binary_in_git: false,
        oversized: false,
    };
    let f_dup = analyze_files_with_dup(&[dup_file], &cfg, Some(&idx));
    assert_eq!(f_dup.len(), 1, "expected 1 SL040 warning, got: {f_dup:?}");
    assert_eq!(f_dup[0].rule_id, "SL040");
    assert_eq!(f_dup[0].severity, Severity::Warn);
    assert!(f_dup[0].evidence.contains("normalizeScores"));

    // 2. Different callee (Math.floor vs Math.round) -> ZERO findings
    let other_file = ChangedFile {
        path: "src/other.ts".to_string(),
        old_path: None,
        status: ChangeStatus::Added,
        added_lines: (1..=HELPER_DIFF_CALLEE.lines().count()).collect(),
        deleted_lines: BTreeSet::new(),
        pre_content: None,
        post_content: Some(HELPER_DIFF_CALLEE.to_string()),
        binary_in_git: false,
        oversized: false,
    };
    let f_other = analyze_files_with_dup(&[other_file], &cfg, Some(&idx));
    assert!(
        f_other.is_empty(),
        "different callee must NOT match SL040: {f_other:?}"
    );
}

#[test]
fn sl040_skips_small_and_branchless_functions() {
    let repo = TempDir::new().unwrap();
    let cache = TempDir::new().unwrap();
    let cfg = Config::default();

    let small =
        "export function add(a: number, b: number) { if (a > b) { return a; } return b; }\n";
    let branchless = r#"
export function linear(a: number, b: number, c: number) {
  const x1 = a + 1;
  const x2 = x1 + 2;
  const x3 = x2 + 3;
  const x4 = x3 + 4;
  const x5 = x4 + 5;
  const x6 = x5 + 6;
  const x7 = x6 + b;
  const x8 = x7 + c;
  const x9 = x8 + 9;
  const x10 = x9 + 10;
  const x11 = x10 + 11;
  const x12 = x11 + 12;
  return x12;
}
"#;
    std::fs::write(repo.path().join("a.ts"), format!("{small}\n{branchless}")).unwrap();
    std::fs::write(repo.path().join("b.ts"), format!("{small}\n{branchless}")).unwrap();

    let idx = DupIndex::build_or_update_in_cache_dir(repo.path(), &cfg, cache.path());
    let f = ChangedFile {
        path: "b.ts".to_string(),
        old_path: None,
        status: ChangeStatus::Added,
        added_lines: (1..=30).collect(),
        deleted_lines: BTreeSet::new(),
        pre_content: None,
        post_content: Some(format!("{small}\n{branchless}")),
        binary_in_git: false,
        oversized: false,
    };
    assert!(analyze_files_with_dup(&[f], &cfg, Some(&idx)).is_empty());
}

#[test]
fn sl040_incremental_cache_hits_updates_prunes_and_recovers_from_corruption() {
    let repo = TempDir::new().unwrap();
    let cache = TempDir::new().unwrap();
    let cfg = Config::default();

    std::fs::write(repo.path().join("a.ts"), HELPER_ORIGINAL).unwrap();
    std::fs::write(repo.path().join("b.ts"), HELPER_RENAMED).unwrap();

    let idx1 = DupIndex::build_or_update_in_cache_dir(repo.path(), &cfg, cache.path());
    assert_eq!(idx1.files_parsed(), 2);
    assert_eq!(idx1.cache_hits(), 0);

    // Warm run: 0 files parsed, 2 cache hits
    let idx2 = DupIndex::build_or_update_in_cache_dir(repo.path(), &cfg, cache.path());
    assert_eq!(idx2.files_parsed(), 0);
    assert_eq!(idx2.cache_hits(), 2);

    // Delete b.ts and modify a.ts (size changes)
    std::fs::remove_file(repo.path().join("b.ts")).unwrap();
    std::fs::write(
        repo.path().join("a.ts"),
        format!("{HELPER_ORIGINAL}\n// touched\n"),
    )
    .unwrap();
    let idx3 = DupIndex::build_or_update_in_cache_dir(repo.path(), &cfg, cache.path());
    assert_eq!(idx3.files_parsed(), 1);
    assert_eq!(idx3.cache_hits(), 0);

    // Corrupt cache file -> fail-open rebuild
    let dup_dir = cache.path().join("dup_index");
    let cache_file = std::fs::read_dir(&dup_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(
        cache_file
            .file_name()
            .unwrap()
            .to_string_lossy()
            .contains(&format!("_v{CACHE_SCHEMA_VERSION}.json"))
    );
    std::fs::write(&cache_file, b"{not valid json!!!").unwrap();

    let idx4 = DupIndex::build_or_update_in_cache_dir(repo.path(), &cfg, cache.path());
    assert_eq!(idx4.files_parsed(), 1);
    assert_eq!(idx4.cache_hits(), 0);
}

#[test]
fn pure_rust_diff_line_numbers_matches_edits() {
    let pre = "line1\nline2\nline3\nline4\n";
    let post = "line1\nchanged2\nline3\nadded\nline4\n";
    let (added, deleted) = diff_line_numbers(pre, post);
    assert_eq!(added, [2, 4].into_iter().collect());
    assert_eq!(deleted, [2].into_iter().collect());
}

#[test]
fn audit_command_scorecard_json_since_and_no_sl040() {
    let repo = init_repo();
    std::fs::create_dir_all(repo.path().join("src")).unwrap();

    // Commit 1: baseline helper + clean test
    std::fs::write(repo.path().join("src/orig.ts"), HELPER_ORIGINAL).unwrap();
    std::fs::write(
        repo.path().join("src/auth.test.ts"),
        "it('ok', () => {\n  expect(a).toBe(1);\n  expect(b).toBe(2);\n});\n",
    )
    .unwrap();
    git(repo.path(), &["add", "."]);
    git(repo.path(), &["commit", "-m", "initial baseline"]);
    git(repo.path(), &["tag", "v0.1.0"]);

    // Commit 2: duplicate helper (MUST NOT trigger SL040 in audit) + clean change
    std::fs::write(repo.path().join("src/dup.ts"), HELPER_RENAMED).unwrap();
    git(repo.path(), &["add", "."]);
    git(repo.path(), &["commit", "-m", "add helper copy"]);

    // Commit 3: real slop (empty catch + deleted assertions + debugger)
    std::fs::write(
        repo.path().join("src/bad.ts"),
        "export function f() { try { go(); } catch {} debugger; }\n",
    )
    .unwrap();
    std::fs::write(
        repo.path().join("src/auth.test.ts"),
        "it('ok', () => {\n  const x = 1;\n  void x;\n});\n",
    )
    .unwrap();
    git(repo.path(), &["add", "."]);
    git(repo.path(), &["commit", "-m", "agent sloppy fix"]);

    let cfg = Config::default();
    let report = run_audit(repo.path(), 30, None, &cfg).unwrap();
    assert_eq!(report.commits_scanned, 3);
    assert!(
        report.errors >= 3,
        "expected SL001+SL031+SL013 errors: {report:?}"
    );
    assert_eq!(report.top_commits[0].short_sha.len(), 7);
    assert!(
        report.by_rule.iter().all(|r| r.rule_id != "SL040"),
        "SL040 must be skipped in audit: {report:?}"
    );

    // CLI human scorecard
    let out_human = Command::new(bin())
        .args([
            "audit",
            "--commits",
            "30",
            "--path",
            repo.path().to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(out_human.status.success());
    let human = String::from_utf8_lossy(&out_human.stdout);
    assert!(human.contains("sloptrap audit -- last 3 commit(s)"));
    assert!(human.contains("BY RULE"));
    assert!(human.contains("TOP AFFECTED COMMITS"));
    assert!(human.contains("Run 'sloptrap init' to trap these before your agent stops."));

    // CLI --since <tag>
    let out_since = Command::new(bin())
        .args([
            "audit",
            "--since",
            "v0.1.0",
            "--format",
            "json",
            "--path",
            repo.path().to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(out_since.status.success());
    let json: serde_json::Value = serde_json::from_slice(&out_since.stdout).unwrap();
    assert_eq!(json["commits_scanned"], 2);
}

#[test]
fn audit_non_git_dir_fails_open_with_exit_0() {
    let tmp = TempDir::new().unwrap();
    let out = Command::new(bin())
        .args(["audit", "--path", tmp.path().to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("not a git repository"));
}
