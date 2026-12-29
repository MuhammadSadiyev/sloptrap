use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::LazyLock;

use globset::{Glob, GlobSet, GlobSetBuilder};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::util::normalize_rel_path;

pub const DEFAULT_MAX_FILE_BYTES: usize = 524_288;
pub const DEFAULT_MAX_LINE_LEN: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleSeverity {
    Off,
    Warn,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NoSnapshotPolicy {
    #[default]
    WarnOnly,
    Strict,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub max_file_bytes: usize,
    pub max_line_len: usize,
    pub exclude: Vec<String>,
    pub protected_paths: Vec<String>,
    pub rules: BTreeMap<String, RuleSeverity>,
    pub allow_commented_empty_catch: bool,
    pub hook_no_snapshot: NoSnapshotPolicy,
    pub max_hook_blocks: u32,

    #[serde(skip)]
    exclude_set: Option<GlobSet>,
    #[serde(skip)]
    protected_set: Option<GlobSet>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            max_line_len: DEFAULT_MAX_LINE_LEN,
            exclude: Vec::new(),
            protected_paths: Vec::new(),
            rules: BTreeMap::new(),
            allow_commented_empty_catch: true,
            hook_no_snapshot: NoSnapshotPolicy::WarnOnly,
            max_hook_blocks: 2,
            exclude_set: None,
            protected_set: None,
        }
    }
}

impl Config {
    pub fn load(repo_root: Option<&Path>, explicit_path: Option<&Path>) -> Result<Self, String> {
        let mut cfg = if let Some(path) = explicit_path {
            let text = std::fs::read_to_string(path)
                .map_err(|e| format!("failed to read config '{}': {e}", path.display()))?;
            toml::from_str::<Config>(&text)
                .map_err(|e| format!("failed to parse config '{}': {e}", path.display()))?
        } else if let Some(root) = repo_root {
            let candidate = root.join("sloptrap.toml");
            if candidate.is_file() {
                let text = std::fs::read_to_string(&candidate)
                    .map_err(|e| format!("failed to read config '{}': {e}", candidate.display()))?;
                toml::from_str::<Config>(&text)
                    .map_err(|e| format!("failed to parse config '{}': {e}", candidate.display()))?
            } else {
                Config::default()
            }
        } else {
            Config::default()
        };
        cfg.compile()?;
        Ok(cfg)
    }

    pub fn from_toml_str(text: &str) -> Result<Self, String> {
        let mut cfg: Config =
            toml::from_str(text).map_err(|e| format!("failed to parse config: {e}"))?;
        cfg.compile()?;
        Ok(cfg)
    }

    pub fn compile(&mut self) -> Result<(), String> {
        self.exclude_set = Some(build_globset(&self.exclude, "exclude")?);
        self.protected_set = Some(build_globset(&self.protected_paths, "protected_paths")?);
        // Normalize rule override keys to uppercase.
        let normalized = self
            .rules
            .iter()
            .map(|(k, v)| (k.trim().to_ascii_uppercase(), *v))
            .collect();
        self.rules = normalized;
        Ok(())
    }

    pub fn is_excluded(&self, rel_path: &str) -> bool {
        let norm = normalize_rel_path(rel_path);
        self.exclude_set
            .as_ref()
            .is_some_and(|gs| gs.is_match(norm.as_str()))
    }

    pub fn is_protected(&self, rel_path: &str) -> bool {
        let norm = normalize_rel_path(rel_path);
        self.protected_set
            .as_ref()
            .is_some_and(|gs| gs.is_match(norm.as_str()))
    }

    pub fn rule_severity(&self, rule_id: &str, default: RuleSeverity) -> RuleSeverity {
        let key = rule_id.to_ascii_uppercase();
        self.rules.get(&key).copied().unwrap_or(default)
    }
}

fn build_globset(patterns: &[String], label: &str) -> Result<GlobSet, String> {
    let mut builder = GlobSetBuilder::new();
    for pat in patterns {
        let norm = normalize_rel_path(pat);
        let glob = Glob::new(&norm)
            .map_err(|e| format!("invalid glob pattern '{pat}' in {label}: {e}"))?;
        builder.add(glob);
    }
    builder
        .build()
        .map_err(|e| format!("failed to build globset for {label}: {e}"))
}

static IGNORE_FILE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)sloptrap-ignore-file\s*:\s*([a-z0-9_,\s]+)").unwrap());
static IGNORE_LINE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)sloptrap-ignore\s*:\s*([a-z0-9_,\s]+)").unwrap());

/// Parsed inline `sloptrap-ignore` and `sloptrap-ignore-file` directives.
#[derive(Debug, Default)]
pub struct InlineSuppressions {
    file_all: bool,
    file_rules: HashSet<String>,
    line_all: HashSet<usize>,
    line_rules: HashMap<usize, HashSet<String>>,
}

impl InlineSuppressions {
    pub fn parse(content: &str) -> Self {
        let mut sup = Self::default();
        for (idx, line) in content.lines().enumerate() {
            let line_no = idx + 1;
            if idx < 10
                && let Some(caps) = IGNORE_FILE_RE.captures(line)
            {
                for token in parse_rule_list(&caps[1]) {
                    if token == "ALL" {
                        sup.file_all = true;
                    } else {
                        sup.file_rules.insert(token);
                    }
                }
            }
            if let Some(caps) = IGNORE_LINE_RE.captures(line) {
                let tokens = parse_rule_list(&caps[1]);
                if tokens.is_empty() {
                    continue;
                }
                let comment_only = is_comment_only_line(line);
                for token in tokens {
                    if token == "ALL" {
                        sup.line_all.insert(line_no);
                        if comment_only {
                            sup.line_all.insert(line_no + 1);
                        }
                    } else {
                        sup.line_rules
                            .entry(line_no)
                            .or_default()
                            .insert(token.clone());
                        if comment_only {
                            sup.line_rules.entry(line_no + 1).or_default().insert(token);
                        }
                    }
                }
            }
        }
        sup
    }

    pub fn is_suppressed(&self, rule_id: &str, line: usize) -> bool {
        if self.file_all {
            return true;
        }
        let upper = rule_id.to_ascii_uppercase();
        if self.file_rules.contains(&upper) || self.line_all.contains(&line) {
            return true;
        }
        self.line_rules
            .get(&line)
            .is_some_and(|set| set.contains(&upper))
    }
}

fn parse_rule_list(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let token = part.split_whitespace().next().unwrap_or("").trim();
        if token.is_empty() {
            continue;
        }
        let upper = token.to_ascii_uppercase();
        if upper == "ALL" || (upper.starts_with("SL") && upper.len() >= 4) {
            out.push(upper);
        } else {
            break;
        }
    }
    out
}

fn is_comment_only_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("//")
        || trimmed.starts_with('#')
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
}
