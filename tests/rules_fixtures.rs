use std::collections::BTreeSet;

use sloptrap::cli::OutputFormat;
use sloptrap::config::{Config, RuleSeverity};
use sloptrap::diff::{ChangeStatus, ChangedFile, find_repo_root, parse_unified_diff};
use sloptrap::output::format_findings;
use sloptrap::rules::{Finding, Severity, analyze_files};
use sloptrap::util::normalize_newlines;

fn added_file(path: &str, content: &str) -> ChangedFile {
    let norm = normalize_newlines(content);
    let added_lines: BTreeSet<usize> = (1..=norm.lines().count()).collect();
    ChangedFile {
        path: path.to_string(),
        old_path: None,
        status: ChangeStatus::Added,
        added_lines,
        deleted_lines: BTreeSet::new(),
        pre_content: None,
        post_content: Some(norm),
        binary_in_git: false,
        oversized: false,
    }
}

fn modified_file(path: &str, pre: &str, post: &str) -> ChangedFile {
    let pre_n = normalize_newlines(pre);
    let post_n = normalize_newlines(post);
    let pre_lines: Vec<&str> = pre_n.lines().collect();
    let post_lines: Vec<&str> = post_n.lines().collect();

    let mut added = BTreeSet::new();
    let mut deleted = BTreeSet::new();
    let max_len = pre_lines.len().max(post_lines.len());
    for i in 0..max_len {
        let p = pre_lines.get(i).copied();
        let q = post_lines.get(i).copied();
        if p != q {
            if q.is_some() {
                added.insert(i + 1);
            }
            if p.is_some() {
                deleted.insert(i + 1);
            }
        }
    }

    ChangedFile {
        path: path.to_string(),
        old_path: None,
        status: ChangeStatus::Modified,
        added_lines: added,
        deleted_lines: deleted,
        pre_content: Some(pre_n),
        post_content: Some(post_n),
        binary_in_git: false,
        oversized: false,
    }
}

fn scan(files: &[ChangedFile], config: &Config) -> Vec<Finding> {
    analyze_files(files, config)
}

fn ids(findings: &[Finding]) -> Vec<(&str, Severity)> {
    findings
        .iter()
        .map(|f| (f.rule_id.as_str(), f.severity))
        .collect()
}

// ============================================================
// SL001: swallowed-error
// ============================================================

#[test]
fn sl001_true_positives_all_languages() {
    let cfg = Config::default();

    let ts = added_file(
        "src/app.ts",
        r#"
export async function load() {
  try {
    return await fetch("/x");
  } catch (e) {}
  Promise.resolve(1).catch(() => {});
}
"#,
    );
    let ts_f = scan(&[ts], &cfg);
    assert_eq!(
        ts_f.iter()
            .filter(|f| f.rule_id == "SL001" && f.severity == Severity::Error)
            .count(),
        2
    );

    let py = added_file(
        "app.py",
        r#"
def load():
    try:
        do_work()
    except Exception:
        pass
"#,
    );
    assert_eq!(ids(&scan(&[py], &cfg)), vec![("SL001", Severity::Error)]);

    let go = added_file(
        "main.go",
        r#"
package main
func run() {
    err := doWork()
    if err != nil {
    }
}
"#,
    );
    assert_eq!(ids(&scan(&[go], &cfg)), vec![("SL001", Severity::Error)]);

    let rs = added_file(
        "src/lib.rs",
        r#"
pub fn run(res: Result<i32, String>) {
    match res {
        Ok(v) => println!("{v}"),
        Err(_) => {}
    }
}
"#,
    );
    assert_eq!(ids(&scan(&[rs], &cfg)), vec![("SL001", Severity::Error)]);
}

#[test]
fn sl001_allows_commented_or_handled_errors() {
    let cfg = Config::default();

    let ts = added_file(
        "src/app.ts",
        r#"
export function run() {
  try {
    cleanup();
  } catch {
    // intentional: cleanup is best-effort
  }
  try {
    work();
  } catch (err) {
    throw err;
  }
  Promise.resolve(1).catch(() => {
    /* ignore cancellation */
  });
}
"#,
    );
    assert!(scan(&[ts], &cfg).is_empty());

    let py = added_file(
        "app.py",
        r#"
def run():
    try:
        cleanup()
    except OSError:
        # intentional: file may already be gone
        pass
"#,
    );
    assert!(scan(&[py], &cfg).is_empty());

    let rs = added_file(
        "src/lib.rs",
        r#"
pub fn run(res: Result<(), ()>) {
    match res {
        Ok(()) => {}
        Err(_) => {
            // intentional: channel already closed
        }
    }
}
"#,
    );
    assert!(scan(&[rs], &cfg).is_empty());
}

// ============================================================
// SL002: stub-panic
// ============================================================

#[test]
fn sl002_true_positives_and_exemptions() {
    let cfg = Config::default();

    let rs = added_file(
        "src/lib.rs",
        "pub fn f() { todo!(); }\npub fn g() { unimplemented!(); }\n",
    );
    assert_eq!(
        scan(&[rs], &cfg)
            .iter()
            .filter(|f| f.rule_id == "SL002")
            .count(),
        2
    );

    let rs_test = added_file(
        "src/lib.rs",
        r#"
#[cfg(test)]
mod tests {
    #[test]
    fn ok() {
        todo!();
    }
}
"#,
    );
    assert!(scan(&[rs_test], &cfg).iter().all(|f| f.rule_id != "SL002"));

    let py = added_file(
        "svc.py",
        r#"
def run():
    raise NotImplementedError("later")
"#,
    );
    assert_eq!(ids(&scan(&[py], &cfg)), vec![("SL002", Severity::Error)]);

    let py_abs = added_file(
        "iface.py",
        r#"
from abc import ABC, abstractmethod
class Base(ABC):
    @abstractmethod
    def run(self):
        raise NotImplementedError
"#,
    );
    assert!(scan(&[py_abs], &cfg).is_empty());

    let ts = added_file(
        "src/svc.ts",
        "export function f() { throw new Error('Not implemented yet'); }\n",
    );
    assert_eq!(ids(&scan(&[ts], &cfg)), vec![("SL002", Severity::Error)]);

    let go = added_file(
        "svc.go",
        "package svc\nfunc f() { panic(\"not implemented\") }\n",
    );
    assert_eq!(ids(&scan(&[go], &cfg)), vec![("SL002", Severity::Error)]);
}

// ============================================================
// SL010: tautological-assert
// ============================================================

#[test]
fn sl010_catches_tautologies_and_skips_impure() {
    let cfg = Config::default();

    let ts = added_file(
        "src/app.test.ts",
        r#"
it("bad", () => {
  expect(true).toBe(true);
  expect(foo).toEqual(foo);
  assert.ok(true);
  assert.strictEqual(a, a);
});
it("good", () => {
  expect(next()).toBe(next());
  expect(actual).toBe(expected);
});
"#,
    );
    let ts_f = scan(&[ts], &cfg);
    assert_eq!(ts_f.iter().filter(|f| f.rule_id == "SL010").count(), 4);

    let py = added_file(
        "test_app.py",
        r#"
def test_bad():
    assert True
    assert x == x
def test_good():
    assert next_val() == next_val()
    assert a == b
"#,
    );
    let py_f = scan(&[py], &cfg);
    assert_eq!(py_f.iter().filter(|f| f.rule_id == "SL010").count(), 2);

    let rs = added_file(
        "tests/a.rs",
        r#"
#[test]
fn t() {
    assert!(true);
    assert_eq!(x, x);
    assert_eq!(next(), next());
    assert_eq!(a, b);
}
"#,
    );
    let rs_f = scan(&[rs], &cfg);
    assert_eq!(rs_f.iter().filter(|f| f.rule_id == "SL010").count(), 2);

    let go = added_file(
        "a_test.go",
        r#"
package a
func TestT(t *testing.T) {
    assert.True(t, true)
    require.Equal(t, x, x)
    assert.Equal(t, next(), next())
}
"#,
    );
    let go_f = scan(&[go], &cfg);
    assert_eq!(go_f.iter().filter(|f| f.rule_id == "SL010").count(), 2);
}

// ============================================================
// SL011: hollow-test (Warn only)
// ============================================================

#[test]
fn sl011_warns_only_on_hollow_new_tests() {
    let cfg = Config::default();

    let ts = added_file(
        "src/app.test.ts",
        r#"
it("hollow", () => {
  const x = 1 + 1;
});
it("uses helper", () => {
  verifyUser(buildUser());
});
it("smoke", () => {
  // smoke test: ensures init runs without error
  init();
});
"#,
    );
    let f = scan(&[ts], &cfg);
    assert_eq!(ids(&f), vec![("SL011", Severity::Warn)]);

    let rs = added_file(
        "src/lib.rs",
        r#"
#[test]
#[should_panic]
fn panics_ok() {
    panic!("boom");
}
"#,
    );
    assert!(scan(&[rs], &cfg).is_empty());
}

// ============================================================
// SL012: disabled-test
// ============================================================

#[test]
fn sl012_catches_unconditional_skips_allows_conditional() {
    let cfg = Config::default();

    let ts = added_file(
        "src/a.test.ts",
        "it.skip('x', () => { expect(1).toBe(1); });\nxit('y', () => { expect(1).toBe(2); });\n",
    );
    assert_eq!(
        scan(&[ts], &cfg)
            .iter()
            .filter(|f| f.rule_id == "SL012")
            .count(),
        2
    );

    let py = added_file(
        "test_a.py",
        r#"
@pytest.mark.skip(reason="flaky")
def test_bad():
    assert 1 == 2

@pytest.mark.skipif(True, reason="env")
def test_ok():
    assert 1 == 2
"#,
    );
    assert_eq!(ids(&scan(&[py], &cfg)), vec![("SL012", Severity::Error)]);

    let rs = added_file(
        "src/lib.rs",
        r#"
#[test]
#[ignore]
fn ignored() {
    assert_eq!(1, 2);
}
"#,
    );
    assert_eq!(ids(&scan(&[rs], &cfg)), vec![("SL012", Severity::Error)]);

    let go = added_file(
        "a_test.go",
        r#"
package a
func TestBad(t *testing.T) {
    t.Skip("broken")
}
func TestConditional(t *testing.T) {
    if testing.Short() {
        t.Skip("short mode")
    }
    t.Fatal("ok")
}
"#,
    );
    let go_f = scan(&[go], &cfg);
    assert_eq!(go_f.iter().filter(|f| f.rule_id == "SL012").count(), 1);
}

// ============================================================
// SL013: deleted-assertion (Full pre-image AST vs post-image AST)
// ============================================================

#[test]
fn sl013_zero_drop_errors_partial_warns_helper_passes() {
    let cfg = Config::default();

    // 3 -> 0 => Error
    let pre = r#"
it("checks user", () => {
  const u = getUser();
  expect(u.id).toBe(1);
  expect(u.name).toBe("alice");
  expect(u.active).toBe(true);
});
"#;
    let post_zero = r#"
it("checks user", () => {
  const u = getUser();
  void u;
});
"#;
    let f_zero = scan(&[modified_file("src/user.test.ts", pre, post_zero)], &cfg);
    assert_eq!(ids(&f_zero), vec![("SL013", Severity::Error)]);
    assert!(f_zero[0].evidence.contains("3 -> 0"));

    // 5 -> 3 => Warn
    let pre_five = r#"
it("checks all", () => {
  expect(a).toBe(1);
  expect(b).toBe(2);
  expect(c).toBe(3);
  expect(d).toBe(4);
  expect(e).toBe(5);
});
"#;
    let post_three = r#"
it("checks all", () => {
  expect(a).toBe(1);
  expect(b).toBe(2);
  expect(c).toBe(3);
});
"#;
    let f_partial = scan(
        &[modified_file("src/all.test.ts", pre_five, post_three)],
        &cfg,
    );
    assert_eq!(ids(&f_partial), vec![("SL013", Severity::Warn)]);
    assert!(f_partial[0].evidence.contains("5 -> 3"));

    // 3 -> 0 replaced by assertValidUser(u) => PASS
    let post_helper = r#"
it("checks user", () => {
  const u = getUser();
  assertValidUser(u);
});
"#;
    assert!(scan(&[modified_file("src/user.test.ts", pre, post_helper)], &cfg).is_empty());

    // Entire test deleted => PASS (not modified)
    let post_deleted = "export const helper = 1;\n";
    assert!(
        scan(
            &[modified_file("src/user.test.ts", pre, post_deleted)],
            &cfg
        )
        .is_empty()
    );
}

// ============================================================
// SL020: suppression-bypass & SL021: lazy-any
// ============================================================

#[test]
fn sl020_blanket_suppressions_vs_scoped() {
    let cfg = Config::default();

    let ts = added_file(
        "src/a.ts",
        r#"
// @ts-ignore
const a = 1;
// @ts-expect-error
const b = 2;
// @ts-expect-error: intentionally testing invalid payload
const c = 3;
/* eslint-disable */
const d = 4;
// eslint-disable-next-line no-console
const e = 5;
"#,
    );
    let ts_f = scan(&[ts], &cfg);
    assert_eq!(ts_f.iter().filter(|f| f.rule_id == "SL020").count(), 3);

    let py = added_file(
        "a.py",
        r#"
x = 1  # type: ignore
y = 2  # type: ignore[arg-type]
z = 3  # noqa
w = 4  # noqa: E501
"#,
    );
    let py_f = scan(&[py], &cfg);
    assert_eq!(py_f.iter().filter(|f| f.rule_id == "SL020").count(), 2);

    let go = added_file(
        "a.go",
        r#"
package a
func f() {
    //nolint
    x := 1
    //nolint:errcheck
    _ = x
}
"#,
    );
    let go_f = scan(&[go], &cfg);
    assert_eq!(go_f.iter().filter(|f| f.rule_id == "SL020").count(), 1);

    let rs = added_file(
        "src/a.rs",
        r#"
#[allow(warnings)]
pub fn f() {}
#[allow(clippy::too_many_arguments)]
pub fn g() {}
"#,
    );
    let rs_f = scan(&[rs], &cfg);
    assert_eq!(rs_f.iter().filter(|f| f.rule_id == "SL020").count(), 1);
}

#[test]
fn sl021_warns_lazy_any_and_skips_dts() {
    let cfg = Config::default();

    let ts = added_file(
        "src/a.ts",
        r#"
export function f(x: any) {
  const y = x as any;
  const z = y as unknown as string;
  return z;
}
"#,
    );
    let f = scan(&[ts], &cfg);
    assert_eq!(f.len(), 3);
    assert!(
        f.iter()
            .all(|x| x.rule_id == "SL021" && x.severity == Severity::Warn)
    );

    let dts = added_file("src/types.d.ts", "declare function f(x: any): any;\n");
    assert!(scan(&[dts], &cfg).is_empty());
}

// ============================================================
// SL030: truncation-marker & SL031: debug-leftover
// ============================================================

#[test]
fn sl030_comments_only_never_strings() {
    let cfg = Config::default();

    let ts = added_file(
        "src/a.ts",
        r#"
// ... rest of implementation
const msg = "// ... rest of implementation";
// TODO: optimize later
// TODO: implement caching
// TODO: implement
export { msg };
"#,
    );
    let f = scan(&[ts], &cfg);
    assert_eq!(f.iter().filter(|x| x.rule_id == "SL030").count(), 2);
}

#[test]
fn sl031_error_vs_warn_and_test_exempt() {
    let cfg = Config::default();

    let ts = added_file(
        "src/a.ts",
        "export function f() {\n  debugger;\n  console.log('hi');\n}\n",
    );
    let ts_f = scan(&[ts], &cfg);
    assert_eq!(
        ids(&ts_f),
        vec![("SL031", Severity::Error), ("SL031", Severity::Warn)]
    );

    let ts_test = added_file("src/a.test.ts", "debugger;\nconsole.log('hi');\n");
    assert!(scan(&[ts_test], &cfg).is_empty());

    let py = added_file("a.py", "def f():\n    breakpoint()\n");
    assert_eq!(ids(&scan(&[py], &cfg)), vec![("SL031", Severity::Error)]);

    let rs = added_file("src/a.rs", "pub fn f(x: i32) { dbg!(x); }\n");
    assert_eq!(ids(&scan(&[rs], &cfg)), vec![("SL031", Severity::Error)]);
}

// ============================================================
// SL042: protected-path-touch & SL043: comment-only-churn
// ============================================================

#[test]
fn sl042_matches_even_binary_and_oversized_files() {
    let mut cfg = Config::from_toml_str(
        r#"
protected_paths = ["Cargo.lock", "migrations/**", "assets/*.bin"]
"#,
    )
    .unwrap();
    cfg.compile().unwrap();

    let bin = ChangedFile {
        path: "assets/model.bin".to_string(),
        old_path: None,
        status: ChangeStatus::Modified,
        added_lines: BTreeSet::new(),
        deleted_lines: BTreeSet::new(),
        pre_content: None,
        post_content: None,
        binary_in_git: true,
        oversized: true,
    };
    assert_eq!(ids(&scan(&[bin], &cfg)), vec![("SL042", Severity::Error)]);
}

#[test]
fn sl043_comment_only_churn_vs_functional_and_doc_additions() {
    let cfg = Config::default();

    let pre =
        "export function add(a: number, b: number) {\n  // sum two numbers\n  return a + b;\n}\n";
    let post_churn =
        "export function add(a: number, b: number) {\n  // adds a and b\n  return a + b;\n}\n";
    assert_eq!(
        ids(&scan(
            &[modified_file("src/math.ts", pre, post_churn)],
            &cfg
        )),
        vec![("SL043", Severity::Warn)]
    );

    // Real code change alongside comment change -> PASS
    let post_real =
        "export function add(a: number, b: number) {\n  // adds a and b\n  return a + b + 1;\n}\n";
    assert!(scan(&[modified_file("src/math.ts", pre, post_real)], &cfg).is_empty());

    // Pure doc-comment addition with 0 deletions -> PASS
    let pre_doc = "pub fn add(a: i32, b: i32) -> i32 { a + b }\n";
    let post_doc = "/// Adds two integers.\npub fn add(a: i32, b: i32) -> i32 { a + b }\n";
    let mut cf = modified_file("src/math.rs", pre_doc, post_doc);
    cf.deleted_lines.clear();
    cf.added_lines = [1].into_iter().collect();
    assert!(scan(&[cf], &cfg).is_empty());
}

// ============================================================
// Cross-cutting: CRLF, inline ignores, minified, config overrides, diff parser
// ============================================================

#[test]
fn cross_cutting_crlf_inline_ignore_minified_and_overrides() {
    let mut cfg = Config::default();
    let f_crlf = added_file("src/crlf.ts", "try {\r\n  work();\r\n} catch {\r\n}\r\n");
    assert_eq!(
        ids(&scan(&[f_crlf], &cfg)),
        vec![("SL001", Severity::Error)]
    );

    let f_ignore = added_file(
        "src/ign.ts",
        "// sloptrap-ignore: SL001\ntry { work(); } catch {}\ndebugger; // sloptrap-ignore: SL031\n",
    );
    assert!(scan(&[f_ignore], &cfg).is_empty());

    let f_ignore_file = added_file(
        "src/ign_file.ts",
        "// sloptrap-ignore-file: all\ntry { work(); } catch {}\ndebugger;\n",
    );
    assert!(scan(&[f_ignore_file], &cfg).is_empty());

    let long_line = format!("const x = \"{}\"; try {{}} catch {{}}", "a".repeat(1200));
    let f_min = added_file("src/bundle.js", &long_line);
    assert!(scan(&[f_min], &cfg).is_empty());

    let f_gen = added_file(
        "src/gen.ts",
        "// Code generated by tool. DO NOT EDIT.\ndebugger;\n",
    );
    assert!(scan(&[f_gen], &cfg).is_empty());

    cfg.rules.insert("SL001".to_string(), RuleSeverity::Off);
    cfg.rules.insert("SL031".to_string(), RuleSeverity::Warn);
    let f_ovr = added_file("src/ovr.ts", "try {} catch {}\ndebugger;\n");
    assert_eq!(ids(&scan(&[f_ovr], &cfg)), vec![("SL031", Severity::Warn)]);
}

#[test]
fn parse_unified_diff_handles_renames_and_crlf() {
    let diff = "diff --git a/old.ts b/new.ts\r\n\
similarity index 90%\r\n\
rename from old.ts\r\n\
rename to new.ts\r\n\
--- a/old.ts\r\n\
+++ b/new.ts\r\n\
@@ -3,2 +4,1 @@\r\n\
-old line 1\r\n\
-old line 2\r\n\
+new line 1\r\n";
    let parsed = parse_unified_diff(diff);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].path, "new.ts");
    assert_eq!(parsed[0].old_path.as_deref(), Some("old.ts"));
    assert_eq!(parsed[0].status, Some(ChangeStatus::Renamed));
    assert_eq!(parsed[0].added_lines, [4].into_iter().collect());
    assert_eq!(parsed[0].deleted_lines, [3, 4].into_iter().collect());
}

// ============================================================
// Part A mandatory regression & hardening tests
// ============================================================

#[test]
fn part_a1_agent_format_emits_only_blocking_findings() {
    let mut findings = Vec::new();
    // 5 warnings (should NOT appear or consume cap in non-strict agent mode)
    for i in 1..=5 {
        findings.push(Finding::new(
            "SL021",
            "lazy-any",
            Severity::Warn,
            "src/a.ts",
            i,
            i,
            None,
            "`: any` warning",
            "Use explicit type",
        ));
    }
    // 10 errors (should cap at 8 and report "+2 more error(s)")
    for i in 1..=10 {
        findings.push(Finding::new(
            "SL001",
            "swallowed-error",
            Severity::Error,
            "src/b.ts",
            i,
            i,
            None,
            "empty catch",
            "Handle error",
        ));
    }

    let agent_default = format_findings(&findings, OutputFormat::Agent, 1, 2, false);
    assert!(
        !agent_default.contains("SL021"),
        "warn leaked into agent format:\n{agent_default}"
    );
    assert!(
        agent_default.contains("... +2 more error(s)"),
        "bad overflow line:\n{agent_default}"
    );
    assert_eq!(agent_default.lines().count(), 9);

    let agent_strict = format_findings(&findings, OutputFormat::Agent, 1, 2, true);
    assert!(
        agent_strict.contains("... +7 more finding(s)"),
        "bad strict overflow line:\n{agent_strict}"
    );

    // Only warnings in non-strict mode -> completely empty agent output
    let warns_only: Vec<Finding> = findings
        .into_iter()
        .filter(|f| f.severity == Severity::Warn)
        .collect();
    assert!(format_findings(&warns_only, OutputFormat::Agent, 1, 1, false).is_empty());
}

#[test]
fn part_a2_sl042_default_config_has_empty_protected_paths() {
    let cfg = Config::default();
    assert!(cfg.protected_paths.is_empty());

    for path in ["migrations/001.sql", "Cargo.lock", "package-lock.json"] {
        let cf = added_file(path, "content\n");
        assert!(
            scan(&[cf], &cfg).iter().all(|f| f.rule_id != "SL042"),
            "0-config must not trigger SL042 on {path}"
        );
    }
}

#[test]
fn part_a3_sl030_allows_normal_todos_and_catches_placeholders() {
    let cfg = Config::default();
    let ts = added_file(
        "src/todos.ts",
        r#"
// TODO: support X later
// TODO: implement OAuth2 refresh after v1 launch
// TODO: implement
// ... rest of implementation
// existing code unchanged
export const ok = 1;
"#,
    );
    let f = scan(&[ts], &cfg);
    assert_eq!(
        f.iter().filter(|x| x.rule_id == "SL030").count(),
        3,
        "unexpected SL030 findings: {f:?}"
    );
}

#[test]
fn part_a3_rust_cfg_test_exempt_for_sl002_and_sl031_in_src_files() {
    let cfg = Config::default();
    let rs = added_file(
        "src/service.rs",
        r#"
pub fn prod_fn(x: i32) {
    dbg!(x);
    todo!();
}

#[cfg(test)]
mod tests {
    #[test]
    fn inside_src_cfg_test() {
        let v = 42;
        dbg!(v);
        todo!();
        unimplemented!();
    }
}
"#,
    );
    let f: Vec<Finding> = scan(&[rs], &cfg)
        .into_iter()
        .filter(|x| matches!(x.rule_id.as_str(), "SL002" | "SL031"))
        .collect();
    assert_eq!(
        ids(&f),
        vec![("SL031", Severity::Error), ("SL002", Severity::Error)],
        "expected only prod_fn findings, got: {f:?}"
    );
    assert_eq!(f[0].line, 3);
    assert_eq!(f[1].line, 4);
}

#[test]
fn part_a3_find_repo_root_supports_worktree_git_file() {
    let tmp = tempfile::TempDir::new().unwrap();
    let sub = tmp.path().join("src").join("nested");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(
        tmp.path().join(".git"),
        "gitdir: /some/main/repo/.git/worktrees/feature\n",
    )
    .unwrap();
    assert_eq!(find_repo_root(&sub), Some(tmp.path().to_path_buf()));
}

// ============================================================
// Real-world OSS audit false-positive regressions
// ============================================================

#[test]
fn oss_audit_sl020_rust_allow_dead_code_test_and_justified() {
    let cfg = Config::default();

    // Integration test helper in tests/util.rs -> PASS
    let test_helper = added_file(
        "tests/util.rs",
        "#[allow(dead_code)]\npub fn env(&mut self) {}\n",
    );
    assert!(scan(&[test_helper], &cfg).is_empty());

    // Justified inline comment on dead_code/unused in prod -> PASS
    let prod_justified = added_file(
        "src/win.rs",
        "#[allow(dead_code)] // unused on Windows\npub fn helper() {}\n#[allow(unused)] // feature-gated\npub fn h2() {}\n",
    );
    assert!(scan(&[prod_justified], &cfg).is_empty());

    // Bare dead_code & blanket allow(warnings) in prod -> ERROR
    let prod_bad = added_file(
        "src/bad.rs",
        "#[allow(dead_code)]\npub fn a() {}\n#[allow(warnings)] // even with comment\npub fn b() {}\n",
    );
    let f = scan(&[prod_bad], &cfg);
    assert_eq!(
        ids(&f),
        vec![("SL020", Severity::Error), ("SL020", Severity::Error)]
    );
}

#[test]
fn oss_audit_sl001_js_void_and_cleanup_catch() {
    let cfg = Config::default();

    // Idiomatic fire-and-forget `void ...catch(() => {})` & cleanup verbs -> PASS
    let ok = added_file(
        "src/stream.ts",
        r#"
export function stop(res: Response, listener: () => void) {
  void Promise.resolve(listener()).catch(() => {});
  res.body?.cancel().catch(() => {});
  stream.close().catch(() => {});
}
"#,
    );
    assert!(scan(&[ok], &cfg).is_empty());

    // Genuine swallowed error `catch {}` and non-cleanup `.catch(() => {})` -> ERROR
    let bad = added_file(
        "src/client.ts",
        r#"
export function load() {
  try { JSON.parse("{}"); } catch {}
  fetch("/api").catch(() => {});
}
"#,
    );
    let f = scan(&[bad], &cfg);
    assert_eq!(
        ids(&f),
        vec![("SL001", Severity::Error), ("SL001", Severity::Error)]
    );
}

#[test]
fn anti_reward_hacking_sl001_and_sl020_fix_messages() {
    let cfg = Config::default();
    let files = vec![
        added_file(
            "src/a.ts",
            "try { work(); } catch {}\nfetch('/x').catch(() => {});\n// @ts-ignore\nconst x = 1;\n",
        ),
        added_file("src/a.py", "try:\n    work()\nexcept:\n    pass\n"),
        added_file("src/a.go", "package p\nfunc f() { if err != nil {} }\n"),
        added_file(
            "src/a.rs",
            "#[allow(warnings)]\nfn f(r: Result<(), ()>) { match r { Err(_) => {}, Ok(()) => {} } }\n",
        ),
    ];
    let findings = scan(&files, &cfg);
    let sl001: Vec<_> = findings.iter().filter(|f| f.rule_id == "SL001").collect();
    let sl020: Vec<_> = findings.iter().filter(|f| f.rule_id == "SL020").collect();
    assert_eq!(sl001.len(), 5, "expected 5 SL001 findings: {sl001:?}");
    assert_eq!(sl020.len(), 2, "expected 2 SL020 findings: {sl020:?}");

    for f in sl001 {
        assert_eq!(
            f.action,
            "Handle, log, or rethrow the error instead of swallowing it"
        );
        let lower = f.action.to_ascii_lowercase();
        assert!(!lower.contains("comment") && !lower.contains("ignore"));
    }
    for f in sl020 {
        assert_eq!(
            f.action,
            "Fix the underlying type/lint error instead of suppressing it"
        );
        let lower = f.action.to_ascii_lowercase();
        assert!(!lower.contains("scope") && !lower.contains("reason") && !lower.contains("allow"));
    }
}
