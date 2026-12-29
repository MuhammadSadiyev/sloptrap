use std::path::Path;
use std::process::Command;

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
    git(tmp.path(), &["config", "user.name", "Test User"]);
    git(tmp.path(), &["config", "user.email", "test@example.com"]);
    git(tmp.path(), &["config", "core.autocrlf", "false"]);
    tmp
}

#[test]
fn non_git_dir_fails_open_with_exit_0() {
    let tmp = TempDir::new().unwrap();
    let out = Command::new(bin())
        .args(["check", "--path", tmp.path().to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success(), "expected exit 0 in non-git dir");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("not a git repository"));
}

#[test]
fn unborn_head_repo_scans_untracked_and_staged() {
    let repo = init_repo();
    std::fs::write(repo.path().join("app.ts"), "try { run(); } catch {}\n").unwrap();

    let out = Command::new(bin())
        .args([
            "check",
            "--format",
            "agent",
            "--path",
            repo.path().to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("app.ts:1 | SL001 |"));

    // Stage it and verify --staged works on unborn HEAD.
    git(repo.path(), &["add", "app.ts"]);
    let out_staged = Command::new(bin())
        .args([
            "check",
            "--staged",
            "--format",
            "json",
            "--path",
            repo.path().to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(out_staged.status.code(), Some(1));
    let json: serde_json::Value = serde_json::from_slice(&out_staged.stdout).unwrap();
    assert_eq!(json["errors"], 1);
}

#[test]
fn end_to_end_batch_preimage_all_formats_and_modes() {
    let repo = init_repo();
    std::fs::create_dir_all(repo.path().join("src")).unwrap();
    std::fs::write(
        repo.path().join("sloptrap.toml"),
        "protected_paths = [\"migrations/*.sql\"]\n",
    )
    .unwrap();
    std::fs::write(
        repo.path().join("src/user.test.ts"),
        "it('validates user', () => {\n  const u = getUser();\n  expect(u.id).toBe(1);\n  expect(u.ok).toBe(true);\n});\n",
    )
    .unwrap();
    std::fs::write(
        repo.path().join("src/util.ts"),
        "export function double(n: number) {\n  // multiply by two\n  return n * 2;\n}\n",
    )
    .unwrap();
    git(repo.path(), &["add", "."]);
    git(repo.path(), &["commit", "-m", "baseline"]);

    // Introduce AI slop:
    // 1. Delete all assertions in user.test.ts (SL013 error)
    std::fs::write(
        repo.path().join("src/user.test.ts"),
        "it('validates user', () => {\n  const u = getUser();\n  void u;\n});\n",
    )
    .unwrap();
    // 2. Comment-only churn in util.ts (SL043 warn)
    std::fs::write(
        repo.path().join("src/util.ts"),
        "export function double(n: number) {\n  // doubles n\n  return n * 2;\n}\n",
    )
    .unwrap();
    // 3. New untracked file with empty catch + debugger (SL001 error, SL031 error)
    std::fs::write(
        repo.path().join("src/new.ts"),
        "export function bad() {\n  try { go(); } catch {}\n  debugger;\n}\n",
    )
    .unwrap();
    // 4. Touch protected path (SL042 error)
    std::fs::create_dir_all(repo.path().join("migrations")).unwrap();
    std::fs::write(repo.path().join("migrations/001.sql"), "SELECT 1;\n").unwrap();

    // Test human format
    let out_human = Command::new(bin())
        .args(["check", "--path", repo.path().to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(out_human.status.code(), Some(1));
    let human = String::from_utf8_lossy(&out_human.stdout);
    assert!(human.contains("SL013"), "missing SL013 in:\n{human}");
    assert!(human.contains("SL001"), "missing SL001 in:\n{human}");
    assert!(human.contains("SL031"), "missing SL031 in:\n{human}");
    assert!(human.contains("SL042"), "missing SL042 in:\n{human}");
    assert!(human.contains("SL043"), "missing SL043 in:\n{human}");

    // Test agent format (strict compact pipe format)
    let out_agent = Command::new(bin())
        .args([
            "check",
            "--format",
            "agent",
            "--path",
            repo.path().to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(out_agent.status.code(), Some(1));
    let agent = String::from_utf8_lossy(&out_agent.stdout);
    for line in agent.lines() {
        assert_eq!(line.matches(" | ").count(), 3, "bad agent line: {line}");
    }

    // Test github format
    let out_gh = Command::new(bin())
        .args([
            "check",
            "--format",
            "github",
            "--path",
            repo.path().to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let gh = String::from_utf8_lossy(&out_gh.stdout);
    assert!(gh.contains("::error file=src/user.test.ts"));
    assert!(gh.contains("::warning file=src/util.ts"));

    // Test staged mode reads index post-image via cat-file --batch (not working tree)
    git(repo.path(), &["add", "src/util.ts"]);
    let out_staged = Command::new(bin())
        .args([
            "check",
            "--staged",
            "--format",
            "json",
            "--path",
            repo.path().to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        out_staged.status.code(),
        Some(0),
        "warn should not fail without --strict"
    );
    let json_staged: serde_json::Value = serde_json::from_slice(&out_staged.stdout).unwrap();
    assert_eq!(json_staged["errors"], 0);
    assert_eq!(json_staged["warnings"], 1);

    // Same staged mode with --strict exits 1
    let out_strict = Command::new(bin())
        .args([
            "check",
            "--staged",
            "--strict",
            "--path",
            repo.path().to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(out_strict.status.code(), Some(1));
}
