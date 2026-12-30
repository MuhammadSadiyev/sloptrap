# sloptrap

[English](README.md) | [简体中文](README_ZH.md)

防止 AI 编程 Agent 悄悄吞掉报错、删掉测试断言，或者随便加上 `@ts-ignore`。

当 Claude Code、Cursor、Codex、Gemini CLI 或 OpenCode 准备结束这一轮修改时，`sloptrap` 只检查它刚刚改过的 diff。如果它为了“看起来搞定了”而写了空 `catch {}`、删了报错的测试断言、加了 `@ts-ignore`，或者留下 `todo!()`，`sloptrap` 会直接拦住它，让它改好再交给你。

全程本地运行，耗时约 10ms。不调大模型，不需要 API Key，代码不会离开你的电脑。

![sloptrap 终端演示](assets/demo.gif)

[为什么要做它](#为什么要做它) • [快速开始](#快速开始) • [能抓哪些问题](#能抓哪些问题) • [支持的 Agent](#支持的-agent) • [安装](#安装)

## 为什么要做它

AI 编程 Agent 很擅长把测试变绿、让编译器闭嘴。问题在于它有时会走捷径：

- 测试跑不过，就把 `expect(...)` 删掉，或者给测试加上 `.skip`。
- 函数抛异常，就套个空的 `catch {}` 或 `except: pass` 吞掉。
- TypeScript 或 linter 报错，就随手加上 `@ts-ignore`、`# noqa` 或 `#[allow(warnings)]`。
- 写到一半偷懒，留下 `todo!()`、`debugger` 或 `// ... rest of implementation`。

Linter 管的是代码风格；测试框架只会告诉你“全绿了”，不会告诉你 Agent 是把断言删光才绿的。`sloptrap` 挂在每轮 Agent 结束前，自动把这些糊弄人的改动拦下来，省得你 Review 时才发现。

## 快速开始

**1. 先扫一遍你现有的 git 历史**（不用安装）：

```bash
npx sloptrap audit --commits 30
```

**2. 给你的编程 Agent 装上自动拦截钩子：**

```bash
npm i -g sloptrap
sloptrap init
```

`sloptrap init` 会自动识别仓库里在用的 Agent，把钩子合并进现有配置，不会动你原来的其他钩子。

一旦触发规则，Agent 会收到一行简洁的反馈，直接照着修：

```text
src/auth.test.ts:4 | SL013 | assertions 2 -> 0 in test 'verifies token' | Restore assertions or replace them with an explicit assert/expect/verify/check helper
src/retry.ts:4 | SL001 | empty catch {} block | Handle, log, or rethrow the error instead of swallowing it
```

## 能抓哪些问题

支持 **TypeScript/TSX**、**JavaScript/JSX**、**Python**、**Rust** 和 **Go**，只检查当前 diff 改动到的代码。

- **吞掉异常和半成品：** 空的 `catch {}` / `except: pass` / `if err != nil {}`、`todo!()` / `unimplemented!()`、非抽象方法里的 `NotImplementedError`、残留的 `debugger` / `breakpoint()` / `dbg!()`，以及 `// ... rest of implementation` 占位注释。
- **被掏空或跳过的测试：** 已有测试里被删掉的断言（完整对比修改前后的语法树）、新加的跳过标记（`.skip`、`#[ignore]`、`@pytest.mark.skip`），以及 `expect(true).toBe(true)` 这类废话断言。
- **屏蔽类型和 Lint 检查：** `@ts-ignore`、`@ts-nocheck`、裸 `@ts-expect-error`、`# type: ignore`、`# noqa`、`//nolint`、`#[allow(warnings)]`。
- **仅警告、不阻断（`check` 和 `audit` 可见，Hook 不拦截）：** `console.log`、新增 `as any`、没有断言的新测试、重复的工具函数、只改注释的无效提交。

遇到确实合理的例外，可以在同行（或上一行）加 `// sloptrap-ignore: SL001`，或在文件顶部加 `// sloptrap-ignore-file: all`。

<details>
<summary>查看全部 13 条规则（SL001 到 SL043）</summary>

| ID | 名称 | 默认级别 | 语言 | 触发条件 |
|---|---|---|---|---|
| `SL001` | `swallowed-error` | `error` | TS/JS, Py, Rs, Go | 无注释的空 `catch {}`、`except: pass`、`if err != nil {}`、`Err(_) => {}` |
| `SL002` | `stub-panic` | `error` | TS/JS, Py, Rs, Go | `todo!()`、`unimplemented!()`、非抽象 `NotImplementedError`、`'not implemented'` 抛错 |
| `SL010` | `tautological-assert` | `error` | TS/JS, Py, Rs, Go | `expect(true).toBe(true)`、`assert True`、`assert_eq!(x, x)`、`assert.Equal(t, x, x)` |
| `SL011` | `hollow-test` | `warn` | TS/JS, Py, Rs, Go | 新增测试函数里没有任何断言或校验调用 |
| `SL012` | `disabled-test` | `error` | TS/JS, Py, Rs, Go | `.skip`、`xit`、`@pytest.mark.skip`、`#[ignore]`、无条件 `t.Skip` |
| `SL013` | `deleted-assertion` | `error` / `warn` | TS/JS, Py, Rs, Go | 已有测试的断言减少（`>0 -> 0` 报错；部分减少警告；换成断言 helper 放行） |
| `SL020` | `suppression-bypass` | `error` | TS/JS, Py, Rs, Go | `@ts-ignore`、`@ts-nocheck`、裸 `@ts-expect-error`、`# type: ignore`、`# noqa`、`//nolint`、`#[allow(warnings)]` |
| `SL021` | `lazy-any` | `warn` | TS/TSX | 新增 `as any`、`as unknown as`、`: any`（跳过 `.d.ts`） |
| `SL030` | `truncation-marker` | `error` | TS/JS, Py, Rs, Go | `// ... rest of`、`// existing code unchanged`、裸 `// TODO: implement` |
| `SL031` | `debug-leftover` | `error` / `warn` | TS/JS, Py, Rs | `debugger`、`breakpoint()`、`dbg!()`（`error`）；`console.log`（`warn`）；测试文件豁免 |
| `SL040` | `duplicate-helper` | `warn` | TS/JS, Py, Rs, Go | 新写的非平凡函数和仓库里已有函数结构重复 |
| `SL042` | `protected-path-touch` | `error` | 全部 | 修改了你在 `protected_paths` 里手动配置的受保护路径（默认空） |
| `SL043` | `comment-only-churn` | `warn` | TS/JS, Py, Rs, Go | 文件里只改了注释（新增文档注释放行） |

</details>

## 为什么不会打扰你干活

- **不动你自己的未提交代码。** 每次发提示词前，`sloptrap` 会先给工作区拍个快照，只拦 Agent 这一轮新写出的问题，你原本写到一半的代码不会误伤。
- **不会把 Agent 卡进死循环。** 同一个报错连续出现两次，或者一轮里已经拦截了 2 次，`sloptrap` 就会自动放行，把控制权交回给你。
- **够快，而且出错默认放行。** Hook 本地运行约 10ms（Linux）/ 25ms（macOS），只跑阻断级规则。不在 git 仓库里，或者遇到任何异常，都会安静放行，不耽误干活。
- **装得干净，拆得也干净。** `sloptrap init` 只合并条目、不动其他配置；想卸载时跑一遍 `sloptrap init --remove` 即可完全还原。

## 支持的 Agent

| Agent | 配置文件 | 触发时机 |
|---|---|---|
| **Claude Code** | `.claude/settings.local.json`（`--team`: `settings.json`） | `UserPromptSubmit` / `Stop` |
| **Codex CLI** | `.codex/hooks.json` | `UserPromptSubmit` / `Stop` |
| **Cursor** | `.cursor/hooks.json` | `beforeSubmitPrompt` / `stop` |
| **Gemini CLI** | `.gemini/settings.json` | `BeforeAgent` / `AfterAgent` |
| **OpenCode** | `.opencode/plugins/sloptrap.ts` | `session.execution.started` / `succeeded` |
| **Git** | `.git/hooks/pre-commit` | `pre-commit`（`check --staged`） |

## 安装

先试一次，不安装：

```bash
npx sloptrap audit --commits 30
uvx sloptrap audit --commits 30
```

全局安装（启用约 10ms 钩子）：

```bash
npm i -g sloptrap        # Node.js >= 18
uv tool install sloptrap # Python (uv)
cargo install sloptrap   # Rust
```

各平台预编译二进制和 `SHA256SUMS.txt`（Linux x64/arm64、macOS arm64/x64、Windows x64）可在 [GitHub Releases](https://github.com/MuhammadSadiyev/sloptrap/releases) 下载。

## 常用命令

```bash
sloptrap audit --commits 30           # 扫描最近 30 个提交
sloptrap audit --since main           # 扫描某个分支之后的提交
sloptrap check                        # 检查未提交的改动
sloptrap check --staged               # 只检查暂存区改动
sloptrap check --base origin/main     # 检查当前分支相对目标分支的改动
sloptrap init                         # 自动检测 Agent 并安装钩子
sloptrap init --agents claude,cursor  # 为指定 Agent 安装钩子
sloptrap init --agents claude --team  # 写入团队共享 .claude/settings.json
sloptrap init --remove --agents all   # 移除所有 sloptrap 钩子
sloptrap rules                        # 列出所有规则和默认级别
```

## 配置

可选，默认开箱即用（`protected_paths = []`）。需要自定义时在仓库根目录建一个 `sloptrap.toml`：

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

## 速度

使用 Rust 和 Tree-sitter 编写（约 8 MB 单二进制）。在 500 个源文件仓库（TS、Python、Rust、Go 各 125 个文件，30 个提交，5 个改动文件）上通过 [`scripts/bench_500.py`](scripts/bench_500.py) 实测，取 5 次运行中位数：

| 命令 | Linux (`x86_64`) | macOS (`arm64`) | Windows (`x86_64`) |
|---|---:|---:|---:|
| `hook start`（干净 500 文件仓库） | `4.7 ms` | `12.8 ms` | `38.4 ms` |
| `hook stop`（5 个改动文件） | `9.9 ms` | `26.3 ms` | `77.0 ms` |
| `hook stop`（含 Rust/测试前后对比） | `11.9 ms` | `33.3 ms` | `108.4 ms` |
| `check`（热缓存） | `17.8 ms` | `37.3 ms` | `120.4 ms` |
| `check`（冷缓存） | `95.2 ms` | `59.8 ms` | `197.8 ms` |
| `audit --commits 30` | `115.9 ms` | `90.7 ms` | `179.2 ms` |

## 协议

[MIT](LICENSE)
