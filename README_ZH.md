<div align="center">
  <img src="https://raw.githubusercontent.com/MuhammadSadiyev/sloptrap/main/assets/wordmark.svg" alt="sloptrap" width="280">
  <p>
    <a href="README.md">English</a> | <a href="README_ZH.md">简体中文</a>
  </p>
</div>

`sloptrap` 是一个本地 git diff 检查工具，用于 Claude Code、Cursor、Codex、Gemini CLI 和 OpenCode 等编程 Agent。它挂在 Agent 每轮结束时的钩子上，拦截那些让构建表面变绿但没真正修好问题的改动：空 `catch {}`、被删掉的测试断言、给失败测试加 `.skip`、`todo!()` 占位，或者 `@ts-ignore` / `# noqa`。

这类改动往往能通过 `eslint`、`ruff` 和测试套件，因为代码还能编译、剩下的测试也是绿的。`sloptrap` 用 Tree-sitter 在本地解析修改前后的 diff（不调用 LLM，单次钩子约 10-30ms），发现问题后返回简短报错，让 Agent 先改好再结束。

![sloptrap 终端演示](https://raw.githubusercontent.com/MuhammadSadiyev/sloptrap/main/assets/demo.gif)

## 示例

假设你让 Agent 修复一个失败的测试，它为了让 `npm test` 变绿做了如下改动：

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

没有 `sloptrap` 时，`npm test` 退出码为 `0`，`eslint` 也能通过，Agent 会直接汇报“已修复”。如果你在 Review 时没逐行盯住这个 diff，失效的鉴权逻辑就会在没有真正测试的情况下被合并。

装了 `sloptrap` 后，停止钩子会在回合结束前同时拦下被删掉的断言（`SL013`）和空 `catch {}`（`SL001`），把报错直接退回给 Agent 去修：

```text
src/auth.test.ts:1 | SL013 | assertions 2 -> 0 in test 'verifies expired token' | Restore assertions or replace them with an explicit assert/expect/verify/check helper
src/auth.test.ts:4 | SL001 | empty catch {} block | Handle, log, or rethrow the error instead of swallowing it
```

## 开始使用

不用安装，直接扫描当前仓库最近 30 个提交：

```bash
npx sloptrap audit --commits 30
```

如果要用作 Agent 钩子，建议全局安装（避免每次触发钩子都要等 `npx` 启动），然后在仓库里运行 `init`：

```bash
npm i -g sloptrap
sloptrap init
```

其他安装方式：

```bash
uv tool install sloptrap   # Python (uv)
cargo install sloptrap     # Rust
```

单次运行也可以用 `uvx sloptrap audit --commits 30`。Linux、macOS、Windows 的预编译二进制和 `SHA256SUMS.txt` 在 [GitHub Releases](https://github.com/MuhammadSadiyev/sloptrap/releases)。

## 钩子机制

`sloptrap init` 会检测仓库里已有的 Agent 配置，把条目合并进去，不动原来的其他钩子；执行 `sloptrap init --remove` 只会移除 `sloptrap` 自己加的条目。

| Agent | 配置文件 | 钩子事件 |
|---|---|---|
| Claude Code | `.claude/settings.local.json`（`--team`: `settings.json`） | `UserPromptSubmit`, `Stop` |
| Codex CLI | `.codex/hooks.json` | `UserPromptSubmit`, `Stop` |
| Cursor | `.cursor/hooks.json` | `beforeSubmitPrompt`, `stop` |
| Gemini CLI | `.gemini/settings.json` | `BeforeAgent`, `AfterAgent` |
| OpenCode | `.opencode/plugins/sloptrap.ts` | `session.execution.started`, `succeeded` |
| Git | `.git/hooks/pre-commit` | `pre-commit`（`check --staged`） |

回合开始时，`sloptrap` 会先给工作区里已有的未提交改动拍快照，所以 Agent 结束时不会误报你原本写到一半的代码。如果同一个报错重复出现，或者单轮被拦截达到 `max_hook_blocks` 次（默认 `2`），钩子会停止阻断并往 `stderr` 打印提示，避免陷入死循环。不在 git 仓库里或遇到内部异常时默认放行。

## 规则

支持 TypeScript/TSX、JavaScript/JSX、Python、Rust 和 Go，只检查 diff 中改动到的行。钩子默认只阻断 `error` 规则（在 `sloptrap hook` 中传 `--strict` 或在 `sloptrap.toml` 里把规则设为 `"error"` 也会阻断）；`warn` 规则会显示在 `check` 和 `audit` 输出中。

| 规则 | 默认级别 | 触发条件 |
|---|---|---|
| `SL001` | `error` | 无注释的空 `catch {}`、`except: pass`、`if err != nil {}`、`Err(_) => {}` |
| `SL002` | `error` | `todo!()`、`unimplemented!()`、`@abstractmethod` 之外的 `NotImplementedError`、`"not implemented"` 抛错 |
| `SL010` | `error` | `expect(true).toBe(true)`、`assert True`、`assert_eq!(x, x)`、`assert.Equal(t, x, x)` |
| `SL011` | `warn` | 新增测试函数里没有断言或校验调用 |
| `SL012` | `error` | 新增的 `.skip`、`xit`、`@pytest.mark.skip`、`#[ignore]`、无条件 `t.Skip` |
| `SL013` | `error` / `warn` | 已有测试断言降为 0（`error`）或数量减少（`warn`）；改用 `assert*`/`verify*` 等辅助函数放行 |
| `SL020` | `error` | `@ts-ignore`、`@ts-nocheck`、裸 `@ts-expect-error`、`# type: ignore`、`# noqa`、`//nolint`、`#[allow(warnings)]` |
| `SL021` | `warn` | TS/TSX 中新增的 `as any`、`as unknown as`、`: any`（跳过 `.d.ts`） |
| `SL030` | `error` | `// ... rest of`、`// existing code unchanged` 等截断占位注释（普通 `TODO` 注释忽略） |
| `SL031` | `error` / `warn` | 非测试文件中的 `debugger`、`breakpoint()`、`dbg!()`（`error`）和 `console.log`（`warn`） |
| `SL040` | `warn` | 新增的非平凡函数（12+ 语句或 40+ AST 节点且含分支/循环）与仓库已有函数重复（仅 `check` 运行） |
| `SL042` | `error` | 修改了 `sloptrap.toml` 中 `protected_paths` 指定的路径（未配置时关闭） |
| `SL043` | `warn` | 文件只改了注释（新增文档注释放行） |

如需忽略单条误报，可在同行或上一行写 `// sloptrap-ignore: SL001`，或在文件顶部写 `// sloptrap-ignore-file: all`。

## 命令

```bash
sloptrap audit --commits 30           # 扫描最近 git 历史
sloptrap audit --since main           # 扫描某个分支之后的提交
sloptrap check                        # 检查工作区相对 HEAD 的改动
sloptrap check --staged               # 只检查暂存区
sloptrap check --base origin/main     # 对比目标分支
sloptrap init                         # 为检测到的 Agent 安装钩子
sloptrap init --agents claude,cursor  # 为指定 Agent 安装（或 all）
sloptrap init --agents claude --team  # 写入共享 .claude/settings.json
sloptrap init --remove --agents all   # 移除 sloptrap 钩子
sloptrap rules                        # 列出规则和默认级别
```

## 配置

可选。在仓库根目录放一个 `sloptrap.toml` 即可覆盖默认值（`protected_paths` 默认为空）：

```toml
max_file_bytes = 524288
max_line_len = 1000
allow_commented_empty_catch = true
hook_no_snapshot = "warn_only" # 或 "strict"（没有 start 快照时也照常阻断）
max_hook_blocks = 2
exclude = ["vendor/**", "generated/**"]
protected_paths = []           # 如 ["migrations/**", "Cargo.lock"]

[rules]
SL021 = "off"
SL040 = "warn"
```

## 基准测试

使用 Rust 编写（约 8 MB 单二进制）。在 500 个源文件仓库（TS、Python、Rust、Go 各 125 个文件；30 个提交；5 个改动文件）上通过 [`scripts/bench_500.py`](scripts/bench_500.py) 在 GitHub Actions release 构建上实测，取 5 次中位数：

| 命令 | Linux (`x86_64`) | macOS (`arm64`) | Windows (`x86_64`) |
|---|---:|---:|---:|
| `hook start`（干净工作区） | `4.7 ms` | `12.8 ms` | `38.4 ms` |
| `hook stop`（5 个改动文件） | `9.9 ms` | `26.3 ms` | `77.0 ms` |
| `hook stop`（含 Rust/测试前后对比） | `11.9 ms` | `33.3 ms` | `108.4 ms` |
| `check`（热缓存） | `17.8 ms` | `37.3 ms` | `120.4 ms` |
| `check`（冷缓存） | `95.2 ms` | `59.8 ms` | `197.8 ms` |
| `audit --commits 30` | `115.9 ms` | `90.7 ms` | `179.2 ms` |

## 协议

[MIT](LICENSE)
