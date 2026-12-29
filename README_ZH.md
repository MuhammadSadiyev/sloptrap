# sloptrap

[English](README.md) | [简体中文](README_ZH.md)

**确定性的 Rust + Tree-sitter diff 门禁工具，零 LLM Token 拦截 AI 编程垃圾代码（AI Slop）。**

```bash
# 1. 零风险扫描现有 git 提交历史，立即生成体检报告
npx sloptrap audit --commits 30

# 2. 自动检测已安装的编程 Agent 并幂等挂载 Start/Stop 钩子
sloptrap init
```

支持 **TypeScript/TSX、JavaScript/JSX、Python、Rust 和 Go**。单个 `8.27 MB` 原生二进制文件，MIT 开源协议。

| Agent | 写入配置 | Start 快照 | Stop 门禁 | 阻断协议 |
|---|---|---|---|---|
| **Claude Code** | `.claude/settings.local.json`（`--team` -> `settings.json`） | `UserPromptSubmit` | `Stop` | `exit 2` + `stderr` |
| **Codex CLI** | `.codex/hooks.json` | `UserPromptSubmit` | `Stop` | `{"decision":"block","reason":"..."}` |
| **Cursor** | `.cursor/hooks.json` | `beforeSubmitPrompt` | `stop` | `{"followup_message":"..."}` |
| **Gemini CLI** | `.gemini/settings.json` | `BeforeAgent` | `AfterAgent` | `{"decision":"deny","reason":"..."}` |
| **OpenCode** | `.opencode/plugins/sloptrap.ts` | `chat.message` / `tool.execute.before` | `session.idle` | `exit 2` -> `client.session.prompt` |
| **Git** | `.git/hooks/pre-commit` | — | `pre-commit` | `sloptrap check --staged` |

---

## 为什么选择 sloptrap？

AI 编程 Agent 很少留下语法错误，但经常引入**静默缺陷**：空 `catch`/`except` 吞异常、删除测试断言、`todo!()` 占位、`@ts-ignore` / `# noqa` 绕过检查、`// ... rest of` 截断注释，以及重复造轮子。

- **修改前后完整 AST 对比：** `SL013` 和 `SL043` 通过单次 `git cat-file --batch` 流批量读取修改前文件，对比完整 AST（绝不逐文件调用 `git show`）。
- **脏工作区（Dirty WIP）隔离：** `start` 钩子记录已有未提交改动（`blake3` 文件摘要、包含 `enclosing_scope` 的指纹多重集以及测试断言计数）。未触碰的 WIP 不会被阻断，行号平移不会误报，回合内 `git commit` 的代码也会被捕获。
- **熔断器与 Fail-Open：** 同一问题连续重复一次或达到 `max_blocks = 2` 时立即放行并在 `stderr` 提示；非 git 目录、非法 JSON 或内部异常均严格按各 Agent 协议 Fail-Open。
- **极速钩子：** 未启用 `--strict` 时，hook 模式跳过所有 `warn` 规则（包括 `SL040` 全仓库重复索引）。

---

## 安装

```bash
# 直接运行（基于 @sloptrap/* optionalDependencies 原生二进制，无 postinstall 脚本）
npx sloptrap audit --commits 30

# 全局安装
npm install -g sloptrap         # Node.js >= 18
uvx sloptrap audit --commits 30 # Python 原生 wheel（maturin）
cargo install sloptrap          # 从源码编译（Rust 1.90+）
```

---

## 常用命令

```bash
sloptrap audit --commits 30              # 审计最近 30 个提交
sloptrap audit --since main --format json
sloptrap check                           # 检查工作区相对 HEAD 的 diff（全部 13 条规则）
sloptrap check --staged                  # 检查暂存区
sloptrap check --base origin/main        # 对比目标分支
sloptrap check --format agent            # 精简阻断输出（仅 error，上限 8 条）
sloptrap init                            # 自动检测 Agent 并安全合并配置（支持 JSONC）
sloptrap init --agents claude,cursor     # 指定目标（或 --agents all）
sloptrap init --agents claude --team     # Claude Code 写入共享 .claude/settings.json
sloptrap init --remove --agents all      # 仅移除 sloptrap 添加的条目
sloptrap rules                           # 查看全部规则及默认级别
```

---

## 规则一览（v0.1）

| ID | 规则名 | 默认级别 | 语言 | 说明 |
|---|---|---|---|---|
| `SL001` | `swallowed-error` | `error` | TS/JS, Py, Rs, Go | 无解释注释的空 `catch {}`、`except: pass`、`if err != nil {}`、`Err(_) => {}` |
| `SL002` | `stub-panic` | `error` | TS/JS, Py, Rs, Go | 生产代码中的 `todo!()`、`unimplemented!()`、非抽象 `NotImplementedError`、`not implemented` 抛错 |
| `SL010` | `tautological-assert` | `error` | TS/JS, Py, Rs, Go | 恒真断言，如 `expect(true).toBe(true)`、`assert True`、`assert_eq!(x, x)` |
| `SL011` | `hollow-test` | `warn` | TS/JS, Py, Rs, Go | 新增测试函数缺少断言或校验调用 |
| `SL012` | `disabled-test` | `error` | TS/JS, Py, Rs, Go | 新增 `.skip`、`xit`、`@pytest.mark.skip`、`#[ignore]`、无条件 `t.Skip` |
| `SL013` | `deleted-assertion` | `error` / `warn` | TS/JS, Py, Rs, Go | AST 断言数下降（`>0 -> 0` 为 error，部分减少为 warn；替换为断言辅助函数放行） |
| `SL020` | `suppression-bypass` | `error` | TS/JS, Py, Rs, Go | 宽泛屏蔽注解：`@ts-ignore`、无理由 `@ts-expect-error`、裸 `# type: ignore`/`# noqa`/`//nolint`、`#[allow(warnings)]` |
| `SL021` | `lazy-any` | `warn` | TS/TSX | 新增 `as any`、`as unknown as`、`: any`（排除 `.d.ts`） |
| `SL030` | `truncation-marker` | `error` | TS/JS, Py, Rs, Go | AI 截断/占位注释（`// ... rest of`、`// existing code unchanged`、裸 `// TODO: implement`） |
| `SL031` | `debug-leftover` | `error` / `warn` | TS/JS, Py, Rs | `debugger`/`breakpoint()`/`dbg!()`（`error`），`console.log`（`warn`）；测试文件豁免 |
| `SL040` | `duplicate-helper` | `warn` | TS/JS, Py, Rs, Go | 新函数（`>= 12` 语句或 `>= 40` 节点且含分支/循环）与现有生产函数重复（增量磁盘缓存） |
| `SL042` | `protected-path-touch` | `error` | 全部 | 受保护路径修改（默认 `[]` 关闭，需在 `sloptrap.toml` 显式配置） |
| `SL043` | `comment-only-churn` | `warn` | TS/JS, Py, Rs, Go | 修改前后非注释 AST token 完全相同（允许纯文档注释新增） |

---

## 基准测试（500 文件多语言仓库）

在 Windows（`x86_64-pc-windows-gnu`）上使用 `release` 构建（`8.27 MB`，`lto = true`，`codegen-units = 1`，`strip = true`）测试：500 个生产文件（TS/Python/Rust/Go 各 125 个）、30 个提交、5 个改动文件，预热 1 次后取 **5 次运行中位数**：

| 命令 | 总耗时中位数 | 内部耗时中位数 | 说明 |
|---|---:|---:|---|
| `sloptrap hook claude --event start` | `179.3 ms` | — | 干净工作区，完全跳过 Tree-sitter（主要为 Windows `git.exe` 启动开销） |
| `sloptrap hook claude --event stop` | `389.2 ms` | — | 5 个改动文件，仅运行阻断规则（跳过 `SL040`） |
| `sloptrap check`（冷 `SL040` 缓存） | `529.2 ms` | — | 首次建立 500 个生产文件的增量 AST 索引缓存 |
| `sloptrap check`（热 `SL040` 缓存） | `472.4 ms` | `399.0 ms` | 复用 `(path, mtime, size)` 缓存哈希 |
| `sloptrap audit --commits 30` | `646.6 ms` | `563.0 ms` | 1 次 `git log --raw` + 1 次 `git cat-file --batch`，并行 Myers diff 与 AST |

---

## 协议

[MIT](LICENSE)
