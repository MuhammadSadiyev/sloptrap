use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(
    name = "sloptrap",
    version,
    about = "Stop AI coding agents from hiding errors, deleting test assertions, or adding @ts-ignore."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Check git diff (or all files) for AI coding slop.
    Check(CheckArgs),
    /// Audit recent git commits for historical AI coding slop.
    Audit(AuditArgs),
    /// Run as a coding-agent lifecycle hook (reads JSON from stdin).
    Hook(HookArgs),
    /// Install or remove sloptrap hooks for coding agents and git pre-commit.
    Init(InitArgs),
    /// List all enabled rules and their default severities.
    Rules(RulesArgs),
}

#[derive(Debug, clap::Args)]
pub struct CheckArgs {
    /// Check only staged changes (HEAD vs index).
    #[arg(long, conflicts_with_all = ["base", "all"])]
    pub staged: bool,

    /// Compare working tree against a base git ref (e.g. main, origin/main).
    #[arg(long, value_name = "REF", conflicts_with_all = ["staged", "all"])]
    pub base: Option<String>,

    /// Scan all supported files instead of only git diff.
    #[arg(long, conflicts_with_all = ["staged", "base"])]
    pub all: bool,

    /// Output format.
    #[arg(long, value_enum, default_value_t = OutputFormat::Human)]
    pub format: OutputFormat,

    /// Fail (exit 1) on warnings as well as errors.
    #[arg(long)]
    pub strict: bool,

    /// Explicit path to sloptrap.toml config file.
    #[arg(long, value_name = "PATH")]
    pub config: Option<PathBuf>,

    /// Directory or repository path to scan (defaults to current directory).
    #[arg(long, value_name = "DIR")]
    pub path: Option<PathBuf>,
}

#[derive(Debug, clap::Args)]
pub struct AuditArgs {
    /// Number of recent non-merge commits to audit.
    #[arg(short = 'n', long, default_value_t = 30)]
    pub commits: usize,

    /// Limit audit to commits since a git ref (e.g. main, v0.1.0) or date (e.g. 2026-01-01).
    #[arg(long, value_name = "REF_OR_DATE")]
    pub since: Option<String>,

    /// Output format (human or json).
    #[arg(long, value_enum, default_value_t = AuditOutputFormat::Human)]
    pub format: AuditOutputFormat,

    /// Explicit path to sloptrap.toml config file.
    #[arg(long, value_name = "PATH")]
    pub config: Option<PathBuf>,

    /// Directory or repository path to audit (defaults to current directory).
    #[arg(long, value_name = "DIR")]
    pub path: Option<PathBuf>,
}

#[derive(Debug, clap::Args)]
pub struct HookArgs {
    /// Target coding agent protocol.
    #[arg(value_enum)]
    pub agent: HookAgent,

    /// Lifecycle event (`start` captures WIP snapshot, `stop` enforces blocking rules).
    #[arg(long, value_enum, default_value_t = HookEvent::Stop)]
    pub event: HookEvent,

    /// Block on warnings as well as errors.
    #[arg(long)]
    pub strict: bool,

    /// Explicit path to sloptrap.toml config file.
    #[arg(long, value_name = "PATH")]
    pub config: Option<PathBuf>,

    /// Override repository directory (otherwise read from hook stdin JSON).
    #[arg(long, value_name = "DIR")]
    pub path: Option<PathBuf>,
}

#[derive(Debug, clap::Args)]
pub struct InitArgs {
    /// Agents to configure: `auto` (default), `all`, or comma-separated list (claude,codex,cursor,gemini,opencode,git).
    #[arg(long, default_value = "auto")]
    pub agents: String,

    /// Write Claude Code hooks to shared `.claude/settings.json` instead of `.claude/settings.local.json`.
    #[arg(long)]
    pub team: bool,

    /// Remove only entries installed by sloptrap (leaves user settings and other hooks intact).
    #[arg(long)]
    pub remove: bool,

    /// Repository path (defaults to current directory).
    #[arg(long, value_name = "DIR")]
    pub path: Option<PathBuf>,
}

#[derive(Debug, clap::Args)]
pub struct RulesArgs {
    /// Output format (human or json).
    #[arg(long, value_enum, default_value_t = OutputFormat::Human)]
    pub format: OutputFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HookAgent {
    Claude,
    Codex,
    Cursor,
    Gemini,
    Opencode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HookEvent {
    Start,
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    Human,
    Agent,
    Json,
    Github,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum AuditOutputFormat {
    Human,
    Json,
}
