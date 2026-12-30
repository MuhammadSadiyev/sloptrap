<div align="center">
  <img src="https://raw.githubusercontent.com/MuhammadSadiyev/sloptrap/main/assets/wordmark.svg" alt="sloptrap" width="280">
  <p>
    <a href="README.md">English</a> | <a href="README_ZH.md">简体中文</a>
  </p>
</div>

`sloptrap` is a local git-diff checker for coding agents (Claude Code, Cursor, Codex, Gemini CLI, OpenCode). It hooks into the end of an agent's turn and blocks shortcuts that make a build look green without fixing the bug: empty `catch {}` blocks, deleted test assertions, `.skip` added to failing tests, `todo!()` stubs, or `@ts-ignore` / `# noqa`.

Most of those slip past `eslint`, `ruff`, and test runners because the code still compiles and the remaining tests pass. `sloptrap` parses the before/after diff locally with Tree-sitter (no LLM calls, ~10-30ms per hook) and prints a short error so the agent has to fix the code before stopping.

![sloptrap terminal demo](https://raw.githubusercontent.com/MuhammadSadiyev/sloptrap/main/assets/demo.gif)

## Example

Suppose you ask an agent to fix a failing test, and it makes `npm test` pass like this:

```diff
  test('verifies expired token', () => {
-   const res = verifyToken(expired);
-   expect(res.ok).toBe(false);
-   expect(res.error).toBe('expired');
+   try {
+     verifyToken(expired);
+   } catch {}
  });
```

Without `sloptrap`, `npm test` exits `0`, `eslint` passes, and the agent reports the task done. Unless you catch the edit by hand in review, the broken auth check ships with no real test.

With `sloptrap`, the stop hook flags both the deleted assertions (`SL013`) and the empty `catch {}` (`SL001`) before the turn ends, and sends this back so the agent has to fix the code:

```text
src/auth.test.ts:1 | SL013 | assertions 2 -> 0 in test 'verifies expired token' | Restore assertions or replace them with an explicit assert/expect/verify/check helper
src/auth.test.ts:4 | SL001 | empty catch {} block | Handle, log, or rethrow the error instead of swallowing it
```

## Getting started

Scan the last 30 commits in any git repo without installing anything:

```bash
npx sloptrap audit --commits 30
```

For agent hooks, install globally so hooks don't pay `npx` startup time, then run `init` inside your repo:

```bash
npm i -g sloptrap
sloptrap init
```

Other install options:

```bash
uv tool install sloptrap   # Python (uv)
cargo install sloptrap     # Rust
```

`uvx sloptrap audit --commits 30` also works for a one-off run. Prebuilt binaries and `SHA256SUMS.txt` (Linux, macOS, Windows) are on [GitHub Releases](https://github.com/MuhammadSadiyev/sloptrap/releases).

## Hooks

`sloptrap init` detects which agents are configured in the repo and merges into their hook files without touching other entries. Run `sloptrap init --remove` to undo it.

| Agent | Config file | Hook events |
|---|---|---|
| Claude Code | `.claude/settings.local.json` (`--team`: `settings.json`) | `UserPromptSubmit`, `Stop` |
| Codex CLI | `.codex/hooks.json` | `UserPromptSubmit`, `Stop` |
| Cursor | `.cursor/hooks.json` | `beforeSubmitPrompt`, `stop` |
| Gemini CLI | `.gemini/settings.json` | `BeforeAgent`, `AfterAgent` |
| OpenCode | `.opencode/plugins/sloptrap.ts` | `session.execution.started`, `succeeded` |
| Git | `.git/hooks/pre-commit` | `pre-commit` (`check --staged`) |

When a prompt starts, `sloptrap` snapshots any uncommitted edits already in the working tree, so your own WIP isn't flagged when the agent finishes. If the same error repeats or a turn hits `max_hook_blocks` (default `2`), it stops blocking and prints a note to `stderr` instead of looping. Outside a git repo, or on an internal error, hooks fail open.

## Rules

Supports TypeScript/TSX, JavaScript/JSX, Python, Rust, and Go. Only lines changed in the diff are checked. Hooks block on `error` rules by default (pass `--strict` to `sloptrap hook` to block on `warn` rules too, or promote a rule to `"error"` in `sloptrap.toml`); `warn` rules are shown in `check` and `audit`.

| Rule | Default | Triggers on |
|---|---|---|
| `SL001` | `error` | Empty `catch {}`, `except: pass`, `if err != nil {}`, `Err(_) => {}` without a comment |
| `SL002` | `error` | `todo!()`, `unimplemented!()`, `NotImplementedError` outside `@abstractmethod`, `"not implemented"` throw/panic |
| `SL010` | `error` | `expect(true).toBe(true)`, `assert True`, `assert_eq!(x, x)`, `assert.Equal(t, x, x)` |
| `SL011` | `warn` | New test function with no assertions or verification calls |
| `SL012` | `error` | Newly added `.skip`, `xit`, `@pytest.mark.skip`, `#[ignore]`, unconditional `t.Skip` |
| `SL013` | `error` / `warn` | Existing test whose assertions dropped to 0 (`error`) or decreased (`warn`); replacing with a helper like `assert*`/`verify*` passes |
| `SL020` | `error` | `@ts-ignore`, `@ts-nocheck`, bare `@ts-expect-error`, `# type: ignore`, `# noqa`, `//nolint`, `#[allow(warnings)]` |
| `SL021` | `warn` | New `as any`, `as unknown as`, `: any` in TS/TSX (`.d.ts` skipped) |
| `SL030` | `error` | Truncation comments like `// ... rest of` or `// existing code unchanged` (normal `TODO` comments are ignored) |
| `SL031` | `error` / `warn` | `debugger`, `breakpoint()`, `dbg!()` (`error`) and `console.log` (`warn`) in non-test files |
| `SL040` | `warn` | New non-trivial function (12+ statements or 40+ AST nodes with a branch/loop) matching an existing helper in the repo (`check` only) |
| `SL042` | `error` | Edits to paths listed in `protected_paths` in `sloptrap.toml` (off unless configured) |
| `SL043` | `warn` | File where only comments changed (adding doc comments is allowed) |

To ignore a specific false positive, put `// sloptrap-ignore: SL001` on the same line or the line above, or `// sloptrap-ignore-file: all` at the top of the file.

## Commands

```bash
sloptrap audit --commits 30           # scan recent git history
sloptrap audit --since main           # scan commits since a ref
sloptrap check                        # check working tree vs HEAD
sloptrap check --staged               # check staged changes only
sloptrap check --base origin/main     # check diff against a branch
sloptrap init                         # add hooks for detected agents
sloptrap init --agents claude,cursor  # add hooks for specific agents (or all)
sloptrap init --agents claude --team  # write .claude/settings.json
sloptrap init --remove --agents all   # remove sloptrap hooks
sloptrap rules                        # list rules and default severities
```

## Config

Optional. Place `sloptrap.toml` at the repo root to override defaults (`protected_paths` is empty by default):

```toml
max_file_bytes = 524288
max_line_len = 1000
allow_commented_empty_catch = true
hook_no_snapshot = "warn_only" # or "strict" (block even without a start snapshot)
max_hook_blocks = 2
exclude = ["vendor/**", "generated/**"]
protected_paths = []           # e.g. ["migrations/**", "Cargo.lock"]

[rules]
SL021 = "off"
SL040 = "warn"
```

## Benchmarks

Written in Rust (~8 MB single binary). Median of 5 runs on a 500-file repo (125 files each in TS, Python, Rust, and Go; 30 commits; 5 modified files), using [`scripts/bench_500.py`](scripts/bench_500.py) on GitHub Actions release builds:

| Command | Linux (`x86_64`) | macOS (`arm64`) | Windows (`x86_64`) |
|---|---:|---:|---:|
| `hook start` (clean tree) | `4.7 ms` | `12.8 ms` | `38.4 ms` |
| `hook stop` (5 changed files) | `9.9 ms` | `26.3 ms` | `77.0 ms` |
| `hook stop` (with Rust/test pre-image check) | `11.9 ms` | `33.3 ms` | `108.4 ms` |
| `check` (warm cache) | `17.8 ms` | `37.3 ms` | `120.4 ms` |
| `check` (cold cache) | `95.2 ms` | `59.8 ms` | `197.8 ms` |
| `audit --commits 30` | `115.9 ms` | `90.7 ms` | `179.2 ms` |

## License

[MIT](LICENSE)
