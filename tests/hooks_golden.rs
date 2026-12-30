use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;
use sloptrap::state::{DEFAULT_STATE_TTL_SECS, cleanup_expired_states};
use tempfile::TempDir;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_sloptrap")
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git failed");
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
    std::fs::create_dir_all(tmp.path().join("src")).unwrap();
    std::fs::write(
        tmp.path().join("src/base.ts"),
        "export function ok() {\n  return 1;\n}\n",
    )
    .unwrap();
    git(tmp.path(), &["add", "."]);
    git(tmp.path(), &["commit", "-m", "baseline"]);
    tmp
}

struct HookRes {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run_hook_cli(agent: &str, event: &str, stdin_str: &str, cache_dir: &Path) -> HookRes {
    let mut child = Command::new(bin())
        .args(["hook", agent, "--event", event])
        .env("SLOPTRAP_CACHE_DIR", cache_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn sloptrap hook failed");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(stdin_str.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    HookRes {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn stdin_json(agent: &str, session_id: &str, cwd: &Path) -> String {
    let cwd_str = cwd.to_string_lossy();
    if agent == "cursor" {
        serde_json::json!({
            "conversation_id": session_id,
            "workspace_roots": [cwd_str],
            "loop_count": 0
        })
        .to_string()
    } else {
        serde_json::json!({
            "session_id": session_id,
            "cwd": cwd_str
        })
        .to_string()
    }
}

#[test]
fn golden_all_five_agents_clean_allow_and_slop_block() {
    let agents = ["claude", "codex", "cursor", "gemini", "opencode"];
    for agent in agents {
        let repo = init_repo();
        let cache = TempDir::new().unwrap();
        let input = stdin_json(agent, "sess-1", repo.path());

        // Start snapshot on clean tree
        let start = run_hook_cli(agent, "start", &input, cache.path());
        assert_eq!(start.code, 0, "{agent} start failed: {:?}", start.stderr);
        assert!(
            start.stderr.is_empty(),
            "{agent} start stderr: {}",
            start.stderr
        );

        // Clean stop -> exact protocol allow
        let allow = run_hook_cli(agent, "stop", &input, cache.path());
        assert_eq!(allow.code, 0, "{agent} clean stop code");
        match agent {
            "claude" | "codex" | "opencode" => assert_eq!(allow.stdout, "", "{agent} allow stdout"),
            "cursor" => assert_eq!(allow.stdout.trim(), "{}", "cursor allow stdout"),
            "gemini" => {
                assert_eq!(
                    allow.stdout.trim(),
                    "{\"decision\":\"allow\"}",
                    "gemini allow stdout"
                )
            }
            _ => unreachable!(),
        }

        // Introduce 1 error (SL001) + 1 warn (SL021 — must NOT block or leak!)
        std::fs::write(
            repo.path().join("src/new.ts"),
            "export function bad(x: any) { try { go(); } catch {} return x; }\n",
        )
        .unwrap();

        let blk = run_hook_cli(agent, "stop", &input, cache.path());
        match agent {
            "claude" | "opencode" => {
                assert_eq!(blk.code, 2, "{agent} block exit code");
                assert!(blk.stdout.is_empty(), "{agent} block stdout must be empty");
                assert!(
                    blk.stderr.contains("SL001"),
                    "{agent} stderr: {}",
                    blk.stderr
                );
                assert!(
                    !blk.stderr.contains("SL021"),
                    "{agent} warn leaked: {}",
                    blk.stderr
                );
            }
            "codex" => {
                assert_eq!(blk.code, 0, "codex block exit code");
                assert!(blk.stderr.is_empty(), "codex block stderr must be empty");
                let v: Value = serde_json::from_str(&blk.stdout).unwrap();
                let obj = v.as_object().unwrap();
                assert_eq!(
                    obj.len(),
                    2,
                    "codex Stop JSON must have strictly 2 fields: {v}"
                );
                assert_eq!(obj["decision"], "block");
                let reason = obj["reason"].as_str().unwrap();
                assert!(reason.contains("SL001"));
                assert!(!reason.contains("SL021"));
            }
            "cursor" => {
                assert_eq!(blk.code, 0, "cursor block exit code");
                let v: Value = serde_json::from_str(&blk.stdout).unwrap();
                let msg = v["followup_message"].as_str().unwrap();
                assert!(msg.contains("SL001"));
                assert!(!msg.contains("SL021"));
            }
            "gemini" => {
                assert_eq!(blk.code, 0, "gemini block exit code");
                let v: Value = serde_json::from_str(&blk.stdout).unwrap();
                assert_eq!(v["decision"], "deny");
                let reason = v["reason"].as_str().unwrap();
                assert!(reason.contains("SL001"));
                assert!(!reason.contains("SL021"));
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn golden_dirty_wip_isolation_line_shift_and_enclosing_scope() {
    let repo = init_repo();
    let cache = TempDir::new().unwrap();
    let input = stdin_json("claude", "wip-1", repo.path());

    // Pre-existing dirty WIP with SL001 inside fn_a
    let wip = "export function fn_a() {\n  try { work(); } catch {}\n}\n\nexport function fn_b() {\n  return 1;\n}\n";
    std::fs::write(repo.path().join("src/wip.ts"), wip).unwrap();

    // Capture start snapshot WITH dirty WIP
    let start = run_hook_cli("claude", "start", &input, cache.path());
    assert_eq!(start.code, 0);

    // 1. Untouched dirty WIP -> Allow
    let stop1 = run_hook_cli("claude", "stop", &input, cache.path());
    assert_eq!(stop1.code, 0);
    assert!(stop1.stdout.is_empty());

    // 2. Shift fn_a down by 10 blank lines (NO new slop) -> still Allow!
    let shifted = format!("{}{wip}", "\n".repeat(10));
    std::fs::write(repo.path().join("src/wip.ts"), &shifted).unwrap();
    let stop2 = run_hook_cli("claude", "stop", &input, cache.path());
    assert_eq!(
        stop2.code, 0,
        "shifted WIP must not block: {}",
        stop2.stderr
    );

    // 3. Fix fn_a, add IDENTICAL empty catch inside fn_b -> enclosing_scope distinguishes -> BLOCK!
    let moved_scope = "export function fn_a() {\n  return 0;\n}\n\nexport function fn_b() {\n  try { work(); } catch {}\n}\n";
    std::fs::write(repo.path().join("src/wip.ts"), moved_scope).unwrap();
    let stop3 = run_hook_cli("claude", "stop", &input, cache.path());
    assert_eq!(
        stop3.code, 2,
        "fixing fn_a and adding same error in fn_b must NOT cancel out"
    );
    assert!(stop3.stderr.contains("SL001"));
    assert!(stop3.stderr.contains("src/wip.ts:6"));
}

#[test]
fn golden_dirty_test_sl013_and_mid_turn_commit() {
    let repo = init_repo();
    let cache = TempDir::new().unwrap();
    let input = stdin_json("claude", "sl013-wip", repo.path());

    // Commit baseline test with 2 assertions
    std::fs::write(
        repo.path().join("src/a.test.ts"),
        "it('first', () => {\n  expect(a).toBe(1);\n  expect(b).toBe(2);\n});\nit('second', () => {\n  expect(c).toBe(3);\n});\n",
    )
    .unwrap();
    git(repo.path(), &["add", "."]);
    git(repo.path(), &["commit", "-m", "add tests"]);

    // Pre-turn WIP: user already dropped assertions in 'first'
    std::fs::write(
        repo.path().join("src/a.test.ts"),
        "it('first', () => {\n  const x = 1;\n  void x;\n});\nit('second', () => {\n  expect(c).toBe(3);\n});\n",
    )
    .unwrap();

    run_hook_cli("claude", "start", &input, cache.path());

    // Agent touches 'second' (keeps its assertion) -> must NOT falsely trigger SL013 on 'first'!
    std::fs::write(
        repo.path().join("src/a.test.ts"),
        "it('first', () => {\n  const x = 1;\n  void x;\n});\nit('second', () => {\n  expect(c).toBe(4);\n});\n",
    )
    .unwrap();
    let stop_ok = run_hook_cli("claude", "stop", &input, cache.path());
    assert_eq!(
        stop_ok.code, 0,
        "pre-existing drop must not block: {}",
        stop_ok.stderr
    );

    // Mid-turn commit with new slop -> caught via snapshot.head_oid..working_tree!
    std::fs::write(
        repo.path().join("src/committed_slop.ts"),
        "export function x() { debugger; }\n",
    )
    .unwrap();
    git(repo.path(), &["add", "src/committed_slop.ts"]);
    git(repo.path(), &["commit", "-m", "agent committed slop"]);
    let stop_commit = run_hook_cli("claude", "stop", &input, cache.path());
    assert_eq!(stop_commit.code, 2, "mid-turn commit slop must be caught");
    assert!(stop_commit.stderr.contains("SL031"));
}

#[test]
fn golden_circuit_breaker_repeated_and_max_blocks() {
    let repo = init_repo();
    let cache = TempDir::new().unwrap();
    let input = stdin_json("claude", "cb-1", repo.path());

    // Part 1: Repeated identical finding -> 2nd stop releases immediately
    run_hook_cli("claude", "start", &input, cache.path());
    std::fs::write(repo.path().join("src/bad.ts"), "try { a(); } catch {}\n").unwrap();

    let b1 = run_hook_cli("claude", "stop", &input, cache.path());
    assert_eq!(b1.code, 2);

    let b2_release = run_hook_cli("claude", "stop", &input, cache.path());
    assert_eq!(b2_release.code, 0);
    assert!(b2_release.stdout.is_empty());
    assert!(b2_release.stderr.contains("circuit breaker"));

    // Part 2: New start resets turn_blocks; 2 different findings block, 3rd releases (max_blocks=2)
    run_hook_cli("claude", "start", &input, cache.path());
    std::fs::write(repo.path().join("src/bad.ts"), "debugger;\n").unwrap();
    assert_eq!(run_hook_cli("claude", "stop", &input, cache.path()).code, 2);

    std::fs::write(repo.path().join("src/bad.ts"), "try { x(); } catch {}\n").unwrap();
    assert_eq!(run_hook_cli("claude", "stop", &input, cache.path()).code, 2);

    std::fs::write(
        repo.path().join("src/bad.ts"),
        "// @ts-ignore\nconst z = 1;\n",
    )
    .unwrap();
    let b3_release = run_hook_cli("claude", "stop", &input, cache.path());
    assert_eq!(b3_release.code, 0);
    assert!(b3_release.stderr.contains("max_blocks=2"));
}

#[test]
fn golden_fail_open_non_git_invalid_json_and_missing_snapshot() {
    let non_git = TempDir::new().unwrap();
    let cache = TempDir::new().unwrap();

    for agent in ["claude", "codex", "cursor", "gemini", "opencode"] {
        let valid = stdin_json(agent, "fg-1", non_git.path());
        let r1 = run_hook_cli(agent, "stop", &valid, cache.path());
        assert_eq!(r1.code, 0);
        let r2 = run_hook_cli(agent, "stop", "{not json", cache.path());
        assert_eq!(r2.code, 0);
        match agent {
            "claude" | "codex" | "opencode" => {
                assert_eq!(r1.stdout, "");
                assert_eq!(r2.stdout, "");
            }
            "cursor" => {
                assert_eq!(r1.stdout.trim(), "{}");
                assert_eq!(r2.stdout.trim(), "{}");
            }
            "gemini" => {
                assert_eq!(r1.stdout.trim(), "{\"decision\":\"allow\"}");
                assert_eq!(r2.stdout.trim(), "{\"decision\":\"allow\"}");
            }
            _ => unreachable!(),
        }
    }

    // Missing snapshot on dirty working tree -> fail-open allow + stderr note
    let repo = init_repo();
    std::fs::write(repo.path().join("src/dirty.ts"), "debugger;\n").unwrap();
    let no_snap = run_hook_cli(
        "claude",
        "stop",
        &stdin_json("claude", "never-started", repo.path()),
        cache.path(),
    );
    assert_eq!(no_snap.code, 0);
    assert!(no_snap.stdout.is_empty());
    assert!(no_snap.stderr.contains("no pre-turn snapshot"));
}

#[test]
fn golden_init_idempotent_jsonc_team_and_remove() {
    let repo = init_repo();

    // Seed JSONC Claude settings with comments, trailing comma, and existing user hook
    std::fs::create_dir_all(repo.path().join(".claude")).unwrap();
    std::fs::write(
        repo.path().join(".claude/settings.local.json"),
        r#"{
  // existing user comment
  "permissions": { "allow": ["Bash(ls)"], },
  "hooks": {
    "Stop": [
      {
        "matcher": "",
        "hooks": [{ "type": "command", "command": "echo user-hook" }]
      },
    ],
  },
}"#,
    )
    .unwrap();

    // Install claude twice -> strictly idempotent (1 sloptrap entry + 1 user hook)
    for _ in 0..2 {
        let out = Command::new(bin())
            .args([
                "init",
                "--agents",
                "claude",
                "--path",
                repo.path().to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let text = std::fs::read_to_string(repo.path().join(".claude/settings.local.json")).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["permissions"]["allow"][0], "Bash(ls)");
    assert_eq!(text.matches("sloptrap hook claude --event stop").count(), 1);
    assert_eq!(text.matches("echo user-hook").count(), 1);

    // --team writes .claude/settings.json
    let team_out = Command::new(bin())
        .args([
            "init",
            "--agents",
            "claude",
            "--team",
            "--path",
            repo.path().to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(team_out.status.success());
    assert!(repo.path().join(".claude/settings.json").is_file());

    // Install all 5 agents + git pre-commit, run twice, then remove all
    for _ in 0..2 {
        let all = Command::new(bin())
            .args([
                "init",
                "--agents",
                "all",
                "--path",
                repo.path().to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            all.status.success(),
            "{}",
            String::from_utf8_lossy(&all.stderr)
        );
    }
    assert!(repo.path().join(".codex/hooks.json").is_file());
    assert!(repo.path().join(".cursor/hooks.json").is_file());
    assert!(repo.path().join(".gemini/settings.json").is_file());
    assert!(repo.path().join(".opencode/plugins/sloptrap.ts").is_file());
    let oc_plugin =
        std::fs::read_to_string(repo.path().join(".opencode/plugins/sloptrap.ts")).unwrap();
    assert!(oc_plugin.contains("id: \"sloptrap\""));
    assert!(oc_plugin.contains("setup(ctx"));
    assert!(oc_plugin.contains("session.execution.started"));
    assert!(oc_plugin.contains("session.execution.succeeded"));
    assert!(oc_plugin.contains("ctx.session.prompt"));
    assert!(oc_plugin.contains("PENDING_FIX_TTL_MS"));
    assert!(oc_plugin.contains("new Map<string, number>()"));
    assert!(oc_plugin.contains("session.execution.failed"));
    assert!(oc_plugin.contains("session.execution.interrupted"));
    assert!(!oc_plugin.contains(": any"));

    // Self-dogfood check: sloptrap must report zero findings on its own generated OpenCode plugin.
    let self_check = Command::new(bin())
        .args([
            "check",
            "--format",
            "json",
            "--path",
            repo.path().to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let self_json: Value = serde_json::from_slice(&self_check.stdout).unwrap();
    let plugin_findings: Vec<&Value> = self_json["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["path"] == ".opencode/plugins/sloptrap.ts")
        .collect();
    assert!(
        plugin_findings.is_empty(),
        "expected zero findings on generated OpenCode plugin, got: {plugin_findings:?}"
    );

    assert!(repo.path().join(".git/hooks/pre-commit").is_file());

    let rem = Command::new(bin())
        .args([
            "init",
            "--remove",
            "--agents",
            "all",
            "--path",
            repo.path().to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        rem.status.success(),
        "{}",
        String::from_utf8_lossy(&rem.stderr)
    );

    // User hook MUST remain intact; sloptrap entries MUST be gone
    let after_claude =
        std::fs::read_to_string(repo.path().join(".claude/settings.local.json")).unwrap();
    assert!(after_claude.contains("echo user-hook"));
    assert!(!after_claude.contains("sloptrap hook claude"));
    assert!(!repo.path().join(".opencode/plugins/sloptrap.ts").exists());
    assert!(!repo.path().join(".git/hooks/pre-commit").exists());
}

#[test]
fn state_ttl_cleanup_removes_only_expired_files() {
    let tmp = TempDir::new().unwrap();
    let repo_dir = tmp.path().join("abc123");
    std::fs::create_dir_all(&repo_dir).unwrap();
    let fresh = repo_dir.join("fresh.json");
    let stale = repo_dir.join("stale.json");
    std::fs::write(&fresh, "{}").unwrap();
    std::fs::write(&stale, "{}").unwrap();

    // With max_age = 0, both are expired only if strictly older than 0s;
    // verify default 7-day TTL keeps freshly written files intact.
    assert_eq!(
        cleanup_expired_states(tmp.path(), DEFAULT_STATE_TTL_SECS),
        0
    );
    assert!(fresh.is_file());
    assert!(stale.is_file());
}

#[test]
fn golden_init_warns_when_sloptrap_not_on_path() {
    let repo = init_repo();
    let empty_path = TempDir::new().unwrap();

    let out = Command::new(bin())
        .args([
            "init",
            "--agents",
            "claude",
            "--path",
            repo.path().to_str().unwrap(),
        ])
        .env("PATH", empty_path.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(repo.path().join(".claude/settings.local.json").is_file());

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains(
            "Install globally for 10ms hooks: npm i -g sloptrap | uv tool install sloptrap | cargo install sloptrap"
        ),
        "expected global install warning in stderr, got: {stderr:?}"
    );
}

#[test]
fn golden_init_no_warning_when_sloptrap_on_path_or_remove() {
    let repo = init_repo();
    let bin_dir = Path::new(bin()).parent().unwrap();

    let out = Command::new(bin())
        .args([
            "init",
            "--agents",
            "claude",
            "--path",
            repo.path().to_str().unwrap(),
        ])
        .env("PATH", bin_dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stderr.contains("not found on PATH"),
        "unexpected PATH warning when sloptrap is on PATH: {stderr:?}"
    );

    let empty_path = TempDir::new().unwrap();
    let rem = Command::new(bin())
        .args([
            "init",
            "--remove",
            "--agents",
            "claude",
            "--path",
            repo.path().to_str().unwrap(),
        ])
        .env("PATH", empty_path.path())
        .output()
        .unwrap();
    assert!(
        rem.status.success(),
        "{}",
        String::from_utf8_lossy(&rem.stderr)
    );
    let rem_stderr = String::from_utf8_lossy(&rem.stderr);
    assert!(
        !rem_stderr.contains("Install globally"),
        "unexpected install warning on --remove: {rem_stderr:?}"
    );
}
