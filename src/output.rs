use serde::Serialize;

use crate::cli::OutputFormat;
use crate::rules::{Finding, RuleMeta, Severity};

const AGENT_MAX_FINDINGS: usize = 8;

#[derive(Debug, Serialize)]
pub struct Report<'a> {
    pub version: &'static str,
    pub elapsed_ms: u128,
    pub files_scanned: usize,
    pub errors: usize,
    pub warnings: usize,
    pub findings: &'a [Finding],
}

pub fn count_severities(findings: &[Finding]) -> (usize, usize) {
    let mut errors = 0usize;
    let mut warnings = 0usize;
    for f in findings {
        match f.severity {
            Severity::Error => errors += 1,
            Severity::Warn => warnings += 1,
        }
    }
    (errors, warnings)
}

pub fn format_findings(
    findings: &[Finding],
    format: OutputFormat,
    elapsed_ms: u128,
    files_scanned: usize,
    strict: bool,
) -> String {
    match format {
        OutputFormat::Human => format_human(findings, elapsed_ms, files_scanned),
        OutputFormat::Agent => format_agent(findings, strict),
        OutputFormat::Json => format_json(findings, elapsed_ms, files_scanned),
        OutputFormat::Github => format_github(findings),
    }
}

fn format_human(findings: &[Finding], elapsed_ms: u128, files_scanned: usize) -> String {
    let (errors, warnings) = count_severities(findings);
    let mut out = String::new();
    for f in findings {
        let label = match f.severity {
            Severity::Error => "error",
            Severity::Warn => "warn ",
        };
        out.push_str(&format!(
            "{label} [{id}] {path}:{line}  {ev}\n  fix: {act}\n",
            id = f.rule_id,
            path = f.path,
            line = f.line,
            ev = f.evidence,
            act = f.action,
        ));
    }
    if !findings.is_empty() {
        out.push('\n');
    }
    out.push_str(&format!(
        "sloptrap: {errors} error(s), {warnings} warning(s) across {files_scanned} file(s) in {elapsed_ms}ms (0 LLM tokens)\n"
    ));
    out
}

/// Compact agent feedback (~150-250 tokens max, capped at 8 blocking findings).
/// Only emits blocking findings (`error`, or also `warn` when `strict` is true).
/// Format: `path:line | rule_id | delta_evidence | exact_action`
fn format_agent(findings: &[Finding], strict: bool) -> String {
    let blocking: Vec<&Finding> = findings
        .iter()
        .filter(|f| strict || f.severity == Severity::Error)
        .collect();
    if blocking.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    let shown = blocking.len().min(AGENT_MAX_FINDINGS);
    for f in &blocking[..shown] {
        out.push_str(&format!(
            "{path}:{line} | {id} | {ev} | {act}\n",
            path = f.path,
            line = f.line,
            id = f.rule_id,
            ev = f.evidence,
            act = f.action,
        ));
    }
    if blocking.len() > AGENT_MAX_FINDINGS {
        let rem = blocking.len() - AGENT_MAX_FINDINGS;
        let noun = if strict { "finding" } else { "error" };
        out.push_str(&format!("... +{rem} more {noun}(s)\n"));
    }
    out
}

fn format_json(findings: &[Finding], elapsed_ms: u128, files_scanned: usize) -> String {
    let (errors, warnings) = count_severities(findings);
    let report = Report {
        version: env!("CARGO_PKG_VERSION"),
        elapsed_ms,
        files_scanned,
        errors,
        warnings,
        findings,
    };
    serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string()) + "\n"
}

fn format_github(findings: &[Finding]) -> String {
    let mut out = String::new();
    for f in findings {
        let level = match f.severity {
            Severity::Error => "error",
            Severity::Warn => "warning",
        };
        let msg = escape_github(&format!("{} — {}", f.evidence, f.action));
        let file = escape_github_prop(&f.path);
        out.push_str(&format!(
            "::{level} file={file},line={line},title={id} ({name})::{msg}\n",
            line = f.line,
            id = f.rule_id,
            name = f.rule_name,
        ));
    }
    out
}

fn escape_github(s: &str) -> String {
    s.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

fn escape_github_prop(s: &str) -> String {
    escape_github(s).replace(':', "%3A").replace(',', "%2C")
}

pub fn format_rules(rules: &[RuleMeta], format: OutputFormat) -> String {
    match format {
        OutputFormat::Json => {
            serde_json::to_string_pretty(rules).unwrap_or_else(|_| "[]".to_string()) + "\n"
        }
        _ => {
            let mut out = String::new();
            for r in rules {
                out.push_str(&format!(
                    "{:<6} {:<20} {:<6} {:<15} {}\n",
                    r.id, r.name, r.default_severity, r.languages, r.description
                ));
            }
            out
        }
    }
}
