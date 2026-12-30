use std::io::Read;
use std::process::ExitCode;
use std::time::Instant;

use clap::Parser;
use sloptrap::audit::{format_audit_human, format_audit_json, run_audit};
use sloptrap::cli::{
    AuditArgs, AuditOutputFormat, CheckArgs, Cli, Commands, HookArgs, InitArgs, OutputFormat,
};
use sloptrap::config::{Config, RuleSeverity};
use sloptrap::diff::{DiffError, DiffMode, collect_changes, find_repo_root};
use sloptrap::dup_index::DupIndex;
use sloptrap::hooks::install::{resolve_targets, run_init};
use sloptrap::hooks::run_hook;
use sloptrap::output::{count_severities, format_findings, format_rules};
use sloptrap::rules::{RULES, analyze_files_with_dup};

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Commands::Check(args) => run_check(args),
        Commands::Audit(args) => run_audit_cmd(args),
        Commands::Hook(args) => run_hook_cmd(args),
        Commands::Init(args) => run_init_cmd(args),
        Commands::Rules(args) => {
            print!("{}", format_rules(RULES, args.format));
            ExitCode::SUCCESS
        }
    }
}

fn run_check(args: CheckArgs) -> ExitCode {
    let started = Instant::now();
    let target_dir = args
        .path
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| ".".into()));

    let repo_root = find_repo_root(&target_dir);
    let config = match Config::load(repo_root.as_deref(), args.config.as_deref()) {
        Ok(c) => c,
        Err(msg) => {
            eprintln!("sloptrap: {msg}");
            return ExitCode::from(1);
        }
    };

    let mode = if args.all {
        DiffMode::All
    } else if args.staged {
        DiffMode::Staged
    } else if let Some(base_ref) = args.base {
        DiffMode::Base(base_ref)
    } else {
        DiffMode::WorkingTree
    };

    let changes = match collect_changes(&target_dir, &mode, &config) {
        Ok(files) => files,
        Err(DiffError::NotAGitRepo) => {
            if args.format == OutputFormat::Json {
                print!(
                    "{}",
                    format_findings(&[], OutputFormat::Json, 0, 0, args.strict)
                );
            } else {
                eprintln!(
                    "sloptrap: not a git repository (skipping diff check; use --all to scan files)"
                );
            }
            return ExitCode::SUCCESS;
        }
        Err(DiffError::GitFailed(err)) => {
            eprintln!("sloptrap: git error: {err}");
            return ExitCode::SUCCESS;
        }
    };

    let files_scanned = changes.len();
    let dup_enabled = !matches!(config.rules.get("SL040"), Some(RuleSeverity::Off));
    let dup_index = if dup_enabled && !changes.is_empty() {
        repo_root
            .as_deref()
            .map(|root| DupIndex::build_or_update(root, &config))
    } else {
        None
    };

    let findings = analyze_files_with_dup(&changes, &config, dup_index.as_ref());
    let elapsed_ms = started.elapsed().as_millis();
    let (errors, warnings) = count_severities(&findings);

    print!(
        "{}",
        format_findings(
            &findings,
            args.format,
            elapsed_ms,
            files_scanned,
            args.strict
        )
    );

    let should_fail = errors > 0 || (args.strict && warnings > 0);
    if should_fail {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn run_audit_cmd(args: AuditArgs) -> ExitCode {
    let target_dir = args
        .path
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| ".".into()));

    let repo_root = find_repo_root(&target_dir);
    let config = match Config::load(repo_root.as_deref(), args.config.as_deref()) {
        Ok(c) => c,
        Err(msg) => {
            eprintln!("sloptrap: {msg}");
            return ExitCode::from(1);
        }
    };

    match run_audit(&target_dir, args.commits, args.since.as_deref(), &config) {
        Ok(report) => {
            match args.format {
                AuditOutputFormat::Human => print!("{}", format_audit_human(&report)),
                AuditOutputFormat::Json => print!("{}", format_audit_json(&report)),
            }
            ExitCode::SUCCESS
        }
        Err(DiffError::NotAGitRepo) => {
            eprintln!("sloptrap: not a git repository (cannot run audit)");
            ExitCode::SUCCESS
        }
        Err(DiffError::GitFailed(err)) => {
            eprintln!("sloptrap: git error: {err}");
            ExitCode::SUCCESS
        }
    }
}

fn run_hook_cmd(args: HookArgs) -> ExitCode {
    let mut stdin_bytes = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut stdin_bytes);
    let out = run_hook(
        args.agent,
        args.event,
        &stdin_bytes,
        args.path.as_deref(),
        args.config.as_deref(),
        args.strict,
    );
    if !out.stdout.is_empty() {
        print!("{}", out.stdout);
    }
    if !out.stderr.is_empty() {
        eprint!("{}", out.stderr);
    }
    ExitCode::from(out.exit_code)
}

fn run_init_cmd(args: InitArgs) -> ExitCode {
    let target_dir = args
        .path
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| ".".into()));
    let repo_root = find_repo_root(&target_dir).unwrap_or(target_dir);

    let targets = match resolve_targets(&repo_root, &args.agents, args.remove) {
        Ok(t) => t,
        Err(msg) => {
            eprintln!("sloptrap: {msg}");
            return ExitCode::from(1);
        }
    };

    match run_init(&repo_root, &targets, args.team, args.remove) {
        Ok(summary) => {
            for line in summary.messages {
                println!("{line}");
            }
            for warn in summary.warnings {
                eprintln!("{warn}");
            }
            ExitCode::SUCCESS
        }
        Err(msg) => {
            eprintln!("sloptrap: {msg}");
            ExitCode::from(1)
        }
    }
}
