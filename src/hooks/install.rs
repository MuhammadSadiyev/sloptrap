use std::path::Path;

use serde_json::{Map, Value, json};

use crate::diff::resolve_git_dir;
use crate::hooks::jsonc::parse_jsonc;
use crate::util::atomic_write;

const OPENCODE_MARKER: &str = "// managed-by: sloptrap";
const GIT_START_MARKER: &str = "# >>> sloptrap >>>";
const GIT_END_MARKER: &str = "# <<< sloptrap <<<";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallTarget {
    Claude,
    Codex,
    Cursor,
    Gemini,
    Opencode,
    Git,
}

impl InstallTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
            Self::Gemini => "gemini",
            Self::Opencode => "opencode",
            Self::Git => "git",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            "cursor" => Some(Self::Cursor),
            "gemini" => Some(Self::Gemini),
            "opencode" => Some(Self::Opencode),
            "git" | "pre-commit" => Some(Self::Git),
            _ => None,
        }
    }

    pub fn all() -> &'static [Self] {
        &[
            Self::Claude,
            Self::Codex,
            Self::Cursor,
            Self::Gemini,
            Self::Opencode,
            Self::Git,
        ]
    }
}

#[derive(Debug, Default)]
pub struct InitSummary {
    pub messages: Vec<String>,
    pub warnings: Vec<String>,
}

/// Detects coding agents present in the repo or user environment without creating directories.
pub fn detect_agents(repo_root: &Path) -> Vec<InstallTarget> {
    let mut found = Vec::new();
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from);

    let has_in_home = |sub: &str| home.as_ref().is_some_and(|h| h.join(sub).exists());

    if repo_root.join(".claude").exists()
        || repo_root.join("CLAUDE.md").exists()
        || has_in_home(".claude")
        || command_exists("claude")
    {
        found.push(InstallTarget::Claude);
    }
    if repo_root.join(".codex").exists() || has_in_home(".codex") || command_exists("codex") {
        found.push(InstallTarget::Codex);
    }
    if repo_root.join(".cursor").exists()
        || repo_root.join(".cursorrules").exists()
        || has_in_home(".cursor")
    {
        found.push(InstallTarget::Cursor);
    }
    if repo_root.join(".gemini").exists()
        || repo_root.join("GEMINI.md").exists()
        || has_in_home(".gemini")
        || command_exists("gemini")
    {
        found.push(InstallTarget::Gemini);
    }
    if repo_root.join(".opencode").exists()
        || repo_root.join("opencode.json").exists()
        || has_in_home(".config/opencode")
        || command_exists("opencode")
    {
        found.push(InstallTarget::Opencode);
    }
    found
}

/// Returns true if a `sloptrap` executable is currently discoverable on `PATH`.
pub fn sloptrap_in_path() -> bool {
    command_exists("sloptrap")
}

fn command_exists(name: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return true;
        }
        #[cfg(target_os = "windows")]
        {
            for ext in ["exe", "cmd", "bat"] {
                if dir.join(format!("{name}.{ext}")).is_file() {
                    return true;
                }
            }
        }
    }
    false
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

/// Resolves `--agents` selector (`auto`, `all`, or comma-separated list).
pub fn resolve_targets(
    repo_root: &Path,
    spec: &str,
    remove: bool,
) -> Result<Vec<InstallTarget>, String> {
    let trimmed = spec.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed == "auto" {
        if remove {
            return Ok(InstallTarget::all().to_vec());
        }
        return Ok(detect_agents(repo_root));
    }
    if trimmed == "all" {
        return Ok(InstallTarget::all().to_vec());
    }
    let mut out = Vec::new();
    for part in trimmed.split(',') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        let target = InstallTarget::parse(p)
            .ok_or_else(|| format!("unknown agent '{p}' (expected auto, all, claude, codex, cursor, gemini, opencode, git)"))?;
        if !out.contains(&target) {
            out.push(target);
        }
    }
    Ok(out)
}

/// Installs or removes sloptrap hooks idempotently across the selected targets.
pub fn run_init(
    repo_root: &Path,
    targets: &[InstallTarget],
    team: bool,
    remove: bool,
) -> Result<InitSummary, String> {
    let mut summary = InitSummary::default();

    if targets.is_empty() {
        summary.messages.push(
            "No coding agents auto-detected. Run `sloptrap init --agents claude,cursor` or `sloptrap init --agents all`."
                .to_string(),
        );
        return Ok(summary);
    }

    for target in targets {
        let msg = if remove {
            remove_target(repo_root, *target, team)?
        } else {
            install_target(repo_root, *target, team)?
        };
        if let Some(m) = msg {
            summary.messages.push(m);
        }
    }
    if !remove && !sloptrap_in_path() {
        summary.warnings.push(
            "warning: `sloptrap` was not found on PATH; installed hooks invoke `sloptrap` directly and will fail or fail-open until installed globally."
                .to_string(),
        );
        summary.warnings.push(
            "Install globally for 10ms hooks: npm i -g sloptrap | uv tool install sloptrap | cargo install sloptrap"
                .to_string(),
        );
    }
    Ok(summary)
}

fn install_target(
    repo_root: &Path,
    target: InstallTarget,
    team: bool,
) -> Result<Option<String>, String> {
    match target {
        InstallTarget::Claude => {
            let rel = if team {
                ".claude/settings.json"
            } else {
                ".claude/settings.local.json"
            };
            let path = repo_root.join(rel);
            let mut root = load_or_empty_json(&path)?;
            ensure_nested_hook(
                &mut root,
                "UserPromptSubmit",
                "sloptrap hook claude --event start",
                "sloptrap hook claude",
                None,
            );
            ensure_nested_hook(
                &mut root,
                "Stop",
                "sloptrap hook claude --event stop",
                "sloptrap hook claude",
                None,
            );
            write_json(&path, &root)?;
            Ok(Some(format!("claude   -> {rel} (UserPromptSubmit + Stop)")))
        }
        InstallTarget::Codex => {
            let rel = ".codex/hooks.json";
            let path = repo_root.join(rel);
            let mut root = load_or_empty_json(&path)?;
            ensure_nested_hook(
                &mut root,
                "UserPromptSubmit",
                "sloptrap hook codex --event start",
                "sloptrap hook codex",
                None,
            );
            ensure_nested_hook(
                &mut root,
                "Stop",
                "sloptrap hook codex --event stop",
                "sloptrap hook codex",
                None,
            );
            write_json(&path, &root)?;
            Ok(Some(format!(
                "codex    -> {rel} (UserPromptSubmit + Stop; run `/hooks` in Codex to trust)"
            )))
        }
        InstallTarget::Cursor => {
            let rel = ".cursor/hooks.json";
            let path = repo_root.join(rel);
            let mut root = load_or_empty_json(&path)?;
            let obj = root
                .as_object_mut()
                .ok_or_else(|| format!("{rel} root must be a JSON object"))?;
            obj.entry("version".to_string()).or_insert_with(|| json!(1));
            ensure_cursor_hook(
                obj,
                "beforeSubmitPrompt",
                "sloptrap hook cursor --event start",
                "sloptrap hook cursor",
            );
            ensure_cursor_hook(
                obj,
                "stop",
                "sloptrap hook cursor --event stop",
                "sloptrap hook cursor",
            );
            write_json(&path, &root)?;
            Ok(Some(format!(
                "cursor   -> {rel} (beforeSubmitPrompt + stop)"
            )))
        }
        InstallTarget::Gemini => {
            let rel = ".gemini/settings.json";
            let path = repo_root.join(rel);
            let mut root = load_or_empty_json(&path)?;
            ensure_nested_hook(
                &mut root,
                "BeforeAgent",
                "sloptrap hook gemini --event start",
                "sloptrap hook gemini",
                Some("*"),
            );
            ensure_nested_hook(
                &mut root,
                "AfterAgent",
                "sloptrap hook gemini --event stop",
                "sloptrap hook gemini",
                Some("*"),
            );
            write_json(&path, &root)?;
            Ok(Some(format!(
                "gemini   -> {rel} (BeforeAgent + AfterAgent)"
            )))
        }
        InstallTarget::Opencode => {
            let rel = ".opencode/plugins/sloptrap.ts";
            let path = repo_root.join(rel);
            atomic_write(&path, OPENCODE_PLUGIN.as_bytes())
                .map_err(|e| format!("failed to write {rel}: {e}"))?;
            Ok(Some(format!(
                "opencode -> {rel} (session.execution.started + session.execution.succeeded)"
            )))
        }
        InstallTarget::Git => {
            let Some(git_dir) = resolve_git_dir(repo_root) else {
                return Ok(Some(
                    "git      -> skipped (not a git repository)".to_string(),
                ));
            };
            let hook_path = git_dir.join("hooks").join("pre-commit");
            let existing = std::fs::read_to_string(&hook_path).unwrap_or_default();
            let updated = upsert_git_block(&existing);
            atomic_write(&hook_path, updated.as_bytes())
                .map_err(|e| format!("failed to write git pre-commit hook: {e}"))?;
            set_executable(&hook_path);
            Ok(Some(
                "git      -> .git/hooks/pre-commit (`sloptrap check --staged`)".to_string(),
            ))
        }
    }
}

fn remove_target(
    repo_root: &Path,
    target: InstallTarget,
    team: bool,
) -> Result<Option<String>, String> {
    match target {
        InstallTarget::Claude => {
            let mut msgs = Vec::new();
            let rels: &[&str] = if team {
                &[".claude/settings.json", ".claude/settings.local.json"]
            } else {
                &[".claude/settings.local.json", ".claude/settings.json"]
            };
            for rel in rels {
                let path = repo_root.join(rel);
                if remove_from_nested_json(
                    &path,
                    &["UserPromptSubmit", "Stop"],
                    "sloptrap hook claude",
                )? {
                    msgs.push(format!("claude   -> removed from {rel}"));
                }
            }
            if msgs.is_empty() {
                Ok(None)
            } else {
                Ok(Some(msgs.join("\n")))
            }
        }
        InstallTarget::Codex => {
            let rel = ".codex/hooks.json";
            let path = repo_root.join(rel);
            if remove_from_nested_json(&path, &["UserPromptSubmit", "Stop"], "sloptrap hook codex")?
            {
                Ok(Some(format!("codex    -> removed from {rel}")))
            } else {
                Ok(None)
            }
        }
        InstallTarget::Cursor => {
            let rel = ".cursor/hooks.json";
            let path = repo_root.join(rel);
            if remove_from_cursor_json(
                &path,
                &["beforeSubmitPrompt", "stop"],
                "sloptrap hook cursor",
            )? {
                Ok(Some(format!("cursor   -> removed from {rel}")))
            } else {
                Ok(None)
            }
        }
        InstallTarget::Gemini => {
            let rel = ".gemini/settings.json";
            let path = repo_root.join(rel);
            if remove_from_nested_json(
                &path,
                &["BeforeAgent", "AfterAgent"],
                "sloptrap hook gemini",
            )? {
                Ok(Some(format!("gemini   -> removed from {rel}")))
            } else {
                Ok(None)
            }
        }
        InstallTarget::Opencode => {
            let rel = ".opencode/plugins/sloptrap.ts";
            let path = repo_root.join(rel);
            if path.is_file()
                && let Ok(content) = std::fs::read_to_string(&path)
                && content.starts_with(OPENCODE_MARKER)
            {
                std::fs::remove_file(&path).map_err(|e| format!("failed to remove {rel}: {e}"))?;
                return Ok(Some(format!("opencode -> removed {rel}")));
            }
            Ok(None)
        }
        InstallTarget::Git => {
            let Some(git_dir) = resolve_git_dir(repo_root) else {
                return Ok(None);
            };
            let hook_path = git_dir.join("hooks").join("pre-commit");
            if !hook_path.is_file() {
                return Ok(None);
            }
            let existing = std::fs::read_to_string(&hook_path)
                .map_err(|e| format!("failed to read pre-commit hook: {e}"))?;
            let Some(cleaned) = strip_git_block(&existing) else {
                return Ok(None);
            };
            let body_without_shebang = cleaned
                .lines()
                .filter(|l| !l.trim().is_empty() && !l.trim().starts_with("#!"))
                .count();
            if body_without_shebang == 0 {
                std::fs::remove_file(&hook_path)
                    .map_err(|e| format!("failed to remove pre-commit hook: {e}"))?;
            } else {
                atomic_write(&hook_path, cleaned.as_bytes())
                    .map_err(|e| format!("failed to update pre-commit hook: {e}"))?;
            }
            Ok(Some(
                "git      -> removed from .git/hooks/pre-commit".to_string(),
            ))
        }
    }
}

fn load_or_empty_json(path: &Path) -> Result<Value, String> {
    if !path.is_file() {
        return Ok(json!({}));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("failed to read '{}': {e}", path.display()))?;
    parse_jsonc(&text).map_err(|e| format!("failed to parse '{}': {e}", path.display()))
}

fn write_json(path: &Path, val: &Value) -> Result<(), String> {
    let mut text = serde_json::to_string_pretty(val)
        .map_err(|e| format!("failed to serialize JSON for '{}': {e}", path.display()))?;
    text.push('\n');
    atomic_write(path, text.as_bytes())
        .map_err(|e| format!("failed to write '{}': {e}", path.display()))
}

fn ensure_nested_hook(
    root: &mut Value,
    event: &str,
    command: &str,
    marker: &str,
    matcher: Option<&str>,
) {
    let Some(obj) = root.as_object_mut() else {
        return;
    };
    let hooks_obj = obj.entry("hooks".to_string()).or_insert_with(|| json!({}));
    let Some(hooks_map) = hooks_obj.as_object_mut() else {
        return;
    };
    let event_arr = hooks_map
        .entry(event.to_string())
        .or_insert_with(|| json!([]));
    let Some(groups) = event_arr.as_array_mut() else {
        return;
    };

    // Strip any existing sloptrap entries for this marker to stay strictly idempotent.
    remove_sloptrap_from_nested_groups(groups, marker);

    let mut entry = json!({
        "matcher": matcher.unwrap_or(""),
        "hooks": [
            {
                "type": "command",
                "command": command
            }
        ]
    });
    if let Some(m) = matcher {
        entry["matcher"] = json!(m);
    }
    groups.push(entry);
}

fn ensure_cursor_hook(root: &mut Map<String, Value>, event: &str, command: &str, marker: &str) {
    let hooks_obj = root.entry("hooks".to_string()).or_insert_with(|| json!({}));
    let Some(hooks_map) = hooks_obj.as_object_mut() else {
        return;
    };
    let arr = hooks_map
        .entry(event.to_string())
        .or_insert_with(|| json!([]));
    let Some(list) = arr.as_array_mut() else {
        return;
    };
    list.retain(|item| {
        item.get("command")
            .and_then(|c| c.as_str())
            .is_none_or(|s| !s.contains(marker))
    });
    list.push(json!({ "command": command }));
}

fn remove_sloptrap_from_nested_groups(groups: &mut Vec<Value>, marker: &str) -> bool {
    let mut changed = false;
    groups.retain_mut(|group| {
        let Some(inner) = group.get_mut("hooks").and_then(|h| h.as_array_mut()) else {
            return true;
        };
        let before = inner.len();
        inner.retain(|h| {
            h.get("command")
                .and_then(|c| c.as_str())
                .is_none_or(|s| !s.contains(marker))
        });
        if inner.len() != before {
            changed = true;
        }
        !inner.is_empty()
    });
    changed
}

fn remove_from_nested_json(path: &Path, events: &[&str], marker: &str) -> Result<bool, String> {
    if !path.is_file() {
        return Ok(false);
    }
    let mut root = load_or_empty_json(path)?;
    let mut changed = false;
    if let Some(hooks_map) = root.get_mut("hooks").and_then(|h| h.as_object_mut()) {
        for ev in events {
            let mut empty = false;
            if let Some(groups) = hooks_map.get_mut(*ev).and_then(|v| v.as_array_mut()) {
                if remove_sloptrap_from_nested_groups(groups, marker) {
                    changed = true;
                }
                empty = groups.is_empty();
            }
            if empty {
                hooks_map.remove(*ev);
            }
        }
    }
    if changed {
        write_json(path, &root)?;
    }
    Ok(changed)
}

fn remove_from_cursor_json(path: &Path, events: &[&str], marker: &str) -> Result<bool, String> {
    if !path.is_file() {
        return Ok(false);
    }
    let mut root = load_or_empty_json(path)?;
    let mut changed = false;
    if let Some(hooks_map) = root.get_mut("hooks").and_then(|h| h.as_object_mut()) {
        for ev in events {
            let mut empty = false;
            if let Some(list) = hooks_map.get_mut(*ev).and_then(|v| v.as_array_mut()) {
                let before = list.len();
                list.retain(|item| {
                    item.get("command")
                        .and_then(|c| c.as_str())
                        .is_none_or(|s| !s.contains(marker))
                });
                if list.len() != before {
                    changed = true;
                }
                empty = list.is_empty();
            }
            if empty {
                hooks_map.remove(*ev);
            }
        }
    }
    if changed {
        write_json(path, &root)?;
    }
    Ok(changed)
}

fn upsert_git_block(existing: &str) -> String {
    let block =
        format!("{GIT_START_MARKER}\nsloptrap check --staged || exit 1\n{GIT_END_MARKER}\n");
    let base = strip_git_block(existing).unwrap_or_else(|| {
        if existing.trim().is_empty() {
            "#!/bin/sh\n".to_string()
        } else {
            let mut s = existing.to_string();
            if !s.ends_with('\n') {
                s.push('\n');
            }
            s
        }
    });
    let mut out = base;
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&block);
    out
}

fn strip_git_block(existing: &str) -> Option<String> {
    let start = existing.find(GIT_START_MARKER)?;
    let after_start = &existing[start..];
    let end_rel = after_start.find(GIT_END_MARKER)?;
    let mut end = start + end_rel + GIT_END_MARKER.len();
    if existing.as_bytes().get(end) == Some(&b'\r') {
        end += 1;
    }
    if existing.as_bytes().get(end) == Some(&b'\n') {
        end += 1;
    }
    let mut out = String::with_capacity(existing.len());
    out.push_str(&existing[..start]);
    out.push_str(&existing[end..]);
    Some(out)
}

#[cfg(unix)]
fn set_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = std::fs::metadata(path) {
        let mut perms = meta.permissions();
        perms.set_mode(perms.mode() | 0o755);
        let _ = std::fs::set_permissions(path, perms);
    }
}

#[cfg(not(unix))]
fn set_executable(_path: &Path) {}

const OPENCODE_PLUGIN: &str = r#"// managed-by: sloptrap
// Zero-dependency fail-open plugin for OpenCode v2 (event.subscribe + session.prompt).
import { spawnSync } from "node:child_process";

function runSloptrap(event: "start" | "stop", payload: Record<string, unknown>): { status: number; stderr: string } {
  try {
    const res = spawnSync("sloptrap", ["hook", "opencode", "--event", event], {
      input: JSON.stringify(payload),
      encoding: "utf8",
      timeout: 5000,
    });
    return {
      status: typeof res.status === "number" ? res.status : 0,
      stderr: typeof res.stderr === "string" ? res.stderr.trim() : "",
    };
  } catch {
    return { status: 0, stderr: "" };
  }
}

function normPath(p: unknown): string {
  return typeof p === "string" ? p.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase() : "";
}

interface OpenCodeEvent {
  type?: string;
  data?: { sessionID?: string };
  properties?: { sessionID?: string };
  location?: { directory?: string };
}

interface OpenCodeContext {
  location?: { directory?: string };
  event?: { subscribe?: (opts: { signal: AbortSignal }) => AsyncIterable<OpenCodeEvent> };
  session?: { prompt?: (input: { sessionID: string; text: string }) => Promise<unknown> };
}

export default {
  id: "sloptrap",
  async setup(ctx: OpenCodeContext) {
    const projectDir = String(ctx?.location?.directory ?? "");
    const projectNorm = normPath(projectDir);
    const PENDING_FIX_TTL_MS = 120_000;
    const localSessions = new Set<string>();
    const pendingFixSessions = new Map<string, number>();
    const abort = new AbortController();

    if (ctx?.event?.subscribe) {
      void (async () => {
        try {
          for await (const ev of ctx.event.subscribe({ signal: abort.signal })) {
            try {
              const type = String(ev?.type ?? "");
              const sessionId = String(ev?.data?.sessionID ?? ev?.properties?.sessionID ?? "");
              const evDir = String(ev?.location?.directory ?? "");
              if (!sessionId) continue;

              // Only handle sessions belonging to this plugin's project directory.
              if (evDir && projectNorm && normPath(evDir) === projectNorm) {
                localSessions.add(sessionId);
              }
              if (projectNorm && evDir && normPath(evDir) !== projectNorm) {
                continue;
              }
              if (!localSessions.has(sessionId)) {
                if (type === "session.inbox.enqueued" || type === "session.execution.started") {
                  if (!evDir && projectDir) {
                    localSessions.add(sessionId);
                  }
                }
                if (!localSessions.has(sessionId)) continue;
              }

              if (type === "session.execution.started") {
                const pendingAt = pendingFixSessions.get(sessionId);
                if (pendingAt !== undefined) {
                  pendingFixSessions.delete(sessionId);
                  if (Date.now() - pendingAt <= PENDING_FIX_TTL_MS) {
                    // Preserve original turn baseline during a sloptrap-triggered fix turn.
                    continue;
                  }
                }
                runSloptrap("start", { session_id: sessionId, cwd: projectDir });
              } else if (type === "session.execution.succeeded" || type === "session.idle") {
                const res = runSloptrap("stop", { session_id: sessionId, cwd: projectDir });
                if (res.status === 2 && res.stderr && ctx?.session?.prompt) {
                  const now = Date.now();
                  if (pendingFixSessions.size > 32) {
                    for (const [k, ts] of pendingFixSessions) {
                      if (now - ts > PENDING_FIX_TTL_MS) pendingFixSessions.delete(k);
                    }
                  }
                  pendingFixSessions.set(sessionId, now);
                  try {
                    await ctx.session.prompt({
                      sessionID: sessionId,
                      text: `sloptrap detected blocking issues in your diff. Fix them now:\n${res.stderr}`,
                    });
                  } catch {
                    pendingFixSessions.delete(sessionId);
                  }
                } else {
                  pendingFixSessions.delete(sessionId);
                }
              } else if (
                type === "session.execution.failed" ||
                type === "session.execution.interrupted" ||
                type === "session.error"
              ) {
                pendingFixSessions.delete(sessionId);
              }
            } catch {
              // fail-open per event
            }
          }
        } catch {
          // aborted on unload / fail-open
        }
      })();
    }

    return () => {
      pendingFixSessions.clear();
      abort.abort();
    };
  },
};
"#;
