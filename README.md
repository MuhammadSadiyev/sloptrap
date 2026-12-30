# sloptrap

[English](README.md) | [简体中文](README_ZH.md)

`sloptrap` catches common AI coding shortcuts before your agent hands the code back to you.

When Claude Code, Cursor, Codex, Gemini CLI, or OpenCode finishes a turn, `sloptrap` scans only the diff it just wrote. If the agent hid an error in an empty `catch {}`, deleted a failing test assertion, slapped `@ts-ignore` on a type error, or left `todo!()` behind, `sloptrap` blocks it and tells it to fix the code first.

Runs locally in ~10ms. No LLM calls, no API keys, nothing leaves your machine.

![sloptrap terminal demo](assets/demo.gif)

[Why this exists](#why-this-exists) • [Quick start](#quick-start) • [What it catches](#what-it-catches) • [Supported agents](#supported-agents) • [Install](#install)

## Why this exists

AI coding agents are great at making tests pass and compilers go quiet. The problem is how they sometimes do it:

- A test fails, so the agent deletes the `expect(...)` lines or marks the test `.skip`.
- A function throws, so the agent wraps it in an empty `catch {}` or `except: pass`.
- TypeScript or a linter complains, so the agent adds `@ts-ignore`, `# noqa`, or `#[allow(warnings)]`.
- It runs out of steam and leaves `todo!()`, `debugger`, or `// ... rest of implementation` in the diff.

Linters catch style issues. Test runners only tell you the suite is green, not that the agent gutted the test to get there. `sloptrap` hooks into the end of each agent turn and catches these shortcuts automatically, before you waste time reviewing a broken diff.

## Quick start

**1. See what's already hiding in your git history** (no install needed):

```bash
npx sloptrap audit --commits 30
```

**2. Turn on automatic hooks for your coding agent:**

```bash
npm i -g sloptrap
sloptrap init
```

`sloptrap init` detects which agents you use in the repo and wires up their hooks without touching your existing settings.

When an agent hits a rule, it gets a short line telling it exactly what to fix:

```text
src/auth.test.ts:4 | SL013 | assertions 2 -> 0 in test 'verifies token' | Restore assertions or replace them with an explicit assert/expect/verify/check helper
src/retry.ts:4 | SL001 | empty catch {} block | Handle, log, or rethrow the error instead of swallowing it
```

## What it catches

Works on **TypeScript/TSX**, **JavaScript/JSX**, **Python**, **Rust**, and **Go**. Only checks lines changed in the current diff.

- **Hidden errors and unfinished code:** empty `catch {}` / `except: pass` / `if err != nil {}`, `todo!()` / `unimplemented!()`, `NotImplementedError` outside abstract methods, leftover `debugger` / `breakpoint()` / `dbg!()`, and `// ... rest of implementation` placeholders.
- **Fake or gutted tests:** assertions deleted from an existing test (compares the full file before and after), newly skipped tests (`.skip`, `#[ignore]`, `@pytest.mark.skip`), and `expect(true).toBe(true)` tautologies.
- **Lint and type bypasses:** `@ts-ignore`, `@ts-nocheck`, bare `@ts-expect-error`, `# type: ignore`, `# noqa`, `//nolint`, and `#[allow(warnings)]`.
- **Non-blocking warnings (shown in `check` and `audit`, won't stop hooks):** `console.log`, new `as any`, empty new tests, duplicate helper functions, and comment-only edits.

Need to allow a real exception? Add `// sloptrap-ignore: SL001` on that line (or the line above), or `// sloptrap-ignore-file: all` at the top of the file.

<details>
<summary>Full list of all 13 rules (SL001 to SL043)</summary>

| ID | Name | Default | Languages | What triggers it |
|---|---|---|---|---|
| `SL001` | `swallowed-error` | `error` | TS/JS, Py, Rs, Go | Uncommented empty `catch {}`, `except: pass`, `if err != nil {}`, `Err(_) => {}` |
| `SL002` | `stub-panic` | `error` | TS/JS, Py, Rs, Go | `todo!()`, `unimplemented!()`, non-abstract `NotImplementedError`, `'not implemented'` throw/panic |
| `SL010` | `tautological-assert` | `error` | TS/JS, Py, Rs, Go | `expect(true).toBe(true)`, `assert True`, `assert_eq!(x, x)`, `assert.Equal(t, x, x)` |
| `SL011` | `hollow-test` | `warn` | TS/JS, Py, Rs, Go | New test function with no assertions or verification calls |
| `SL012` | `disabled-test` | `error` | TS/JS, Py, Rs, Go | `.skip`, `xit`, `@pytest.mark.skip`, `#[ignore]`, unconditional `t.Skip` |
| `SL013` | `deleted-assertion` | `error` / `warn` | TS/JS, Py, Rs, Go | Assertions dropped in an existing test (`>0 -> 0` errors; partial drop warns; helper call passes) |
| `SL020` | `suppression-bypass` | `error` | TS/JS, Py, Rs, Go | `@ts-ignore`, `@ts-nocheck`, bare `@ts-expect-error`, `# type: ignore`, `# noqa`, `//nolint`, `#[allow(warnings)]` |
| `SL021` | `lazy-any` | `warn` | TS/TSX | New `as any`, `as unknown as`, `: any` (skips `.d.ts`) |
| `SL030` | `truncation-marker` | `error` | TS/JS, Py, Rs, Go | `// ... rest of`, `// existing code unchanged`, bare `// TODO: implement` |
| `SL031` | `debug-leftover` | `error` / `warn` | TS/JS, Py, Rs | `debugger`, `breakpoint()`, `dbg!()` (`error`); `console.log` (`warn`); test files exempt |
| `SL040` | `duplicate-helper` | `warn` | TS/JS, Py, Rs, Go | New non-trivial function matching an existing helper in the repo |
| `SL042` | `protected-path-touch` | `error` | all | Edits to paths you explicitly list in `protected_paths` (empty by default) |
| `SL043` | `comment-only-churn` | `warn` | TS/JS, Py, Rs, Go | Only comments changed in a file (new doc comments allowed) |

</details>

## Why it won't get in your way

- **Leaves your own WIP alone.** When you send a prompt, `sloptrap` snapshots any uncommitted changes you already had and only blocks new issues the agent introduces.
- **No infinite retry loops.** If the same error repeats once, or the agent gets blocked twice in one turn, `sloptrap` steps aside and hands control back to you.
- **Fast and fail-open.** Hooks run locally in ~10ms on Linux (~25ms on macOS) and only check blocking rules. Outside a git repo, or if anything unexpected happens, it lets your agent continue normally.
- **Clean install and uninstall.** `sloptrap init` merges into your existing config without touching other hooks, and `sloptrap init --remove` cleanly takes only its own entries back out.

## Supported agents

| Agent | Config file | When it runs |
|---|---|---|
| **Claude Code** | `.claude/settings.local.json` (`--team`: `settings.json`) | `UserPromptSubmit` / `Stop` |
| **Codex CLI** | `.codex/hooks.json` | `UserPromptSubmit` / `Stop` |
| **Cursor** | `.cursor/hooks.json` | `beforeSubmitPrompt` / `stop` |
| **Gemini CLI** | `.gemini/settings.json` | `BeforeAgent` / `AfterAgent` |
| **OpenCode** | `.opencode/plugins/sloptrap.ts` | `session.execution.started` / `succeeded` |
| **Git** | `.git/hooks/pre-commit` | `pre-commit` (`check --staged`) |

## Install

Try once without installing:

```bash
npx sloptrap audit --commits 30
uvx sloptrap audit --commits 30
```

Install globally (recommended for fast hooks):

```bash
npm i -g sloptrap          # Node.js >= 18
uv tool install sloptrap   # Python (uv)
cargo install sloptrap     # Rust
```

Prebuilt binaries and `SHA256SUMS.txt` (Linux x64/arm64, macOS arm64/x64, Windows x64) are on [GitHub Releases](https://github.com/MuhammadSadiyev/sloptrap/releases).

## Commands

```bash
sloptrap audit --commits 30           # Scan recent git history
sloptrap audit --since main           # Scan commits since a branch
sloptrap check                        # Check uncommitted changes
sloptrap check --staged               # Check staged changes only
sloptrap check --base origin/main     # Check changes on current branch
sloptrap init                         # Add hooks for detected agents
sloptrap init --agents claude,cursor  # Add hooks for specific agents
sloptrap init --agents claude --team  # Use shared .claude/settings.json
sloptrap init --remove --agents all   # Remove sloptrap hooks
sloptrap rules                        # List all rules and defaults
```

## Configuration

Optional. Works with sensible defaults out of the box (`protected_paths = []`). Add `sloptrap.toml` in your repo root to customize:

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

## Speed

Written in Rust using Tree-sitter parsers (~8 MB single binary). Median of 5 runs on a 500-file repo (125 files each in TS, Python, Rust, and Go, 30 commits, 5 changed files) via [`scripts/bench_500.py`](scripts/bench_500.py):

| Command | Linux (`x86_64`) | macOS (`arm64`) | Windows (`x86_64`) |
|---|---:|---:|---:|
| `hook start` (clean 500-file tree) | `4.7 ms` | `12.8 ms` | `38.4 ms` |
| `hook stop` (5 changed files) | `9.9 ms` | `26.3 ms` | `77.0 ms` |
| `hook stop` (with Rust/test pre-image check) | `11.9 ms` | `33.3 ms` | `108.4 ms` |
| `check` (warm cache) | `17.8 ms` | `37.3 ms` | `120.4 ms` |
| `check` (cold cache) | `95.2 ms` | `59.8 ms` | `197.8 ms` |
| `audit --commits 30` | `115.9 ms` | `90.7 ms` | `179.2 ms` |

## License

[MIT](LICENSE)
