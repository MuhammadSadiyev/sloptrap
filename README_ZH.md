# sloptrap

[English](README.md) | [简体中文](README_ZH.md)

面向编程 Agent 的 Rust + Tree-sitter diff 门禁工具。在 Agent 结束回合前拦截空吞异常、删断言、`todo!()` 占位和宽泛 lint 绕过，0 LLM Token 消耗。

![sloptrap 终端演示](assets/demo.gif)

```bash
# 免安装审计最近 30 个提交
npx sloptrap audit --commits 30

# 全局安装（启用约 10ms 持久钩子）
npm i -g sloptrap
sloptrap init
```

TypeScript/TSX · JavaScript/JSX · Python · Rust · Go · 约 8 MB 原生二进制 · MIT

## 拦截内容

仅检查 diff 中新增/修改的行。以下是 `sloptrap check --format agent` 对 3 处未提交缺陷的原始输出：

```text
src/auth.test.ts:4 | SL013 | assertions 2 -> 0 in test 'verifies token' | Restore assertions or replace them with an explicit assert/expect/verify/check helper
src/retry.ts:4 | SL001 | empty catch {} block | Handle, log, or rethrow the error instead of swallowing it
src/retry.ts:5 | SL031 | `debugger` statement left in code | Remove the debugger statement before finishing
```

| ID | 规则 | 默认级别 | 语言 | 检测条件 |
|---|---|---|---|---|
| `SL001` | `swallowed-error` | `error` | TS/JS, Py, Rs, Go | 无注释的空 `catch {}`、`except: pass`、`if err != nil {}`、`Err(_) => {}` |
| `SL002` | `stub-panic` | `error` | TS/JS, Py, Rs, Go | `todo!()`、`unimplemented!()`、非抽象 `NotImplementedError`、`not implemented` 抛错 |
| `SL010` | `tautological-assert` | `error` | TS/JS, Py, Rs, Go | `expect(true).toBe(true)`、`assert True`、`assert_eq!(x, x)`、`assert.Equal(t, x, x)` |
| `SL011` | `hollow-test` | `warn` | TS/JS, Py, Rs, Go | 新增测试函数无任何断言或校验调用 |
| `SL012` | `disabled-test` | `error` | TS/JS, Py, Rs, Go | `.skip`、`xit`、`@pytest.mark.skip`、`#[ignore]`、无条件 `t.Skip` |
| `SL013` | `deleted-assertion` | `error` / `warn` | TS/JS, Py, Rs, Go | 修改前后完整 AST 断言下降（`>0 -> 0` 报错；部分减少 warn；替换 helper 放行） |
| `SL020` | `suppression-bypass` | `error` | TS/JS, Py, Rs, Go | `@ts-ignore`、`@ts-nocheck`、裸 `@ts-expect-error`、`# type: ignore`、`# noqa`、`//nolint`、`#[allow(warnings)]` |
| `SL021` | `lazy-any` | `warn` | TS/TSX | 新增 `as any`、`as unknown as`、`: any`（排除 `.d.ts`） |
| `SL030` | `truncation-marker` | `error` | TS/JS, Py, Rs, Go | `// ... rest of`、`// existing code unchanged`、裸 `// TODO: implement` |
| `SL031` | `debug-leftover` | `error` / `warn` | TS/JS, Py, Rs | `debugger`、`breakpoint()`、`dbg!()`（`error`）；`console.log`（`warn`）；测试文件豁免 |
| `SL040` | `duplicate-helper` | `warn` | TS/JS, Py, Rs, Go | 新函数（`>= 12` 语句或 `>= 40` 节点且含分支/循环）匹配现有生产函数 |
| `SL042` | `protected-path-touch` | `error` | 全部 | 在 `protected_paths` 中显式配置的受保护路径（默认 `[]`） |
| `SL043` | `comment-only-churn` | `warn` | TS/JS, Py, Rs, Go | 修改前后非注释 AST token 完全一致（允许纯文档注释新增） |

行内豁免：`// sloptrap-ignore: SL001`（同行或上一行纯注释）或 `// sloptrap-ignore-file: all`。

## Agent 钩子

`sloptrap init` 自动检测已安装的编程 Agent，保留现有 JSON/JSONC 配置和其他钩子，并在 `PATH` 中找不到 `sloptrap` 时提示全局安装。

- 回合开始时记录已有脏文件的 `blake3` 摘要、带作用域指纹和测试断言数。未触碰的 WIP 不会被阻断，回合内 `git commit` 也会对比 `snapshot.head_oid..working_tree`。
- 未加 `--strict` 时 hook 仅运行 `error` 规则，跳过 `SL040` 仓库索引；未改测试或 Rust 文件时不启动 `git cat-file --batch`。
- 同一错误重复出现一次或达到 `max_hook_blocks = 2` 时放行并在 `stderr` 提示。非 git 目录、非法 JSON 和内部异常按各 Agent 协议 Fail-Open。

| Agent | 配置文件 | Start 事件 | Stop 事件 | 阻断协议 |
|---|---|---|---|---|
| **Claude Code** | `.claude/settings.local.json`（`--team`: `settings.json`） | `UserPromptSubmit` | `Stop` | `exit 2` + `stderr` |
| **Codex CLI** | `.codex/hooks.json` | `UserPromptSubmit` | `Stop` | `{"decision":"block","reason":"..."}` |
| **Cursor** | `.cursor/hooks.json` | `beforeSubmitPrompt` | `stop` | `{"followup_message":"..."}` |
| **Gemini CLI** | `.gemini/settings.json` | `BeforeAgent` | `AfterAgent` | `{"decision":"deny","reason":"..."}` |
| **OpenCode** | `.opencode/plugins/sloptrap.ts` | `session.execution.started` | `session.execution.succeeded` | `exit 2` -> `ctx.session.prompt` |
| **Git** | `.git/hooks/pre-commit` | 无 | `pre-commit` | `sloptrap check --staged` |

## 安装

```bash
# 单次免安装审计
npx sloptrap audit --commits 30
uvx sloptrap audit --commits 30

# 全局安装（启用约 10ms 持久钩子）
npm i -g sloptrap        # Node.js >= 18
uv tool install sloptrap # Python 原生 wheel
cargo install sloptrap   # 源码编译（Rust）

# 在仓库中挂载 Start/Stop 钩子
sloptrap init
```

预编译二进制和 `SHA256SUMS.txt`（Linux x64/arm64、macOS arm64/x64、Windows x64）可在 [GitHub Releases](https://github.com/MuhammadSadiyev/sloptrap/releases) 下载。

## 常用命令

```bash
sloptrap audit --commits 30              # 审计最近提交历史
sloptrap audit --since main --format json
sloptrap check                           # 检查工作区相对 HEAD（全部 13 条规则）
sloptrap check --staged                  # 检查暂存区（pre-commit）
sloptrap check --base origin/main        # 对比目标分支
sloptrap check --format agent            # 精简阻断输出（最多 8 行）
sloptrap init                            # 自动检测 Agent 并挂载钩子
sloptrap init --agents claude,cursor     # 指定目标（或 --agents all）
sloptrap init --agents claude --team     # 写入共享 .claude/settings.json
sloptrap init --remove --agents all      # 仅移除 sloptrap 条目
sloptrap rules                           # 查看全部规则和默认级别
```

## 配置（`sloptrap.toml`）

可选。无配置文件时默认即可安全运行（`protected_paths = []`）。

```toml
max_file_bytes = 524288
max_line_len = 1000
allow_commented_empty_catch = true
hook_no_snapshot = "warn_only" # 或 "strict"
max_hook_blocks = 2
exclude = ["vendor/**", "generated/**"]
protected_paths = []           # 如 ["migrations/**", "Cargo.lock"]

[rules]
SL021 = "off"
SL040 = "warn"
```

## 基准测试

在 GitHub Actions `release` 构建（`lto = true`、`codegen-units = 1`、`strip = true`）上使用 [`scripts/bench_500.py`](scripts/bench_500.py) 实测：500 个源文件（TS/Python/Rust/Go 各 125 个）、30 个提交、5 个改动文件，预热 1 次后取 **5 次运行中位数**：

| 场景 | Linux (`x86_64`, `8.46 MB`) | macOS (`arm64`, `7.73 MB`) | Windows (`x86_64`, `8.58 MB`) |
|---|---:|---:|---:|
| `hook start`（干净 500 文件仓库） | `4.7 ms` | `12.8 ms` | `38.4 ms` |
| `hook stop`（5 个 TS/Py/Go 文件） | `9.9 ms` | `26.3 ms` | `77.0 ms` |
| `hook stop`（含 Rust，`cat-file --batch`） | `11.9 ms` | `33.3 ms` | `108.4 ms` |
| `check`（冷 `SL040` 缓存） | `95.2 ms` | `59.8 ms` | `197.8 ms` |
| `check`（热 `SL040` 缓存） | `17.8 ms` | `37.3 ms` | `120.4 ms` |
| `audit --commits 30` | `115.9 ms` | `90.7 ms` | `179.2 ms` |

## 协议

[MIT](LICENSE)
