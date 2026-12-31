//! File conflict resolution and resumable transfer checkpoint policy (`DMFileTransfer/TransferPolicy.swift`).
//!
//! Ensures Unicode / Simplified Chinese filenames, multi-dot archive extensions (`.tar.gz`), and dotfiles are
//! handled consistently across macOS and Windows, and stages downloads atomically via `.easyapp.part` files.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Suffix appended to in-flight transfer files before atomic rename to the final filename.
pub const PART_SUFFIX: &str = ".easyapp.part";

/// Known compound extensions whose base name should receive ` (n)` before the full compound extension.
const COMPOUND_EXTENSIONS: &[&str] = &[
    ".tar.gz",
    ".tar.bz2",
    ".tar.xz",
    ".tar.zst",
    ".tar.lz4",
];

/// What to do when a destination folder already contains a file with the same name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileConflictPolicy {
    #[default]
    Rename,
    Overwrite,
    Skip,
}

fn split_stem_and_ext(filename: &str) -> (&str, &str) {
    let lower = filename.to_ascii_lowercase();
    for compound in COMPOUND_EXTENSIONS {
        if lower.ends_with(compound) && filename.len() > compound.len() {
            let split_at = filename.len() - compound.len();
            return (&filename[..split_at], &filename[split_at..]);
        }
    }
    // Leading-dot files without another dot (e.g. ".env", ".gitignore") have no extension.
    if let Some(dot_idx) = filename.rfind('.')
        && dot_idx > 0
        && dot_idx < filename.len() - 1
    {
        return (&filename[..dot_idx], &filename[dot_idx..]);
    }
    (filename, "")
}

// parity: P-transfer-resume
/// Resolves a destination filename against `existing` entries according to `policy`:
/// - `Overwrite`: always returns `Some(filename.to_string())`.
/// - `Skip`: returns `None` if `existing` already contains `filename`, else `Some(filename.to_string())`.
/// - `Rename`: returns `filename` if unused, otherwise `"{stem} (1){ext}"`, `"{stem} (2){ext}"`, …
///
/// Preserves Unicode / Simplified Chinese characters, compound extensions (`.tar.gz`), and dotfiles (`.env`).
pub fn resolve_conflict_filename(
    filename: &str,
    existing: &HashSet<String>,
    policy: FileConflictPolicy,
) -> Option<String> {
    if !existing.contains(filename) {
        return Some(filename.to_string());
    }
    match policy {
        FileConflictPolicy::Overwrite => Some(filename.to_string()),
        FileConflictPolicy::Skip => None,
        FileConflictPolicy::Rename => {
            let (stem, ext) = split_stem_and_ext(filename);
            for counter in 1u64.. {
                let candidate = format!("{stem} ({counter}){ext}");
                if !existing.contains(&candidate) {
                    return Some(candidate);
                }
            }
            None
        }
    }
}

/// Resumable checkpoint metadata for an incoming file staged via `.easyapp.part`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferCheckpoint {
    pub transfer_id: u32,
    pub relative_path: String,
    pub total_bytes: u64,
    pub received_bytes: u64,
}

impl TransferCheckpoint {
    pub fn part_filename(filename: &str) -> String {
        if filename.ends_with(PART_SUFFIX) {
            filename.to_string()
        } else {
            format!("{filename}{PART_SUFFIX}")
        }
    }

    pub fn part_path(destination: &Path) -> PathBuf {
        let mut os = destination.as_os_str().to_os_string();
        os.push(PART_SUFFIX);
        PathBuf::from(os)
    }

    /// Returns `true` when this checkpoint represents a valid partial transfer for a file of `total_bytes`.
    pub fn can_resume(&self, total_bytes: u64) -> bool {
        total_bytes > 0
            && self.total_bytes == total_bytes
            && self.received_bytes > 0
            && self.received_bytes < total_bytes
    }
}

/// Moves staged files into `folder` applying `policy` (`Rename` / `Overwrite` / `Skip`) and atomic `.easyapp.part`
/// promotion when copying across volumes.
pub fn move_into_with_policy(
    sources: &[PathBuf],
    folder: &Path,
    policy: FileConflictPolicy,
) -> std::io::Result<Vec<PathBuf>> {
    std::fs::create_dir_all(folder)?;
    let mut existing: HashSet<String> = std::fs::read_dir(folder)?
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();

    let mut moved = Vec::new();
    for source in sources {
        let Some(raw_name) = source.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(resolved) = resolve_conflict_filename(raw_name, &existing, policy) else {
            continue;
        };
        let target = folder.join(&resolved);
        if policy == FileConflictPolicy::Overwrite && target.exists() {
            if target.is_dir() {
                std::fs::remove_dir_all(&target)?;
            } else {
                std::fs::remove_file(&target)?;
            }
        }
        if std::fs::rename(source, &target).is_err() {
            // Cross-device fallback: stage to `.easyapp.part` inside destination folder then atomically rename.
            let part = TransferCheckpoint::part_path(&target);
            if source.is_dir() {
                copy_dir_recursive(source, &part)?;
                std::fs::rename(&part, &target)?;
                let _ = std::fs::remove_dir_all(source);
            } else {
                std::fs::copy(source, &part)?;
                std::fs::rename(&part, &target)?;
                let _ = std::fs::remove_file(source);
            }
        }
        existing.insert(resolved);
        moved.push(target);
    }
    Ok(moved)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(items: &[&str]) -> HashSet<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn resolves_chinese_compound_and_dotfile_conflicts() {
        let existing = set(&["设计图.dwg", "设计图 (1).dwg", "archive.tar.gz", ".env"]);
        assert_eq!(
            resolve_conflict_filename("设计图.dwg", &existing, FileConflictPolicy::Rename),
            Some("设计图 (2).dwg".into())
        );
        assert_eq!(
            resolve_conflict_filename("archive.tar.gz", &existing, FileConflictPolicy::Rename),
            Some("archive (1).tar.gz".into())
        );
        assert_eq!(
            resolve_conflict_filename(".env", &existing, FileConflictPolicy::Rename),
            Some(".env (1)".into())
        );
        assert_eq!(
            resolve_conflict_filename("设计图.dwg", &existing, FileConflictPolicy::Skip),
            None
        );
        assert_eq!(
            resolve_conflict_filename("设计图.dwg", &existing, FileConflictPolicy::Overwrite),
            Some("设计图.dwg".into())
        );
        assert_eq!(
            resolve_conflict_filename("新文件.txt", &existing, FileConflictPolicy::Skip),
            Some("新文件.txt".into())
        );
    }

    #[test]
    fn checkpoint_resumability_and_part_naming() {
        assert_eq!(TransferCheckpoint::part_filename("设计图.dwg"), "设计图.dwg.easyapp.part");
        let cp = TransferCheckpoint {
            transfer_id: 1,
            relative_path: "设计图.dwg".into(),
            total_bytes: 1024,
            received_bytes: 512,
        };
        assert!(cp.can_resume(1024));
        assert!(!cp.can_resume(2048));
        let done = TransferCheckpoint { received_bytes: 1024, ..cp.clone() };
        assert!(!done.can_resume(1024));
        let zero = TransferCheckpoint { received_bytes: 0, ..cp };
        assert!(!zero.can_resume(1024));
    }
}
