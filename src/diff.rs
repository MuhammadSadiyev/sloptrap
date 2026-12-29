use std::collections::{BTreeSet, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ignore::WalkBuilder;

use crate::config::Config;
use crate::lang::{Lang, is_test_file};
use crate::util::{is_binary_bytes, normalize_newlines, normalize_rel_path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
}

#[derive(Debug, Clone)]
pub struct ChangedFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: ChangeStatus,
    pub added_lines: BTreeSet<usize>,
    pub deleted_lines: BTreeSet<usize>,
    pub pre_content: Option<String>,
    pub post_content: Option<String>,
    pub binary_in_git: bool,
    pub oversized: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffMode {
    WorkingTree,
    Staged,
    Base(String),
    All,
}

#[derive(Debug)]
pub enum DiffError {
    NotAGitRepo,
    GitFailed(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedDiffFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: Option<ChangeStatus>,
    pub added_lines: BTreeSet<usize>,
    pub deleted_lines: BTreeSet<usize>,
    pub binary: bool,
}

/// Finds the git repository root for `start` in pure Rust (no subprocess).
/// Supports standard `.git/` directories as well as worktree/submodule `.git` files (`gitdir: ...`).
pub fn find_repo_root(start: &Path) -> Option<PathBuf> {
    let mut cur = if start.is_file() {
        start.parent()?
    } else {
        start
    };
    loop {
        let marker = cur.join(".git");
        if marker.is_dir() {
            return Some(cur.to_path_buf());
        }
        if marker.is_file()
            && let Ok(content) = std::fs::read_to_string(&marker)
            && content.trim_start().starts_with("gitdir:")
        {
            return Some(cur.to_path_buf());
        }
        cur = cur.parent()?;
    }
}

/// Returns true if HEAD resolves to a commit (false on unborn repos with 0 commits).
fn has_head_commit(repo_root: &Path) -> bool {
    Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", "HEAD"])
        .current_dir(repo_root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn is_unborn_head_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("unknown revision")
        || lower.contains("bad revision")
        || lower.contains("ambiguous argument 'head'")
        || lower.contains("needed a single revision")
}

/// Parses `git status --porcelain=v1 -z -uall` output into `(has_tracked_changes, untracked_paths)`.
fn parse_porcelain_status_z(bytes: &[u8]) -> (bool, Vec<String>) {
    let mut has_tracked = false;
    let mut untracked = Vec::new();
    let tokens: Vec<&[u8]> = bytes.split(|&b| b == 0).collect();
    let mut i = 0;
    while i < tokens.len() {
        let tok = tokens[i];
        i += 1;
        if tok.len() < 4 {
            continue;
        }
        let x = tok[0];
        let y = tok[1];
        if x == b'?' && y == b'?' {
            let rel = normalize_rel_path(&String::from_utf8_lossy(&tok[3..]));
            if !rel.is_empty() {
                untracked.push(rel);
            }
        } else if x != b'!' {
            has_tracked = true;
            // Rename/copy entries carry an extra NUL-terminated old path token.
            if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') {
                i += 1;
            }
        }
    }
    (has_tracked, untracked)
}

/// Resolves the actual `.git` directory for `repo_root` (handles worktree `.git` files).
pub fn resolve_git_dir(repo_root: &Path) -> Option<PathBuf> {
    let marker = repo_root.join(".git");
    if marker.is_dir() {
        return Some(marker);
    }
    if marker.is_file() {
        let content = std::fs::read_to_string(&marker).ok()?;
        let rest = content.trim().strip_prefix("gitdir:")?.trim();
        let p = PathBuf::from(rest);
        if p.is_absolute() {
            return Some(p);
        }
        return Some(repo_root.join(p));
    }
    None
}

/// Reads the current HEAD commit OID in pure Rust (handles symbolic refs, worktrees, packed-refs).
/// Returns `None` on unborn repositories.
pub fn read_head_oid(repo_root: &Path) -> Option<String> {
    let git_dir = resolve_git_dir(repo_root)?;
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let trimmed = head.trim();
    if let Some(ref_name) = trimmed.strip_prefix("ref:") {
        let ref_rel = ref_name.trim();
        let ref_path = git_dir.join(ref_rel);
        if let Ok(oid) = std::fs::read_to_string(&ref_path) {
            let o = oid.trim();
            if !o.is_empty() {
                return Some(o.to_string());
            }
        }
        // Check commondir for worktrees & packed-refs.
        let common_dir = std::fs::read_to_string(git_dir.join("commondir"))
            .ok()
            .map(|s| {
                let p = PathBuf::from(s.trim());
                if p.is_absolute() { p } else { git_dir.join(p) }
            })
            .unwrap_or_else(|| git_dir.clone());
        let common_ref = common_dir.join(ref_rel);
        if let Ok(oid) = std::fs::read_to_string(&common_ref) {
            let o = oid.trim();
            if !o.is_empty() {
                return Some(o.to_string());
            }
        }
        if let Ok(packed) = std::fs::read_to_string(common_dir.join("packed-refs")) {
            for line in packed.lines() {
                if line.starts_with('#') || line.starts_with('^') {
                    continue;
                }
                if let Some((oid, name)) = line.split_once(' ')
                    && name.trim() == ref_rel
                {
                    return Some(oid.trim().to_string());
                }
            }
        }
        return None;
    }
    if trimmed.len() >= 40 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(trimmed.to_string());
    }
    // Fallback to git only for unrecognized/reftable HEAD formats (not normal unborn symbolic refs).
    let out = Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", "HEAD"])
        .current_dir(repo_root)
        .output()
        .ok()?;
    if out.status.success() {
        let oid = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !oid.is_empty() {
            return Some(oid);
        }
    }
    None
}

pub fn read_porcelain_status(repo_root: &Path) -> Result<(bool, Vec<String>), DiffError> {
    let out = Command::new("git")
        .args([
            "-c",
            "core.quotepath=false",
            "status",
            "--porcelain=v1",
            "-z",
            "-uall",
        ])
        .current_dir(repo_root)
        .output()
        .map_err(|e| DiffError::GitFailed(format!("failed to run git status: {e}")))?;
    if !out.status.success() {
        return Err(DiffError::GitFailed(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    Ok(parse_porcelain_status_z(&out.stdout))
}

/// Reads multiple git objects in a single `git cat-file --batch` subprocess.
/// Uses a scoped writer thread so large batches cannot deadlock on Windows pipe buffers.
pub fn batch_read_blobs(
    repo_root: &Path,
    specs: &[String],
) -> Result<HashMap<String, Vec<u8>>, DiffError> {
    if specs.is_empty() {
        return Ok(HashMap::new());
    }

    let mut child = Command::new("git")
        .args(["-c", "core.quotepath=false", "cat-file", "--batch"])
        .current_dir(repo_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| DiffError::GitFailed(format!("failed to spawn git cat-file: {e}")))?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| DiffError::GitFailed("failed to open git cat-file stdin".into()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| DiffError::GitFailed("failed to open git cat-file stdout".into()))?;

    let mut results = HashMap::with_capacity(specs.len());

    let read_result = std::thread::scope(|s| -> Result<(), DiffError> {
        let writer = s.spawn(move || {
            for spec in specs {
                if writeln!(stdin, "{spec}").is_err() {
                    break;
                }
            }
            let _ = stdin.flush();
        });

        let mut reader = BufReader::new(stdout);
        let mut header = String::new();
        for spec in specs {
            header.clear();
            let n = reader
                .read_line(&mut header)
                .map_err(|e| DiffError::GitFailed(format!("cat-file header read failed: {e}")))?;
            if n == 0 {
                break;
            }
            let line = header.trim_end_matches(&['\r', '\n'][..]);
            if line.ends_with(" missing") || line.ends_with(" ambiguous") {
                continue;
            }
            let mut parts = line.split_whitespace();
            let _oid = parts.next();
            let obj_type = parts.next();
            let size_str = parts.next();
            if let (Some(kind), Some(sz_s)) = (obj_type, size_str)
                && let Ok(size) = sz_s.parse::<usize>()
            {
                let mut buf = vec![0u8; size];
                reader.read_exact(&mut buf).map_err(|e| {
                    DiffError::GitFailed(format!("cat-file payload read failed: {e}"))
                })?;
                // Consume trailing LF delimiter after payload.
                let mut nl = [0u8; 1];
                let _ = reader.read_exact(&mut nl);
                if kind == "blob" {
                    results.insert(spec.clone(), buf);
                }
            }
        }

        let _ = writer.join();
        Ok(())
    });

    let _ = child.wait();
    read_result?;
    Ok(results)
}

/// Collects changed files for the requested diff mode.
pub fn collect_changes(
    dir: &Path,
    mode: &DiffMode,
    config: &Config,
) -> Result<Vec<ChangedFile>, DiffError> {
    if matches!(mode, DiffMode::All) {
        let root = find_repo_root(dir).unwrap_or_else(|| dir.to_path_buf());
        return Ok(collect_all_files(&root, config));
    }

    let repo_root = find_repo_root(dir).ok_or(DiffError::NotAGitRepo)?;

    match mode {
        DiffMode::WorkingTree => collect_working_tree_selective(&repo_root, config, false),
        DiffMode::Staged => {
            if !has_head_commit(&repo_root) {
                collect_unborn_staged(&repo_root, config)
            } else {
                collect_staged_with_head(&repo_root, config)
            }
        }
        DiffMode::Base(base_ref) => collect_against_base(&repo_root, base_ref, config),
        DiffMode::All => unreachable!(),
    }
}

/// Collects working tree changes vs HEAD.
/// When `only_test_and_rust_preimage` is true (non-strict blocking-only Stop hooks where `SL043`
/// is disabled), only fetches `HEAD:<old>` blobs for test files and Rust files (`SL013`),
/// skipping `git cat-file --batch` completely when none are modified.
pub fn collect_working_tree_selective(
    repo_root: &Path,
    config: &Config,
    only_test_and_rust_preimage: bool,
) -> Result<Vec<ChangedFile>, DiffError> {
    let (has_tracked, untracked) = read_porcelain_status(repo_root)?;
    if !has_tracked && untracked.is_empty() {
        return Ok(Vec::new());
    }

    if !has_tracked {
        let mut out = Vec::with_capacity(untracked.len());
        for rel in untracked {
            let (post_content, binary_disk, oversized) =
                read_disk_file(&repo_root.join(&rel), config.max_file_bytes);
            let added_lines = post_content
                .as_deref()
                .map(all_line_numbers)
                .unwrap_or_default();
            out.push(ChangedFile {
                path: rel,
                old_path: None,
                status: ChangeStatus::Added,
                added_lines,
                deleted_lines: BTreeSet::new(),
                pre_content: None,
                post_content,
                binary_in_git: binary_disk,
                oversized,
            });
        }
        return Ok(out);
    }

    let diff_text = match run_git_diff(repo_root, &["HEAD"]) {
        Ok(text) => text,
        Err(DiffError::GitFailed(ref msg)) if is_unborn_head_error(msg) => {
            return collect_unborn_working_tree(repo_root, config);
        }
        Err(e) => return Err(e),
    };
    let parsed = parse_unified_diff(&diff_text);

    let mut pre_specs = Vec::new();
    let mut pre_spec_by_idx: Vec<Option<String>> = Vec::with_capacity(parsed.len());
    for pf in &parsed {
        let status = pf.status.unwrap_or(ChangeStatus::Modified);
        let needs_preimage = if only_test_and_rust_preimage {
            Lang::from_path(&pf.path)
                .is_some_and(|lang| is_test_file(&pf.path, lang) || lang == Lang::Rust)
        } else {
            true
        };
        if matches!(status, ChangeStatus::Added) || pf.binary || !needs_preimage {
            pre_spec_by_idx.push(None);
        } else {
            let old = pf.old_path.as_deref().unwrap_or(pf.path.as_str());
            let spec = format!("HEAD:{old}");
            pre_specs.push(spec.clone());
            pre_spec_by_idx.push(Some(spec));
        }
    }
    let mut blobs = if pre_specs.is_empty() {
        HashMap::new()
    } else {
        batch_read_blobs(repo_root, &pre_specs)?
    };

    let mut out = Vec::with_capacity(parsed.len() + untracked.len());
    let mut seen = BTreeSet::new();

    for (idx, pf) in parsed.into_iter().enumerate() {
        let status = pf.status.unwrap_or(ChangeStatus::Modified);
        seen.insert(pf.path.clone());

        let pre_content = pre_spec_by_idx[idx]
            .as_ref()
            .and_then(|spec| blobs.remove(spec))
            .and_then(|bytes| bytes_to_text_if_scannable(&bytes, config.max_file_bytes).ok());

        let (post_content, binary_disk, oversized) = if matches!(status, ChangeStatus::Deleted) {
            (None, false, false)
        } else {
            read_disk_file(&repo_root.join(&pf.path), config.max_file_bytes)
        };

        out.push(ChangedFile {
            path: pf.path,
            old_path: pf.old_path,
            status,
            added_lines: pf.added_lines,
            deleted_lines: pf.deleted_lines,
            pre_content,
            post_content,
            binary_in_git: pf.binary || binary_disk,
            oversized,
        });
    }

    for rel in untracked {
        if seen.contains(&rel) {
            continue;
        }
        let (post_content, binary_disk, oversized) =
            read_disk_file(&repo_root.join(&rel), config.max_file_bytes);
        let added_lines = post_content
            .as_deref()
            .map(all_line_numbers)
            .unwrap_or_default();
        out.push(ChangedFile {
            path: rel,
            old_path: None,
            status: ChangeStatus::Added,
            added_lines,
            deleted_lines: BTreeSet::new(),
            pre_content: None,
            post_content,
            binary_in_git: binary_disk,
            oversized,
        });
    }

    Ok(out)
}

fn collect_staged_with_head(
    repo_root: &Path,
    config: &Config,
) -> Result<Vec<ChangedFile>, DiffError> {
    let diff_text = run_git_diff(repo_root, &["--cached"])?;
    let parsed = parse_unified_diff(&diff_text);

    let mut specs = Vec::new();
    let mut pre_spec_by_idx: Vec<Option<String>> = Vec::with_capacity(parsed.len());
    let mut post_spec_by_idx: Vec<Option<String>> = Vec::with_capacity(parsed.len());

    for pf in &parsed {
        let status = pf.status.unwrap_or(ChangeStatus::Modified);
        if matches!(status, ChangeStatus::Added) || pf.binary {
            pre_spec_by_idx.push(None);
        } else {
            let old = pf.old_path.as_deref().unwrap_or(pf.path.as_str());
            let spec = format!("HEAD:{old}");
            specs.push(spec.clone());
            pre_spec_by_idx.push(Some(spec));
        }
        if matches!(status, ChangeStatus::Deleted) || pf.binary {
            post_spec_by_idx.push(None);
        } else {
            let spec = format!(":{}", pf.path);
            specs.push(spec.clone());
            post_spec_by_idx.push(Some(spec));
        }
    }

    // Fetch BOTH pre-image and index post-image blobs in a SINGLE cat-file --batch call.
    let mut blobs = batch_read_blobs(repo_root, &specs)?;

    let mut out = Vec::with_capacity(parsed.len());
    for (idx, pf) in parsed.into_iter().enumerate() {
        let status = pf.status.unwrap_or(ChangeStatus::Modified);
        let pre_content = pre_spec_by_idx[idx]
            .as_ref()
            .and_then(|s| blobs.remove(s))
            .and_then(|bytes| bytes_to_text_if_scannable(&bytes, config.max_file_bytes).ok());

        let (post_content, binary_blob, oversized) =
            match post_spec_by_idx[idx].as_ref().and_then(|s| blobs.remove(s)) {
                Some(bytes) => match bytes_to_text_if_scannable(&bytes, config.max_file_bytes) {
                    Ok(text) => (Some(text), false, false),
                    Err(SkipReason::Binary) => (None, true, false),
                    Err(SkipReason::Oversized) => (None, false, true),
                },
                None => (None, false, false),
            };

        out.push(ChangedFile {
            path: pf.path,
            old_path: pf.old_path,
            status,
            added_lines: pf.added_lines,
            deleted_lines: pf.deleted_lines,
            pre_content,
            post_content,
            binary_in_git: pf.binary || binary_blob,
            oversized,
        });
    }

    Ok(out)
}

/// Collects all tracked changes between `base_oid` and the current working tree, plus untracked files.
/// Used when an agent commits mid-turn so committed slop is still caught against the turn-start snapshot.
pub fn collect_since_base_and_untracked(
    repo_root: &Path,
    base_oid: &str,
    config: &Config,
) -> Result<Vec<ChangedFile>, DiffError> {
    let mut files = collect_against_base(repo_root, base_oid, config)?;
    let (_, untracked) = read_porcelain_status(repo_root)?;
    let mut seen: BTreeSet<String> = files.iter().map(|f| f.path.clone()).collect();

    for rel in untracked {
        if !seen.insert(rel.clone()) {
            continue;
        }
        let (post_content, binary_disk, oversized) =
            read_disk_file(&repo_root.join(&rel), config.max_file_bytes);
        let added_lines = post_content
            .as_deref()
            .map(all_line_numbers)
            .unwrap_or_default();
        files.push(ChangedFile {
            path: rel,
            old_path: None,
            status: ChangeStatus::Added,
            added_lines,
            deleted_lines: BTreeSet::new(),
            pre_content: None,
            post_content,
            binary_in_git: binary_disk,
            oversized,
        });
    }
    Ok(files)
}

fn collect_against_base(
    repo_root: &Path,
    base_ref: &str,
    config: &Config,
) -> Result<Vec<ChangedFile>, DiffError> {
    let diff_text = run_git_diff(repo_root, &[base_ref])?;
    let parsed = parse_unified_diff(&diff_text);

    let mut pre_specs = Vec::new();
    let mut pre_spec_by_idx: Vec<Option<String>> = Vec::with_capacity(parsed.len());
    for pf in &parsed {
        let status = pf.status.unwrap_or(ChangeStatus::Modified);
        if matches!(status, ChangeStatus::Added) || pf.binary {
            pre_spec_by_idx.push(None);
        } else {
            let old = pf.old_path.as_deref().unwrap_or(pf.path.as_str());
            let spec = format!("{base_ref}:{old}");
            pre_specs.push(spec.clone());
            pre_spec_by_idx.push(Some(spec));
        }
    }
    let mut blobs = batch_read_blobs(repo_root, &pre_specs)?;

    let mut out = Vec::with_capacity(parsed.len());
    for (idx, pf) in parsed.into_iter().enumerate() {
        let status = pf.status.unwrap_or(ChangeStatus::Modified);
        let pre_content = pre_spec_by_idx[idx]
            .as_ref()
            .and_then(|spec| blobs.remove(spec))
            .and_then(|bytes| bytes_to_text_if_scannable(&bytes, config.max_file_bytes).ok());

        let (post_content, binary_disk, oversized) = if matches!(status, ChangeStatus::Deleted) {
            (None, false, false)
        } else {
            read_disk_file(&repo_root.join(&pf.path), config.max_file_bytes)
        };

        out.push(ChangedFile {
            path: pf.path,
            old_path: pf.old_path,
            status,
            added_lines: pf.added_lines,
            deleted_lines: pf.deleted_lines,
            pre_content,
            post_content,
            binary_in_git: pf.binary || binary_disk,
            oversized,
        });
    }

    Ok(out)
}

fn collect_unborn_working_tree(
    repo_root: &Path,
    config: &Config,
) -> Result<Vec<ChangedFile>, DiffError> {
    let mut paths = BTreeSet::new();
    for p in list_staged_files(repo_root)? {
        paths.insert(p);
    }
    for p in list_untracked_files(repo_root)? {
        paths.insert(p);
    }

    let mut out = Vec::with_capacity(paths.len());
    for rel in paths {
        let (post_content, binary_disk, oversized) =
            read_disk_file(&repo_root.join(&rel), config.max_file_bytes);
        let added_lines = post_content
            .as_deref()
            .map(all_line_numbers)
            .unwrap_or_default();
        out.push(ChangedFile {
            path: rel,
            old_path: None,
            status: ChangeStatus::Added,
            added_lines,
            deleted_lines: BTreeSet::new(),
            pre_content: None,
            post_content,
            binary_in_git: binary_disk,
            oversized,
        });
    }
    Ok(out)
}

fn collect_unborn_staged(repo_root: &Path, config: &Config) -> Result<Vec<ChangedFile>, DiffError> {
    let paths = list_staged_files(repo_root)?;
    let specs: Vec<String> = paths.iter().map(|p| format!(":{p}")).collect();
    let mut blobs = batch_read_blobs(repo_root, &specs)?;

    let mut out = Vec::with_capacity(paths.len());
    for (rel, spec) in paths.into_iter().zip(specs) {
        let (post_content, binary_blob, oversized) = match blobs.remove(&spec) {
            Some(bytes) => match bytes_to_text_if_scannable(&bytes, config.max_file_bytes) {
                Ok(text) => (Some(text), false, false),
                Err(SkipReason::Binary) => (None, true, false),
                Err(SkipReason::Oversized) => (None, false, true),
            },
            None => (None, false, false),
        };
        let added_lines = post_content
            .as_deref()
            .map(all_line_numbers)
            .unwrap_or_default();
        out.push(ChangedFile {
            path: rel,
            old_path: None,
            status: ChangeStatus::Added,
            added_lines,
            deleted_lines: BTreeSet::new(),
            pre_content: None,
            post_content,
            binary_in_git: binary_blob,
            oversized,
        });
    }
    Ok(out)
}

fn collect_all_files(root: &Path, config: &Config) -> Vec<ChangedFile> {
    let mut out = Vec::new();
    let walker = WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_exclude(true)
        .filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy();
            !matches!(
                name.as_ref(),
                ".git" | "node_modules" | "target" | "dist" | "build" | "__pycache__" | ".venv"
            )
        })
        .build();

    for entry in walker.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel_norm = normalize_rel_path(&rel.to_string_lossy());
        if Lang::from_path(&rel_norm).is_none() || config.is_excluded(&rel_norm) {
            continue;
        }
        let (post_content, binary_disk, oversized) = read_disk_file(path, config.max_file_bytes);
        let added_lines = post_content
            .as_deref()
            .map(all_line_numbers)
            .unwrap_or_default();
        out.push(ChangedFile {
            path: rel_norm,
            old_path: None,
            status: ChangeStatus::Added,
            added_lines,
            deleted_lines: BTreeSet::new(),
            pre_content: None,
            post_content,
            binary_in_git: binary_disk,
            oversized,
        });
    }
    out
}

fn run_git_diff(repo_root: &Path, extra_args: &[&str]) -> Result<String, DiffError> {
    let mut args = vec![
        "-c",
        "core.quotepath=false",
        "diff",
        "--unified=0",
        "--no-color",
        "--no-ext-diff",
        "--find-renames",
    ];
    args.extend_from_slice(extra_args);

    let out = Command::new("git")
        .args(&args)
        .current_dir(repo_root)
        .output()
        .map_err(|e| DiffError::GitFailed(format!("failed to run git diff: {e}")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(DiffError::GitFailed(stderr));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn list_untracked_files(repo_root: &Path) -> Result<Vec<String>, DiffError> {
    let out = Command::new("git")
        .args([
            "-c",
            "core.quotepath=false",
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
        ])
        .current_dir(repo_root)
        .output()
        .map_err(|e| DiffError::GitFailed(format!("failed to list untracked files: {e}")))?;
    if !out.status.success() {
        return Err(DiffError::GitFailed(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    Ok(parse_nul_list(&out.stdout))
}

fn list_staged_files(repo_root: &Path) -> Result<Vec<String>, DiffError> {
    let out = Command::new("git")
        .args([
            "-c",
            "core.quotepath=false",
            "diff",
            "--cached",
            "--name-only",
            "--diff-filter=ACMR",
            "-z",
        ])
        .current_dir(repo_root)
        .output()
        .map_err(|e| DiffError::GitFailed(format!("failed to list staged files: {e}")))?;
    if !out.status.success() {
        return Err(DiffError::GitFailed(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    Ok(parse_nul_list(&out.stdout))
}

fn parse_nul_list(bytes: &[u8]) -> Vec<String> {
    bytes
        .split(|&b| b == 0)
        .filter(|slice| !slice.is_empty())
        .map(|slice| normalize_rel_path(&String::from_utf8_lossy(slice)))
        .collect()
}

enum SkipReason {
    Binary,
    Oversized,
}

fn bytes_to_text_if_scannable(bytes: &[u8], max_bytes: usize) -> Result<String, SkipReason> {
    if bytes.len() > max_bytes {
        return Err(SkipReason::Oversized);
    }
    if is_binary_bytes(bytes) {
        return Err(SkipReason::Binary);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| SkipReason::Binary)?;
    Ok(normalize_newlines(text))
}

fn read_disk_file(path: &Path, max_bytes: usize) -> (Option<String>, bool, bool) {
    let Ok(meta) = std::fs::metadata(path) else {
        return (None, false, false);
    };
    if !meta.is_file() {
        return (None, false, false);
    }
    if meta.len() > max_bytes as u64 {
        return (None, false, true);
    }
    let Ok(bytes) = std::fs::read(path) else {
        return (None, false, false);
    };
    match bytes_to_text_if_scannable(&bytes, max_bytes) {
        Ok(text) => (Some(text), false, false),
        Err(SkipReason::Binary) => (None, true, false),
        Err(SkipReason::Oversized) => (None, false, true),
    }
}

fn all_line_numbers(content: &str) -> BTreeSet<usize> {
    let count = content.lines().count();
    (1..=count).collect()
}

/// Parses `git diff --unified=0` output into structured file hunks.
pub fn parse_unified_diff(diff_text: &str) -> Vec<ParsedDiffFile> {
    let mut files = Vec::new();
    let mut current: Option<ParsedDiffFile> = None;
    let mut old_line: usize = 0;
    let mut new_line: usize = 0;
    let mut in_hunk = false;

    for raw_line in diff_text.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(file) = current.take() {
                files.push(file);
            }
            let (old_p, new_p) = parse_diff_git_header(rest);
            let mut pf = ParsedDiffFile {
                path: normalize_rel_path(&new_p),
                ..Default::default()
            };
            if old_p != new_p {
                pf.old_path = Some(normalize_rel_path(&old_p));
            }
            current = Some(pf);
            in_hunk = false;
            continue;
        }

        let Some(pf) = current.as_mut() else {
            continue;
        };

        if !in_hunk {
            if let Some(from) = line.strip_prefix("rename from ") {
                pf.old_path = Some(normalize_rel_path(&unquote_git_path(from)));
                pf.status = Some(ChangeStatus::Renamed);
            } else if let Some(to) = line.strip_prefix("rename to ") {
                pf.path = normalize_rel_path(&unquote_git_path(to));
                pf.status = Some(ChangeStatus::Renamed);
            } else if line.starts_with("new file mode ") {
                pf.status = Some(ChangeStatus::Added);
            } else if line.starts_with("deleted file mode ") {
                pf.status = Some(ChangeStatus::Deleted);
            } else if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
                pf.binary = true;
            } else if let Some(old_spec) = line.strip_prefix("--- ") {
                let s = old_spec.trim();
                if s != "/dev/null" {
                    let stripped = strip_ab_prefix(&unquote_git_path(s));
                    if stripped != pf.path {
                        pf.old_path = Some(normalize_rel_path(&stripped));
                    }
                }
            } else if let Some(new_spec) = line.strip_prefix("+++ ") {
                let s = new_spec.trim();
                if s != "/dev/null" {
                    let stripped = strip_ab_prefix(&unquote_git_path(s));
                    pf.path = normalize_rel_path(&stripped);
                }
            } else if let Some((o_start, n_start)) = parse_hunk_header(line) {
                old_line = o_start;
                new_line = n_start;
                in_hunk = true;
            }
            continue;
        }

        if let Some((o_start, n_start)) = parse_hunk_header(line) {
            old_line = o_start;
            new_line = n_start;
        } else if line.starts_with('+') && !line.starts_with("+++ ") {
            pf.added_lines.insert(new_line);
            new_line += 1;
        } else if line.starts_with('-') && !line.starts_with("--- ") {
            pf.deleted_lines.insert(old_line);
            old_line += 1;
        } else if line.starts_with(' ') {
            old_line += 1;
            new_line += 1;
        }
    }

    if let Some(file) = current {
        files.push(file);
    }
    files
}

fn parse_hunk_header(line: &str) -> Option<(usize, usize)> {
    let rest = line.strip_prefix("@@ ")?;
    let end = rest.find(" @@")?;
    let coords = &rest[..end];
    let mut parts = coords.split_whitespace();
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    let old_start = old_part.split(',').next()?.parse::<usize>().ok()?;
    let new_start = new_part.split(',').next()?.parse::<usize>().ok()?;
    Some((old_start, new_start))
}

fn parse_diff_git_header(rest: &str) -> (String, String) {
    if let Some((left, right)) = split_two_git_paths(rest) {
        return (strip_ab_prefix(&left), strip_ab_prefix(&right));
    }
    (String::new(), String::new())
}

fn split_two_git_paths(s: &str) -> Option<(String, String)> {
    let bytes = s.as_bytes();
    let mut i = 0;
    let first = if bytes.first() == Some(&b'"') {
        let (p, next) = read_quoted(s, i)?;
        i = next;
        p
    } else {
        let end = s.find(" b/")?;
        i = end;
        s[..end].to_string()
    };
    while i < bytes.len() && bytes[i] == b' ' {
        i += 1;
    }
    let second = if bytes.get(i) == Some(&b'"') {
        let (p, _) = read_quoted(s, i)?;
        p
    } else {
        s[i..].to_string()
    };
    Some((first, second))
}

fn read_quoted(s: &str, start: usize) -> Option<(String, usize)> {
    let rest = s.get(start + 1..)?;
    let mut out = String::new();
    let mut chars = rest.char_indices();
    while let Some((idx, ch)) = chars.next() {
        if ch == '\\' {
            if let Some((_, esc)) = chars.next() {
                match esc {
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    't' => out.push('\t'),
                    'n' => out.push('\n'),
                    other => out.push(other),
                }
            }
        } else if ch == '"' {
            return Some((out, start + 1 + idx + 1));
        } else {
            out.push(ch);
        }
    }
    None
}

fn unquote_git_path(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.starts_with('"')
        && let Some((unq, _)) = read_quoted(trimmed, 0)
    {
        return unq;
    }
    trimmed.to_string()
}

fn strip_ab_prefix(s: &str) -> String {
    s.strip_prefix("a/")
        .or_else(|| s.strip_prefix("b/"))
        .unwrap_or(s)
        .to_string()
}
