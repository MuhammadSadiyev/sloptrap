pub mod install;
pub mod jsonc;

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::cli::{HookAgent, HookEvent, OutputFormat};
use crate::config::Config;
use crate::diff::find_repo_root;
use crate::output::format_findings;
use crate::state::{StopDecision, capture_start_snapshot, evaluate_stop_gate};
use crate::util::cache_dir;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookOutput {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: u8,
}

#[derive(Serialize)]
struct CodexBlock<'a> {
    decision: &'a str,
    reason: &'a str,
}

#[derive(Serialize)]
struct CursorBlock<'a> {
    followup_message: &'a str,
}

#[derive(Serialize)]
struct GeminiDeny<'a> {
    decision: &'a str,
    reason: &'a str,
}

fn allow_output(agent: HookAgent, stderr_note: Option<String>) -> HookOutput {
    let stdout = match agent {
        HookAgent::Claude | HookAgent::Codex | HookAgent::Opencode => String::new(),
        HookAgent::Cursor => "{}\n".to_string(),
        HookAgent::Gemini => "{\"decision\":\"allow\"}\n".to_string(),
    };
    HookOutput {
        stdout,
        stderr: stderr_note.map(|s| format!("{s}\n")).unwrap_or_default(),
        exit_code: 0,
    }
}

fn block_output(agent: HookAgent, reason: String) -> HookOutput {
    let trimmed = reason.trim_end_matches('\n');
    match agent {
        HookAgent::Claude | HookAgent::Opencode => HookOutput {
            stdout: String::new(),
            stderr: format!("{trimmed}\n"),
            exit_code: 2,
        },
        HookAgent::Codex => {
            // Strictly 2 fields (`decision`, `reason`) for Codex Stop hook deny_unknown_fields schema.
            let json = serde_json::to_string(&CodexBlock {
                decision: "block",
                reason: trimmed,
            })
            .unwrap_or_else(|_| "{\"decision\":\"block\",\"reason\":\"sloptrap\"}".to_string());
            HookOutput {
                stdout: format!("{json}\n"),
                stderr: String::new(),
                exit_code: 0,
            }
        }
        HookAgent::Cursor => {
            let json = serde_json::to_string(&CursorBlock {
                followup_message: trimmed,
            })
            .unwrap_or_else(|_| "{}".to_string());
            HookOutput {
                stdout: format!("{json}\n"),
                stderr: String::new(),
                exit_code: 0,
            }
        }
        HookAgent::Gemini => {
            let json = serde_json::to_string(&GeminiDeny {
                decision: "deny",
                reason: trimmed,
            })
            .unwrap_or_else(|_| "{\"decision\":\"allow\"}".to_string());
            HookOutput {
                stdout: format!("{json}\n"),
                stderr: String::new(),
                exit_code: 0,
            }
        }
    }
}

/// Executes a hook invocation against the real OS cache directory.
pub fn run_hook(
    agent: HookAgent,
    event: HookEvent,
    stdin_bytes: &[u8],
    dir_override: Option<&Path>,
    config_override: Option<&Path>,
    strict: bool,
) -> HookOutput {
    handle_hook_input(
        agent,
        event,
        stdin_bytes,
        dir_override,
        config_override,
        strict,
        &cache_dir(),
    )
}

/// Pure, testable hook runtime entrypoint guaranteeing strict protocol-exact fail-open behavior.
pub fn handle_hook_input(
    agent: HookAgent,
    event: HookEvent,
    stdin_bytes: &[u8],
    dir_override: Option<&Path>,
    config_override: Option<&Path>,
    strict: bool,
    cache_root: &Path,
) -> HookOutput {
    let payload: Value = if stdin_bytes.iter().all(|b| b.is_ascii_whitespace()) {
        return allow_output(
            agent,
            Some("sloptrap: empty hook stdin JSON (fail-open)".to_string()),
        );
    } else {
        match serde_json::from_slice(stdin_bytes) {
            Ok(v) => v,
            Err(e) => {
                return allow_output(
                    agent,
                    Some(format!(
                        "sloptrap: invalid hook stdin JSON: {e} (fail-open)"
                    )),
                );
            }
        }
    };

    let session_id = extract_session_id(&payload, agent);
    let cwd = extract_cwd(&payload, dir_override);
    let turn_id = payload
        .get("turn_id")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let cursor_loop_count = payload
        .get("loop_count")
        .and_then(|v| v.as_u64())
        .map(|n| n as u32);

    let Some(repo_root) = find_repo_root(&cwd) else {
        return allow_output(agent, None);
    };

    let config = match Config::load(Some(&repo_root), config_override) {
        Ok(c) => c,
        Err(msg) => {
            return allow_output(agent, Some(format!("sloptrap: {msg} (fail-open)")));
        }
    };

    match event {
        HookEvent::Start => {
            capture_start_snapshot(
                &repo_root,
                &session_id,
                turn_id,
                &config,
                strict,
                cache_root,
            );
            allow_output(agent, None)
        }
        HookEvent::Stop => match evaluate_stop_gate(
            &repo_root,
            &session_id,
            cursor_loop_count,
            &config,
            strict,
            cache_root,
        ) {
            StopDecision::Allow { stderr_note } => allow_output(agent, stderr_note),
            StopDecision::Block {
                findings,
                elapsed_ms,
            } => {
                let text = format_findings(&findings, OutputFormat::Agent, elapsed_ms, 0, strict);
                if text.trim().is_empty() {
                    allow_output(agent, None)
                } else {
                    block_output(agent, text)
                }
            }
        },
    }
}

fn extract_session_id(payload: &Value, agent: HookAgent) -> String {
    let key = if agent == HookAgent::Cursor {
        "conversation_id"
    } else {
        "session_id"
    };
    payload
        .get(key)
        .or_else(|| payload.get("session_id"))
        .or_else(|| payload.get("sessionID"))
        .or_else(|| payload.get("conversation_id"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("default")
        .to_string()
}

fn extract_cwd(payload: &Value, dir_override: Option<&Path>) -> PathBuf {
    if let Some(d) = dir_override {
        return d.to_path_buf();
    }
    if let Some(c) = payload.get("cwd").and_then(|v| v.as_str())
        && !c.is_empty()
    {
        return PathBuf::from(c);
    }
    if let Some(root) = payload
        .get("workspace_roots")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.first())
        .and_then(|v| v.as_str())
        && !root.is_empty()
    {
        return PathBuf::from(root);
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}
