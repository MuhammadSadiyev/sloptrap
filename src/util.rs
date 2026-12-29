use std::io::{self, Write};
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;

/// Normalizes CRLF (`\r\n`) and bare CR (`\r`) line endings to LF (`\n`).
pub fn normalize_newlines(input: &str) -> String {
    if !input.contains('\r') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' {
            out.push('\n');
            if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                i += 2;
            } else {
                i += 1;
            }
        } else {
            let ch = input[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Normalizes a repo-relative path to forward slashes without a leading `./`.
pub fn normalize_rel_path(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    let trimmed = replaced.trim();
    let mut s = trimmed;
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    s.to_string()
}

/// Canonicalizes a path and strips Windows verbatim prefixes (`\\?\`).
pub fn canonical_repo_path(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let raw = resolved.to_string_lossy();
    let stripped = raw
        .strip_prefix(r"\\?\UNC\")
        .map(|s| format!(r"\\{s}"))
        .or_else(|| raw.strip_prefix(r"\\?\").map(ToOwned::to_owned))
        .unwrap_or_else(|| raw.into_owned());
    stripped.replace('\\', "/")
}

/// Detects binary content by scanning the first 8192 bytes for a NUL byte.
pub fn is_binary_bytes(bytes: &[u8]) -> bool {
    let len = bytes.len().min(8192);
    bytes[..len].contains(&0)
}

/// Detects minified files (any line > `max_line_len` chars) or generated headers.
pub fn is_minified_or_generated(content: &str, max_line_len: usize) -> bool {
    for (idx, line) in content.lines().enumerate() {
        if line.len() > max_line_len && line.chars().count() > max_line_len {
            return true;
        }
        if idx < 10 {
            let lower = line.to_ascii_lowercase();
            if lower.contains("@generated")
                || lower.contains("code generated")
                || lower.contains("do not edit")
            {
                return true;
            }
        }
    }
    false
}

/// Writes `bytes` to `path` atomically via a temp file in the same directory.
/// Works safely on Windows, macOS, and Linux because `NamedTempFile::persist`
/// handles destination replacement on the same volume.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let mut tmp = NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.flush()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// Returns the OS-appropriate cache directory for `sloptrap`.
/// Honors `SLOPTRAP_CACHE_DIR` when set (used by hermetic tests and benchmarks).
pub fn cache_dir() -> PathBuf {
    if let Some(ov) = std::env::var_os("SLOPTRAP_CACHE_DIR")
        && !ov.is_empty()
    {
        return PathBuf::from(ov);
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(dir).join("sloptrap");
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join("Library/Caches/sloptrap");
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME") {
            let p = PathBuf::from(xdg);
            if p.is_absolute() {
                return p.join("sloptrap");
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".cache/sloptrap");
        }
    }
    std::env::temp_dir().join("sloptrap")
}
