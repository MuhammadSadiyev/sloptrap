# sloptrap

[English](README.md) | [简体中文](README_ZH.md)

**Deterministic Rust + Tree-sitter diff gate that traps AI coding slop — `9.9 ms` Stop hook on Linux, `26 ms` on macOS, `0 LLM tokens`.**

![sloptrap terminal demo](assets/demo.gif)

```bash
# 1. Zero-install audit (5s scorecard)
npx sloptrap audit --commits 30

# 2. Global install for 10ms hooks + init
npm i -g sloptrap
sloptrap init
```

Works across **TypeScript/TSX, JavaScript/JSX, Python, Rust, and Go**. Single `7.7–8.6 MB` native binary. MIT licensed.

| Agent | Install target | Start snapshot | Stop gate | Protocol |
|---|---|---|---|---|
| **Claude Code** | `.claude/settings.local.json` (`--team` -> `settings.json`) | `UserPromptSubmit` | `Stop` | `exit 2` + `stderr` |
| **Codex CLI** | `.codex/hooks.json` | `UserPromptSubmit` | `Stop` | `{"decision":"block","reason":"..."}` |
| **Cursor** | `.cursor/hooks.json` | `beforeSubmitPrompt` | `stop` | `{"followup_message":"..."}` |
| **Gemini CLI** | `.gemini/settings.json` | `BeforeAgent` | `AfterAgent` | `{"decision":"deny","reason":"..."}` |
| **OpenCode** | `.opencode/plugins/sloptrap.ts` | `session.execution.started` | `session.execution.succeeded` | `exit 2` -> `ctx.session.prompt` |
| **Git** | `.git/hooks/pre-commit` | — | `pre-commit` | `sloptrap check --staged` |

---

## Why sloptrap?

Coding agents rarely leave syntax errors — they leave **silent failures**: swallowed exceptions, deleted test assertions, `todo!()` stubs, blanket `@ts-ignore` / `# noqa` bypasses, `// ... rest of implementation` truncations, and duplicated helpers.

- **Pre-image vs. post-image AST:** `SL013` and `SL043` parse the full pre-image and post-image files fetched through a single `git cat-file --batch` stream (never per-file `git show` loops).
- **Dirty working-tree isolation:** `start` hooks snapshot pre-existing WIP (`blake3` file digests + `(path, rule_id, enclosing_scope, normalized_snippet_hash)` multiset + per-test assertion counts). Untouched WIP is ignored, line shifts don't re-trigger old findings, and mid-turn commits are still checked against `snapshot.head_oid..working_tree`.
- **Circuit breaker & fail-open:** Same error repeated once, or `max_blocks = 2` reached, immediately hands control back to you with a `stderr` note. Non-git repos, invalid stdin JSON, and internal errors always fail open following each agent's exact protocol.
- **Fast hooks:** Hook mode skips warn-only rules — including the `SL040` repository index — unless `--strict` is passed.

---

## Install

```bash
# Zero-install audit (5s scorecard, no global bin)
npx sloptrap audit --commits 30
uvx sloptrap audit --commits 30

# Global install for 10ms persistent hooks
npm i -g sloptrap          # Node.js >= 18
uv tool install sloptrap   # Python native wheel
cargo install sloptrap     # From source (Rust)

# Then wire Start/Stop hooks in your repo
sloptrap init
```

Prebuilt binaries and `SHA256SUMS.txt` are also available on [GitHub Releases](https://github.com/MuhammadSadiyev/sloptrap/releases) (Linux x64/arm64, macOS arm64/x64, Windows x64).

---

## Commands

```bash
sloptrap audit --commits 30              # Executive Scorecard on recent git history
sloptrap audit --since main --format json
sloptrap check                           # Working tree diff vs HEAD (all 13 rules)
sloptrap check --staged                  # Index vs HEAD (for pre-commit)
sloptrap check --base origin/main        # Branch diff
sloptrap check --format agent            # Compact blocking-only output (capped at 8)
sloptrap init                            # Auto-detect agents & idempotently merge hooks
sloptrap init --agents claude,cursor     # Explicit targets (or --agents all)
sloptrap init --agents claude --team     # Write shared .claude/settings.json
sloptrap init --remove --agents all      # Strip only sloptrap entries
sloptrap rules                           # List all rules and default severities
```

---

## Rules (v0.1)

| ID | Rule | Default | Languages | What it catches |
|---|---|---|---|---|
| `SL001` | `swallowed-error` | `error` | TS/JS, Py, Rs, Go | Empty `catch {}`, `except: pass`, `if err != nil {}`, `Err(_) => {}` without explanatory comment |
| `SL002` | `stub-panic` | `error` | TS/JS, Py, Rs, Go | `todo!()`, `unimplemented!()`, non-abstract `NotImplementedError`, `'not implemented'` throw/panic |
| `SL010` | `tautological-assert` | `error` | TS/JS, Py, Rs, Go | `expect(true).toBe(true)`, `assert True`, `assert_eq!(x, x)`, `assert.Equal(t, x, x)` |
| `SL011` | `hollow-test` | `warn` | TS/JS, Py, Rs, Go | Newly added test function with zero assertions or verification calls |
| `SL012` | `disabled-test` | `error` | TS/JS, Py, Rs, Go | `.skip`, `xit`, `@pytest.mark.skip`, `#[ignore]`, unconditional `t.Skip` |
| `SL013` | `deleted-assertion` | `error` / `warn` | TS/JS, Py, Rs, Go | Pre- vs post-image AST assertion drop (`>0 -> 0` error; reduction warn; replacement helper allowed) |
| `SL020` | `suppression-bypass` | `error` | TS/JS, Py, Rs, Go | `@ts-ignore`, `@ts-nocheck`, bare `@ts-expect-error`, bare `# type: ignore`/`# noqa`/`//nolint`, `#[allow(warnings)]` |
| `SL021` | `lazy-any` | `warn` | TS/TSX | New `as any`, `as unknown as`, `: any` (excludes `.d.ts`) |
| `SL030` | `truncation-marker` | `error` | TS/JS, Py, Rs, Go | AI truncation comments (`// ... rest of`, `// existing code unchanged`, bare `// TODO: implement`) |
| `SL031` | `debug-leftover` | `error` / `warn` | TS/JS, Py, Rs | `debugger`/`breakpoint()`/`dbg!()` (`error`), `console.log` (`warn`); test files exempt |
| `SL040` | `duplicate-helper` | `warn` | TS/JS, Py, Rs, Go | New function (`>= 12` stmts or `>= 40` nodes + branch/loop) matching alpha-renamed prod helper (incremental disk cache) |
| `SL042` | `protected-path-touch` | `error` | all | Opt-in glob protection via `protected_paths` (empty `[]` by default) |
| `SL043` | `comment-only-churn` | `warn` | TS/JS, Py, Rs, Go | Pre- vs post-image non-comment AST tokens identical (pure doc-comment additions allowed) |

Inline suppressions: `// sloptrap-ignore: SL001` (same line or preceding comment-only line) or `// sloptrap-ignore-file: all`.

---

## Configuration (`sloptrap.toml`)

Optional. Zero-config defaults are safe out of the box (`protected_paths = []`).

```toml
max_file_bytes = 524288
max_line_len = 1000
allow_commented_empty_catch = true
hook_no_snapshot = "warn_only" # or "strict"
max_hook_blocks = 2
exclude = ["vendor/**", "generated/**"]
protected_paths = []           # opt-in, e.g. ["migrations/**", "Cargo.lock"]

[rules]
SL021 = "off"
SL040 = "warn"
```

---

## Benchmarks (500-file multi-language repo)

Measured with [`scripts/bench_500.py`](scripts/bench_500.py) on GitHub Actions release builds (`lto = true`, `codegen-units = 1`, `strip = true`), **median of 5 runs** (after 1 warmup) on a synthetic git repository with 500 prod files (125 TS, 125 Python, 125 Rust, 125 Go), 30 commits, and 5 modified/added files:

| Scenario | Linux (`x86_64`, `8.46 MB`) | macOS (`arm64`, `7.73 MB`) | Windows (`x86_64`, `8.58 MB`) |
|---|---:|---:|---:|
| `hook start` (clean 500-file tree) | **`4.7 ms`** | **`12.8 ms`** | `38.4 ms` |
| `hook stop` (5 files TS/Py/Go, no batch) | **`9.9 ms`** | **`26.3 ms`** | `77.0 ms` |
| `hook stop` (incl. Rust, `cat-file --batch`) | **`11.9 ms`** | **`33.3 ms`** | `108.4 ms` |
| `check` (cold `SL040` cache) | `95.2 ms` (`92 ms` int) | `59.8 ms` (`55 ms` int) | `197.8 ms` (`189 ms` int) |
| `check` (warm `SL040` cache) | **`17.8 ms`** (`15 ms` int) | **`37.3 ms`** (`33 ms` int) | `120.4 ms` (`113 ms` int) |
| `audit --commits 30` | `115.9 ms` (`113 ms` int) | **`90.7 ms`** (`86 ms` int) | `179.2 ms` (`171 ms` int) |

*Hook stop runs blocking-only rules (`SL040` skipped) and skips `git cat-file --batch` whenever no test or Rust file is modified.*

---

## License

[MIT](LICENSE)
