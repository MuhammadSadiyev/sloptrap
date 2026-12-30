# sloptrap

[English](README.md) | [简体中文](README_ZH.md)

Fast Rust + Tree-sitter diff gate for coding agents. Catches swallowed errors, deleted test assertions, stub panics, and blanket lint bypasses before your agent stops, using 0 LLM tokens.

![sloptrap terminal demo](assets/demo.gif)

```bash
# Audit recent git history (no install)
npx sloptrap audit --commits 30

# Install globally for ~10ms agent hooks
npm i -g sloptrap
sloptrap init
```

TypeScript/TSX · JavaScript/JSX · Python · Rust · Go · ~8 MB native binary · MIT

## What it catches

Only changed lines in your diff are checked. Here is raw `sloptrap check --format agent` output on three uncommitted defects:

```text
src/auth.test.ts:4 | SL013 | assertions 2 -> 0 in test 'verifies token' | Restore assertions or replace them with an explicit assert/expect/verify/check helper
src/retry.ts:4 | SL001 | empty catch {} block | Handle, log, or rethrow the error instead of swallowing it
src/retry.ts:5 | SL031 | `debugger` statement left in code | Remove the debugger statement before finishing
```

| ID | Name | Default | Languages | Trigger |
|---|---|---|---|---|
| `SL001` | `swallowed-error` | `error` | TS/JS, Py, Rs, Go | Uncommented empty `catch {}`, `except: pass`, `if err != nil {}`, `Err(_) => {}` |
| `SL002` | `stub-panic` | `error` | TS/JS, Py, Rs, Go | `todo!()`, `unimplemented!()`, non-abstract `NotImplementedError`, `'not implemented'` throw/panic |
| `SL010` | `tautological-assert` | `error` | TS/JS, Py, Rs, Go | `expect(true).toBe(true)`, `assert True`, `assert_eq!(x, x)`, `assert.Equal(t, x, x)` |
| `SL011` | `hollow-test` | `warn` | TS/JS, Py, Rs, Go | New test function with no assertions or verification calls |
| `SL012` | `disabled-test` | `error` | TS/JS, Py, Rs, Go | `.skip`, `xit`, `@pytest.mark.skip`, `#[ignore]`, unconditional `t.Skip` |
| `SL013` | `deleted-assertion` | `error` / `warn` | TS/JS, Py, Rs, Go | Pre/post AST assertion drop (`>0 -> 0` errors; reduction warns; helper call passes) |
| `SL020` | `suppression-bypass` | `error` | TS/JS, Py, Rs, Go | `@ts-ignore`, `@ts-nocheck`, bare `@ts-expect-error`, `# type: ignore`, `# noqa`, `//nolint`, `#[allow(warnings)]` |
| `SL021` | `lazy-any` | `warn` | TS/TSX | New `as any`, `as unknown as`, `: any` (skips `.d.ts`) |
| `SL030` | `truncation-marker` | `error` | TS/JS, Py, Rs, Go | `// ... rest of`, `// existing code unchanged`, bare `// TODO: implement` |
| `SL031` | `debug-leftover` | `error` / `warn` | TS/JS, Py, Rs | `debugger`, `breakpoint()`, `dbg!()` (`error`); `console.log` (`warn`); test files exempt |
| `SL040` | `duplicate-helper` | `warn` | TS/JS, Py, Rs, Go | New function (`>= 12` stmts or `>= 40` nodes + branch/loop) matching an alpha-renamed prod helper |
| `SL042` | `protected-path-touch` | `error` | all | Opt-in globs in `protected_paths` (empty `[]` by default) |
| `SL043` | `comment-only-churn` | `warn` | TS/JS, Py, Rs, Go | Identical pre/post non-comment AST tokens (new doc comments allowed) |

Inline suppressions: `// sloptrap-ignore: SL001` (same line or comment-only line above) or `// sloptrap-ignore-file: all`.

## Agent hooks

`sloptrap init` detects installed coding agents, merges into existing JSON/JSONC configs without touching your other hooks, and warns if `sloptrap` is not on `PATH`.

- Pre-existing dirty files are snapshotted at turn start via `blake3` digests, scoped finding fingerprints, and test assertion counts. Untouched WIP is ignored, and mid-turn commits are checked against `snapshot.head_oid..working_tree`.
- Hook mode runs blocking (`error`) rules only unless `--strict` is set, skipping the `SL040` repository index and skipping `git cat-file --batch` when no test or Rust file changed.
- Repeating the same error once or hitting `max_hook_blocks = 2` releases control with a `stderr` note. Non-git folders, invalid JSON, and internal errors fail open per agent protocol.

| Agent | Config | Start | Stop | Block protocol |
|---|---|---|---|---|
| **Claude Code** | `.claude/settings.local.json` (`--team`: `settings.json`) | `UserPromptSubmit` | `Stop` | `exit 2` + `stderr` |
| **Codex CLI** | `.codex/hooks.json` | `UserPromptSubmit` | `Stop` | `{"decision":"block","reason":"..."}` |
| **Cursor** | `.cursor/hooks.json` | `beforeSubmitPrompt` | `stop` | `{"followup_message":"..."}` |
| **Gemini CLI** | `.gemini/settings.json` | `BeforeAgent` | `AfterAgent` | `{"decision":"deny","reason":"..."}` |
| **OpenCode** | `.opencode/plugins/sloptrap.ts` | `session.execution.started` | `session.execution.succeeded` | `exit 2` -> `ctx.session.prompt` |
| **Git** | `.git/hooks/pre-commit` | n/a | `pre-commit` | `sloptrap check --staged` |

## Install

```bash
# Run once without installing
npx sloptrap audit --commits 30
uvx sloptrap audit --commits 30

# Install globally for ~10ms persistent hooks
npm i -g sloptrap          # Node.js >= 18
uv tool install sloptrap   # Python wheel (maturin)
cargo install sloptrap     # From source (Rust)

# Wire Start/Stop hooks in a repo
sloptrap init
```

Prebuilt archives and `SHA256SUMS.txt` (Linux x64/arm64, macOS arm64/x64, Windows x64) are on [GitHub Releases](https://github.com/MuhammadSadiyev/sloptrap/releases).

## Commands

```bash
sloptrap audit --commits 30              # Scan recent git history
sloptrap audit --since main --format json
sloptrap check                           # Working tree vs HEAD (all 13 rules)
sloptrap check --staged                  # Index vs HEAD (pre-commit)
sloptrap check --base origin/main        # Branch diff
sloptrap check --format agent            # Compact blocking output (max 8 lines)
sloptrap init                            # Auto-detect agents and add hooks
sloptrap init --agents claude,cursor     # Explicit list (or --agents all)
sloptrap init --agents claude --team     # Write shared .claude/settings.json
sloptrap init --remove --agents all      # Remove only sloptrap entries
sloptrap rules                           # List rules and default severities
```

## Configuration (`sloptrap.toml`)

Optional. Defaults work without a config file (`protected_paths = []`).

```toml
max_file_bytes = 524288
max_line_len = 1000
allow_commented_empty_catch = true
hook_no_snapshot = "warn_only" # or "strict"
max_hook_blocks = 2
exclude = ["vendor/**", "generated/**"]
protected_paths = []           # e.g. ["migrations/**", "Cargo.lock"]

[rules]
SL021 = "off"
SL040 = "warn"
```

## Benchmarks

Median of 5 runs (after 1 warmup) via [`scripts/bench_500.py`](scripts/bench_500.py) on GitHub Actions release builds (`lto = true`, `codegen-units = 1`, `strip = true`): 500 source files (125 each TS, Python, Rust, Go), 30 commits, 5 changed files.

| Scenario | Linux (`x86_64`, `8.46 MB`) | macOS (`arm64`, `7.73 MB`) | Windows (`x86_64`, `8.58 MB`) |
|---|---:|---:|---:|
| `hook start` (clean 500-file tree) | `4.7 ms` | `12.8 ms` | `38.4 ms` |
| `hook stop` (5 TS/Py/Go files) | `9.9 ms` | `26.3 ms` | `77.0 ms` |
| `hook stop` (incl. Rust, `cat-file --batch`) | `11.9 ms` | `33.3 ms` | `108.4 ms` |
| `check` (cold `SL040` cache) | `95.2 ms` | `59.8 ms` | `197.8 ms` |
| `check` (warm `SL040` cache) | `17.8 ms` | `37.3 ms` | `120.4 ms` |
| `audit --commits 30` | `115.9 ms` | `90.7 ms` | `179.2 ms` |

## License

[MIT](LICENSE)
