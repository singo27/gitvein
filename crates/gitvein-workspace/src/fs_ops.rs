//! Safe, root-confined, symlink-aware workspace filesystem operations (SDD-08).
//!
//! All write/rename/delete operations enforce:
//! - Cross-platform entry name validation (rejecting empty/whitespace, `.`/`..`, path separators,
//!   control characters, trailing dots/spaces, Windows reserved device names, and `.git`).
//! - Canonical workspace-root confinement (preventing `..` traversal and symlink escapes).
//! - Protection of workspace roots and `.git` metadata (including nested repositories).
//! - Non-destructive creation (`create_new(true)` / `create_dir`), collision-safe and
//!   case-only-compatible renaming, and symlink-only deletion (never traversing symlink targets).

use std::ffi::OsStr;
use std::fs::{self, Metadata, OpenOptions};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static RENAME_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Errors returned by safe workspace filesystem operations.
#[derive(Debug, thiserror::Error)]
pub enum FsOpError {
    #[error("invalid entry name: {0}")]
    InvalidName(String),
    #[error("path escapes workspace roots: {0}")]
    OutsideWorkspaceRoots(PathBuf),
    #[error("refusing to modify protected git metadata: {0}")]
    ProtectedGitPath(PathBuf),
    #[error("target already exists: {0}")]
    AlreadyExists(PathBuf),
    #[error("cannot modify workspace root directly: {0}")]
    WorkspaceRootProtected(PathBuf),
    #[error("trash unavailable: {0}")]
    TrashUnavailable(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Deletion mode for [`delete_entry_safe`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteMode {
    /// Default: move to OS trash (Linux FreeDesktop Trash / macOS Trash / Windows Recycle Bin).
    Trash,
    /// Permanent deletion, only when explicitly confirmed by the user (e.g. when trash is unavailable).
    Permanent,
}

/// Validates a single file or directory name (not a path).
///
/// Rejects:
/// - Empty or whitespace-only names
/// - `.` and `..`
/// - Path separators (`/` or `\`)
/// - NUL and any Unicode/ASCII control characters
/// - Trailing dots or spaces (invalid on Windows)
/// - Windows reserved DOS device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`,
///   case-insensitive, with or without an extension)
/// - `.git` (case-insensitive) to protect Git repository metadata
pub fn validate_entry_name(name: &str) -> Result<(), FsOpError> {
    if name.is_empty() || name.trim().is_empty() {
        return Err(FsOpError::InvalidName(
            "name cannot be empty or whitespace-only".to_string(),
        ));
    }

    if name == "." || name == ".." {
        return Err(FsOpError::InvalidName(format!(
            "reserved path segment: '{name}'"
        )));
    }

    if name.contains('/') || name.contains('\\') {
        return Err(FsOpError::InvalidName(format!(
            "name cannot contain path separators: '{name}'"
        )));
    }

    if name.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(FsOpError::InvalidName(format!(
            "name cannot contain NUL or control characters: '{name}'"
        )));
    }

    if name.ends_with('.') || name.ends_with(' ') {
        return Err(FsOpError::InvalidName(format!(
            "name cannot end with a dot or space: '{name}'"
        )));
    }

    #[cfg(windows)]
    if name
        .chars()
        .any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
    {
        return Err(FsOpError::InvalidName(format!(
            "name contains illegal Windows filename characters: '{name}'"
        )));
    }

    if is_windows_reserved_name(name) {
        return Err(FsOpError::InvalidName(format!(
            "reserved Windows device name: '{name}'"
        )));
    }

    if name.eq_ignore_ascii_case(".git") {
        return Err(FsOpError::ProtectedGitPath(PathBuf::from(name)));
    }

    Ok(())
}

fn is_windows_reserved_name(name: &str) -> bool {
    // Windows strips everything from the first dot onward (and trailing spaces on the stem)
    // when matching reserved DOS device names.
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Verifies that `path` is confined within one of `allowed_roots`.
///
/// Canonicalizes the target's parent directory (without dereferencing a symlink leaf itself)
/// and checks that the resulting path starts with a canonicalized entry of `allowed_roots`.
/// This catches `..` traversals and symlink directory escapes while still allowing operations
/// on a symlink entry itself (such as renaming or unlinking the symlink without touching its target).
pub fn ensure_within_roots(path: &Path, allowed_roots: &[PathBuf]) -> Result<PathBuf, FsOpError> {
    let canonical_roots = canonicalize_allowed_roots(allowed_roots);
    ensure_within_canonical_roots(path, allowed_roots, &canonical_roots)
}

fn canonicalize_allowed_roots(allowed_roots: &[PathBuf]) -> Vec<PathBuf> {
    allowed_roots
        .iter()
        .filter_map(|root| fs::canonicalize(root).ok())
        .collect()
}

fn ensure_within_canonical_roots(
    path: &Path,
    raw_allowed_roots: &[PathBuf],
    canonical_roots: &[PathBuf],
) -> Result<PathBuf, FsOpError> {
    if path.as_os_str().is_empty() || canonical_roots.is_empty() {
        return Err(FsOpError::OutsideWorkspaceRoots(path.to_path_buf()));
    }

    let abs_path = absolutize_path(path)?;

    let resolved = match abs_path.components().next_back() {
        Some(Component::Normal(file_name)) => {
            let Some(parent) = abs_path.parent() else {
                return Err(FsOpError::OutsideWorkspaceRoots(path.to_path_buf()));
            };
            let canonical_parent = resolve_directory_path(parent, path)?;
            let candidate = canonical_parent.join(file_name);

            if is_within_any_root(&candidate, canonical_roots) {
                return Ok(candidate);
            }

            // Handle the case where `path` itself is a symlinked workspace root listed in
            // `raw_allowed_roots` (e.g. `allowed_roots = ["/tmp/ws_link"]` -> `/tmp/real_ws`).
            if let Ok(canonical_self) = fs::canonicalize(&abs_path) {
                if canonical_roots.contains(&canonical_self)
                    && raw_allowed_roots.iter().any(|raw_root| {
                        resolve_leaf_path_without_following(raw_root).ok().as_ref()
                            == Some(&candidate)
                    })
                {
                    return Ok(canonical_self);
                }
            }

            return Err(FsOpError::OutsideWorkspaceRoots(path.to_path_buf()));
        }
        _ => {
            // Path ends in `.`, `..`, root dir, or prefix: resolve it directly.
            resolve_directory_path(&abs_path, path)?
        }
    };

    if is_within_any_root(&resolved, canonical_roots) {
        Ok(resolved)
    } else {
        Err(FsOpError::OutsideWorkspaceRoots(path.to_path_buf()))
    }
}

fn absolutize_path(path: &Path) -> Result<PathBuf, FsOpError> {
    if path.is_relative() {
        Ok(std::env::current_dir()?.join(path))
    } else {
        Ok(path.to_path_buf())
    }
}

fn resolve_leaf_path_without_following(path: &Path) -> Result<PathBuf, FsOpError> {
    let abs = absolutize_path(path)?;
    match abs.components().next_back() {
        Some(Component::Normal(file_name)) => {
            let parent = abs
                .parent()
                .ok_or_else(|| FsOpError::OutsideWorkspaceRoots(path.to_path_buf()))?;
            let canonical_parent = resolve_directory_path(parent, path)?;
            Ok(canonical_parent.join(file_name))
        }
        _ => resolve_directory_path(&abs, path),
    }
}

/// Resolves an ancestor/directory path by canonicalizing its deepest existing prefix
/// and lexically applying any non-existent trailing components.
///
/// Refuses dangling symlinks along the directory path because their targets cannot be
/// verified to lie inside the workspace.
fn resolve_directory_path(dir: &Path, original_path: &Path) -> Result<PathBuf, FsOpError> {
    match fs::canonicalize(dir) {
        Ok(canonical) => return Ok(canonical),
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(FsOpError::Io(err)),
    }

    let mut tail: Vec<Component<'_>> = Vec::new();
    let mut cursor = dir;

    loop {
        match fs::canonicalize(cursor) {
            Ok(mut resolved) => {
                for comp in tail.into_iter().rev() {
                    match comp {
                        Component::Normal(seg) => resolved.push(seg),
                        Component::CurDir => {}
                        Component::ParentDir => {
                            if !resolved.pop() {
                                return Err(FsOpError::OutsideWorkspaceRoots(
                                    original_path.to_path_buf(),
                                ));
                            }
                        }
                        Component::RootDir | Component::Prefix(_) => {
                            return Err(FsOpError::OutsideWorkspaceRoots(
                                original_path.to_path_buf(),
                            ));
                        }
                    }
                }
                return Ok(resolved);
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                // If `cursor` itself exists as a symlink while `canonicalize` returned NotFound,
                // it is a dangling symlink: refuse to traverse through it.
                if let Ok(meta) = fs::symlink_metadata(cursor) {
                    if meta.file_type().is_symlink() {
                        return Err(FsOpError::OutsideWorkspaceRoots(
                            original_path.to_path_buf(),
                        ));
                    }
                }

                let Some(last) = cursor.components().next_back() else {
                    return Err(FsOpError::OutsideWorkspaceRoots(
                        original_path.to_path_buf(),
                    ));
                };
                tail.push(last);
                let Some(parent) = cursor.parent() else {
                    return Err(FsOpError::OutsideWorkspaceRoots(
                        original_path.to_path_buf(),
                    ));
                };
                if parent == cursor {
                    return Err(FsOpError::OutsideWorkspaceRoots(
                        original_path.to_path_buf(),
                    ));
                }
                cursor = parent;
            }
            Err(err) => return Err(FsOpError::Io(err)),
        }
    }
}

fn is_within_any_root(path: &Path, canonical_roots: &[PathBuf]) -> bool {
    canonical_roots.iter().any(|root| path.starts_with(root))
}

fn ensure_not_workspace_root(
    resolved_path: &Path,
    canonical_roots: &[PathBuf],
) -> Result<(), FsOpError> {
    if canonical_roots
        .iter()
        .any(|root| root == resolved_path || root.starts_with(resolved_path))
    {
        return Err(FsOpError::WorkspaceRootProtected(
            resolved_path.to_path_buf(),
        ));
    }
    Ok(())
}

fn ensure_not_git_path(resolved_path: &Path, canonical_roots: &[PathBuf]) -> Result<(), FsOpError> {
    // Check relative to the deepest matched workspace root so ancestors above the workspace
    // cannot trigger false positives, while still blocking a `.git` root itself.
    let matched_root = canonical_roots
        .iter()
        .filter(|root| resolved_path.starts_with(root))
        .max_by_key(|root| root.components().count());

    if let Some(root) = matched_root {
        if root
            .file_name()
            .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(".git"))
        {
            return Err(FsOpError::ProtectedGitPath(resolved_path.to_path_buf()));
        }
        if let Ok(rel) = resolved_path.strip_prefix(root) {
            if has_git_component(rel) {
                return Err(FsOpError::ProtectedGitPath(resolved_path.to_path_buf()));
            }
        }
    } else if has_git_component(resolved_path) {
        return Err(FsOpError::ProtectedGitPath(resolved_path.to_path_buf()));
    }

    Ok(())
}

fn has_git_component(path: &Path) -> bool {
    path.components().any(|comp| {
        matches!(
            comp,
            Component::Normal(seg) if seg.to_string_lossy().eq_ignore_ascii_case(".git")
        )
    })
}

/// Atomically creates a new empty file `name` inside `parent_dir`.
///
/// Uses `OpenOptions::new().write(true).create_new(true)` so existing files, directories,
/// or symlinks are never overwritten.
pub fn create_file_safe(
    parent_dir: &Path,
    name: &str,
    allowed_roots: &[PathBuf],
) -> Result<PathBuf, FsOpError> {
    validate_entry_name(name)?;
    let canonical_roots = canonicalize_allowed_roots(allowed_roots);
    let target =
        ensure_within_canonical_roots(&parent_dir.join(name), allowed_roots, &canonical_roots)?;
    ensure_not_git_path(&target, &canonical_roots)?;

    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
    {
        Ok(_) => Ok(target),
        Err(err) if err.kind() == ErrorKind::AlreadyExists => Err(FsOpError::AlreadyExists(target)),
        // On Windows, `CreateFileW` with `CREATE_NEW` returns `ERROR_ACCESS_DENIED`
        // (`ErrorKind::PermissionDenied`) when `target` already exists as a directory.
        Err(err)
            if matches!(
                err.kind(),
                ErrorKind::PermissionDenied | ErrorKind::IsADirectory
            ) && fs::symlink_metadata(&target).is_ok() =>
        {
            Err(FsOpError::AlreadyExists(target))
        }
        Err(err) => Err(FsOpError::Io(err)),
    }
}

/// Creates a new directory `name` inside `parent_dir`.
///
/// Refuses to overwrite an existing entry (`FsOpError::AlreadyExists`).
pub fn create_dir_safe(
    parent_dir: &Path,
    name: &str,
    allowed_roots: &[PathBuf],
) -> Result<PathBuf, FsOpError> {
    validate_entry_name(name)?;
    let canonical_roots = canonicalize_allowed_roots(allowed_roots);
    let target =
        ensure_within_canonical_roots(&parent_dir.join(name), allowed_roots, &canonical_roots)?;
    ensure_not_git_path(&target, &canonical_roots)?;

    match fs::create_dir(&target) {
        Ok(()) => Ok(target),
        Err(err) if err.kind() == ErrorKind::AlreadyExists => Err(FsOpError::AlreadyExists(target)),
        Err(err) => Err(FsOpError::Io(err)),
    }
}

/// Renames `target` to `new_name` within the same parent directory.
///
/// Enforces root confinement, workspace-root protection, `.git` protection, collision safety,
/// and case-only rename compatibility across both case-sensitive and case-insensitive filesystems.
pub fn rename_entry_safe(
    target: &Path,
    new_name: &str,
    allowed_roots: &[PathBuf],
) -> Result<PathBuf, FsOpError> {
    validate_entry_name(new_name)?;
    let canonical_roots = canonicalize_allowed_roots(allowed_roots);
    let resolved_target = ensure_within_canonical_roots(target, allowed_roots, &canonical_roots)?;
    ensure_not_workspace_root(&resolved_target, &canonical_roots)?;
    ensure_not_git_path(&resolved_target, &canonical_roots)?;

    let src_meta = fs::symlink_metadata(&resolved_target)?;

    let parent = resolved_target
        .parent()
        .ok_or_else(|| FsOpError::WorkspaceRootProtected(resolved_target.clone()))?;
    let old_name = resolved_target
        .file_name()
        .ok_or_else(|| FsOpError::WorkspaceRootProtected(resolved_target.clone()))?;

    let destination = parent.join(new_name);
    ensure_not_git_path(&destination, &canonical_roots)?;

    // Exact identical name: nothing to change.
    if old_name == OsStr::new(new_name) {
        return Ok(resolved_target);
    }

    match fs::symlink_metadata(&destination) {
        Err(err) if err.kind() == ErrorKind::NotFound => {
            fs::rename(&resolved_target, &destination)?;
            Ok(destination)
        }
        Err(err) => Err(FsOpError::Io(err)),
        Ok(dest_meta) => {
            let old_str = old_name.to_string_lossy();
            let is_case_only = old_str.to_lowercase() == new_name.to_lowercase();

            if is_case_only
                && is_same_entry(&src_meta, &dest_meta)
                && !dir_contains_exact_name(parent, OsStr::new(new_name))?
            {
                rename_via_temp(parent, &resolved_target, &destination)?;
                Ok(destination)
            } else {
                Err(FsOpError::AlreadyExists(destination))
            }
        }
    }
}

fn is_same_entry(src_meta: &Metadata, dest_meta: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        src_meta.dev() == dest_meta.dev() && src_meta.ino() == dest_meta.ino()
    }
    #[cfg(not(unix))]
    {
        // On non-Unix (Windows), `dir_contains_exact_name` already proves whether `destination`
        // is a distinct directory entry or a case-insensitive alias to `resolved_target`.
        let _ = (src_meta, dest_meta);
        true
    }
}

fn dir_contains_exact_name(parent: &Path, exact_name: &OsStr) -> Result<bool, FsOpError> {
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        if entry.file_name() == exact_name {
            return Ok(true);
        }
    }
    Ok(false)
}

fn rename_via_temp(parent: &Path, src: &Path, dst: &Path) -> Result<(), FsOpError> {
    let pid = std::process::id();
    let temp_path = loop {
        let seq = RENAME_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".gitvein-rename-tmp-{pid}-{seq}"));
        match fs::symlink_metadata(&candidate) {
            Err(err) if err.kind() == ErrorKind::NotFound => break candidate,
            Err(err) => return Err(FsOpError::Io(err)),
            Ok(_) => continue,
        }
    };

    fs::rename(src, &temp_path)?;
    if let Err(err) = fs::rename(&temp_path, dst) {
        let _ = fs::rename(&temp_path, src);
        return Err(FsOpError::Io(err));
    }
    Ok(())
}

/// Deletes `target` safely within `allowed_roots`.
///
/// Refuses workspace roots and `.git` (or any path inside `.git`).
/// Uses `fs::symlink_metadata` so deleting a symlink removes ONLY the symlink itself and
/// never traverses into or deletes the target file or directory.
pub fn delete_entry_safe(
    target: &Path,
    allowed_roots: &[PathBuf],
    mode: DeleteMode,
) -> Result<(), FsOpError> {
    let canonical_roots = canonicalize_allowed_roots(allowed_roots);
    let resolved_target = ensure_within_canonical_roots(target, allowed_roots, &canonical_roots)?;
    ensure_not_workspace_root(&resolved_target, &canonical_roots)?;
    ensure_not_git_path(&resolved_target, &canonical_roots)?;

    // Use `symlink_metadata` so symlinks are never dereferenced and dangling symlinks work.
    let meta = fs::symlink_metadata(&resolved_target)?;

    match mode {
        DeleteMode::Trash => move_to_trash(&resolved_target),
        DeleteMode::Permanent => remove_permanently(&resolved_target, &meta),
    }
}

fn move_to_trash(target: &Path) -> Result<(), FsOpError> {
    #[cfg(target_os = "macos")]
    let ctx = {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut ctx = trash::TrashContext::new();
        // NSFileManager avoids macOS Finder Automation TCC prompts and works headlessly.
        ctx.set_delete_method(DeleteMethod::NsFileManager);
        ctx
    };
    #[cfg(not(target_os = "macos"))]
    let ctx = trash::TrashContext::new();

    ctx.delete(target)
        .map_err(|err| FsOpError::TrashUnavailable(err.to_string()))
}

fn remove_permanently(target: &Path, meta: &Metadata) -> Result<(), FsOpError> {
    if meta.file_type().is_symlink() {
        remove_symlink(target)
    } else if meta.is_dir() {
        fs::remove_dir_all(target).map_err(FsOpError::Io)
    } else {
        fs::remove_file(target).map_err(FsOpError::Io)
    }
}

fn remove_symlink(target: &Path) -> Result<(), FsOpError> {
    #[cfg(unix)]
    {
        fs::remove_file(target).map_err(FsOpError::Io)
    }
    #[cfg(windows)]
    {
        // Directory symlinks/junctions require `remove_dir` on Windows; `remove_dir`
        // only removes the link itself and never traverses into the target directory.
        match fs::remove_file(target) {
            Ok(()) => Ok(()),
            Err(_) => fs::remove_dir(target).map_err(FsOpError::Io),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn validate_entry_name_accepts_valid_names() {
        for valid in [
            "main.rs",
            "README.md",
            ".gitignore",
            ".gitattributes",
            ".github",
            ".env.local",
            "hello world.txt",
            "中文文件名.md",
            "a-b_c.1.2.3",
            "CON2.txt",
            "console.log",
            "nulled.rs",
            "..leading-dots",
        ] {
            assert!(
                validate_entry_name(valid).is_ok(),
                "expected valid name '{valid}' to succeed"
            );
        }
    }

    #[test]
    fn validate_entry_name_rejects_invalid_and_reserved_names() {
        for invalid in [
            "",
            "   ",
            "\t\n",
            ".",
            "..",
            "a/b",
            "a\\b",
            "/abs",
            "foo\0bar",
            "line\nbreak",
            "tab\tname",
            "del\x7fname",
            "trailing.",
            "trailing ",
            "CON",
            "con",
            "Con.txt",
            "PRN",
            "AUX.rs",
            "NUL",
            "nul.tar.gz",
            "COM1",
            "com9.log",
            "LPT1",
            "lpt9.bin",
            "CON .txt",
        ] {
            assert!(
                matches!(validate_entry_name(invalid), Err(FsOpError::InvalidName(_))),
                "expected invalid name '{invalid:?}' to return InvalidName"
            );
        }

        for git_name in [".git", ".GIT", ".Git"] {
            assert!(
                matches!(
                    validate_entry_name(git_name),
                    Err(FsOpError::ProtectedGitPath(_))
                ),
                "expected '{git_name}' to return ProtectedGitPath"
            );
        }
    }

    #[test]
    fn create_file_and_dir_safe_with_collision_refusal() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().to_path_buf();
        let roots = vec![root.clone()];

        let file = create_file_safe(&root, "notes.md", &roots).unwrap();
        assert!(file.is_file());
        assert_eq!(file.file_name().unwrap(), "notes.md");

        // Second creation with same name must refuse overwrite.
        assert!(matches!(
            create_file_safe(&root, "notes.md", &roots),
            Err(FsOpError::AlreadyExists(_))
        ));

        let dir = create_dir_safe(&root, "src", &roots).unwrap();
        assert!(dir.is_dir());

        // Colliding dir or file with existing dir must refuse.
        assert!(matches!(
            create_dir_safe(&root, "src", &roots),
            Err(FsOpError::AlreadyExists(_))
        ));
        assert!(matches!(
            create_file_safe(&root, "src", &roots),
            Err(FsOpError::AlreadyExists(_))
        ));
        assert!(matches!(
            create_dir_safe(&root, "notes.md", &roots),
            Err(FsOpError::AlreadyExists(_))
        ));

        // Nested creation inside `src` succeeds.
        let nested = create_file_safe(&dir, "lib.rs", &roots).unwrap();
        assert!(nested.is_file());
    }

    #[test]
    fn workspace_root_is_protected_from_rename_and_delete() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("workspace");
        fs::create_dir(&root).unwrap();
        let nested_root = root.join("sub").join("pkg");
        fs::create_dir_all(&nested_root).unwrap();
        let roots = vec![root.clone(), nested_root.clone()];

        assert!(matches!(
            rename_entry_safe(&root, "renamed_ws", &roots),
            Err(FsOpError::WorkspaceRootProtected(_))
        ));
        assert!(matches!(
            delete_entry_safe(&root, &roots, DeleteMode::Permanent),
            Err(FsOpError::WorkspaceRootProtected(_))
        ));
        assert!(matches!(
            delete_entry_safe(&root, &roots, DeleteMode::Trash),
            Err(FsOpError::WorkspaceRootProtected(_))
        ));

        // Nested workspace root and its ancestor directory are also protected.
        assert!(matches!(
            delete_entry_safe(&nested_root, &roots, DeleteMode::Permanent),
            Err(FsOpError::WorkspaceRootProtected(_))
        ));
        assert!(matches!(
            delete_entry_safe(&root.join("sub"), &roots, DeleteMode::Permanent),
            Err(FsOpError::WorkspaceRootProtected(_))
        ));
        assert!(root.is_dir());
        assert!(nested_root.is_dir());
    }

    #[test]
    fn git_metadata_is_protected_for_create_rename_and_delete() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().to_path_buf();
        let roots = vec![root.clone()];

        let git_dir = root.join(".git");
        let hooks_dir = git_dir.join("hooks");
        fs::create_dir_all(&hooks_dir).unwrap();
        let head_file = git_dir.join("HEAD");
        fs::write(&head_file, "ref: refs/heads/main\n").unwrap();

        // Nested repo `.git` is also protected.
        let nested_git = root.join("packages").join("sub").join(".git");
        fs::create_dir_all(&nested_git).unwrap();
        let nested_cfg = nested_git.join("config");
        fs::write(&nested_cfg, "[core]\n").unwrap();

        // Cannot create `.git` or anything inside `.git`.
        assert!(matches!(
            create_file_safe(&root, ".git", &roots),
            Err(FsOpError::ProtectedGitPath(_))
        ));
        assert!(matches!(
            create_dir_safe(&root, ".git", &roots),
            Err(FsOpError::ProtectedGitPath(_))
        ));
        assert!(matches!(
            create_file_safe(&git_dir, "evil.txt", &roots),
            Err(FsOpError::ProtectedGitPath(_))
        ));
        assert!(matches!(
            create_dir_safe(&hooks_dir, "subdir", &roots),
            Err(FsOpError::ProtectedGitPath(_))
        ));

        // Cannot rename `.git`, files inside `.git`, or rename another file to `.git`.
        let normal = create_file_safe(&root, "foo.txt", &roots).unwrap();
        assert!(matches!(
            rename_entry_safe(&normal, ".git", &roots),
            Err(FsOpError::ProtectedGitPath(_))
        ));
        assert!(matches!(
            rename_entry_safe(&git_dir, "dotgit", &roots),
            Err(FsOpError::ProtectedGitPath(_))
        ));
        assert!(matches!(
            rename_entry_safe(&head_file, "HEAD.bak", &roots),
            Err(FsOpError::ProtectedGitPath(_))
        ));
        assert!(matches!(
            rename_entry_safe(&nested_cfg, "config.bak", &roots),
            Err(FsOpError::ProtectedGitPath(_))
        ));

        // Cannot delete `.git` or anything inside `.git`.
        assert!(matches!(
            delete_entry_safe(&git_dir, &roots, DeleteMode::Permanent),
            Err(FsOpError::ProtectedGitPath(_))
        ));
        assert!(matches!(
            delete_entry_safe(&head_file, &roots, DeleteMode::Permanent),
            Err(FsOpError::ProtectedGitPath(_))
        ));
        assert!(matches!(
            delete_entry_safe(&nested_git, &roots, DeleteMode::Permanent),
            Err(FsOpError::ProtectedGitPath(_))
        ));
        assert!(matches!(
            delete_entry_safe(&nested_cfg, &roots, DeleteMode::Trash),
            Err(FsOpError::ProtectedGitPath(_))
        ));

        // `.gitignore` and `.github` remain allowed.
        let gitignore = create_file_safe(&root, ".gitignore", &roots).unwrap();
        assert!(gitignore.is_file());
        delete_entry_safe(&gitignore, &roots, DeleteMode::Permanent).unwrap();
        assert!(!gitignore.exists());
    }

    #[test]
    fn outside_roots_and_dotdot_and_sibling_prefix_are_refused() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("ws");
        let sibling = tmp.path().join("ws-evil");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&sibling).unwrap();
        let sibling_file = sibling.join("secret.txt");
        fs::write(&sibling_file, "secret").unwrap();
        let roots = vec![root.clone()];

        // Sibling directory sharing string prefix ("ws" vs "ws-evil") must be rejected.
        assert!(matches!(
            ensure_within_roots(&sibling_file, &roots),
            Err(FsOpError::OutsideWorkspaceRoots(_))
        ));
        assert!(matches!(
            create_file_safe(&sibling, "a.txt", &roots),
            Err(FsOpError::OutsideWorkspaceRoots(_))
        ));
        assert!(matches!(
            delete_entry_safe(&sibling_file, &roots, DeleteMode::Permanent),
            Err(FsOpError::OutsideWorkspaceRoots(_))
        ));

        // Parent traversal `..` escaping root must be rejected.
        assert!(matches!(
            ensure_within_roots(&root.join("..").join("escape.txt"), &roots),
            Err(FsOpError::OutsideWorkspaceRoots(_))
        ));
        assert!(matches!(
            ensure_within_roots(&root.join(".."), &roots),
            Err(FsOpError::OutsideWorkspaceRoots(_))
        ));
        assert!(matches!(
            create_file_safe(&root.join(".."), "escape.txt", &roots),
            Err(FsOpError::OutsideWorkspaceRoots(_))
        ));

        // Empty allowed_roots rejects everything.
        assert!(matches!(
            ensure_within_roots(&root.join("a.txt"), &[]),
            Err(FsOpError::OutsideWorkspaceRoots(_))
        ));
    }

    #[test]
    fn rename_entry_safe_handles_normal_collision_and_case_only_rename() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().to_path_buf();
        let roots = vec![root.clone()];

        let file_a = create_file_safe(&root, "alpha.txt", &roots).unwrap();
        fs::write(&file_a, "content-a").unwrap();
        let file_b = create_file_safe(&root, "beta.txt", &roots).unwrap();
        fs::write(&file_b, "content-b").unwrap();

        // Collision with another existing file must fail without overwriting.
        assert!(matches!(
            rename_entry_safe(&file_a, "beta.txt", &roots),
            Err(FsOpError::AlreadyExists(_))
        ));
        assert_eq!(fs::read_to_string(&file_a).unwrap(), "content-a");
        assert_eq!(fs::read_to_string(&file_b).unwrap(), "content-b");

        // Same exact name is a safe no-op.
        let same = rename_entry_safe(&file_a, "alpha.txt", &roots).unwrap();
        assert_eq!(same.file_name().unwrap(), "alpha.txt");

        // Case-only rename (`alpha.txt` -> `Alpha.TXT`) must succeed and preserve content.
        let renamed_case = rename_entry_safe(&file_a, "Alpha.TXT", &roots).unwrap();
        assert_eq!(renamed_case.file_name().unwrap(), "Alpha.TXT");
        assert_eq!(fs::read_to_string(&renamed_case).unwrap(), "content-a");

        // Verify the directory actually stores the new casing.
        let stored_names: Vec<String> = fs::read_dir(&root)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            stored_names.iter().any(|n| n == "Alpha.TXT"),
            "expected 'Alpha.TXT' in directory listing, found: {stored_names:?}"
        );

        // Normal rename to a non-existent name succeeds.
        let final_path = rename_entry_safe(&renamed_case, "gamma.txt", &roots).unwrap();
        assert_eq!(final_path.file_name().unwrap(), "gamma.txt");
        assert_eq!(fs::read_to_string(&final_path).unwrap(), "content-a");

        // Exercise the two-step temp-hop helper directly (used on case-insensitive FSes).
        let hopped = root.join("GAMMA.txt");
        rename_via_temp(&root, &final_path, &hopped).unwrap();
        assert_eq!(fs::read_to_string(&hopped).unwrap(), "content-a");
    }

    #[test]
    fn delete_permanent_removes_files_and_dirs() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().to_path_buf();
        let roots = vec![root.clone()];

        let file = create_file_safe(&root, "temp.txt", &roots).unwrap();
        delete_entry_safe(&file, &roots, DeleteMode::Permanent).unwrap();
        assert!(!file.exists());

        let dir = create_dir_safe(&root, "folder", &roots).unwrap();
        let nested = create_file_safe(&dir, "inside.txt", &roots).unwrap();
        assert!(nested.is_file());
        delete_entry_safe(&dir, &roots, DeleteMode::Permanent).unwrap();
        assert!(!dir.exists());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escape_is_refused_and_symlink_deletion_leaves_target_intact() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("workspace");
        let outside_dir = tmp.path().join("outside_secret");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&outside_dir).unwrap();
        let outside_file = outside_dir.join("important.txt");
        fs::write(&outside_file, "do-not-touch").unwrap();

        let roots = vec![root.clone()];

        // Create a symlink inside workspace pointing to the outside directory.
        let link_to_outside = root.join("escape_link");
        symlink(&outside_dir, &link_to_outside).unwrap();

        // Operations traversing through the symlink into the outside directory must be refused.
        assert!(matches!(
            ensure_within_roots(&link_to_outside.join("important.txt"), &roots),
            Err(FsOpError::OutsideWorkspaceRoots(_))
        ));
        assert!(matches!(
            create_file_safe(&link_to_outside, "evil.txt", &roots),
            Err(FsOpError::OutsideWorkspaceRoots(_))
        ));
        assert!(matches!(
            create_dir_safe(&link_to_outside, "evil_dir", &roots),
            Err(FsOpError::OutsideWorkspaceRoots(_))
        ));
        assert!(matches!(
            rename_entry_safe(&link_to_outside.join("important.txt"), "pwned.txt", &roots),
            Err(FsOpError::OutsideWorkspaceRoots(_))
        ));
        assert!(matches!(
            delete_entry_safe(
                &link_to_outside.join("important.txt"),
                &roots,
                DeleteMode::Permanent
            ),
            Err(FsOpError::OutsideWorkspaceRoots(_))
        ));

        // Symlink pointing into `.git` must also be blocked from traversal.
        let git_dir = root.join(".git");
        fs::create_dir(&git_dir).unwrap();
        let link_to_git = root.join("git_alias");
        symlink(&git_dir, &link_to_git).unwrap();
        assert!(matches!(
            create_file_safe(&link_to_git, "injected", &roots),
            Err(FsOpError::ProtectedGitPath(_))
        ));

        // Dangling symlink traversal must be refused (including through nested non-existent
        // subdirectories), while deleting the dangling symlink itself works.
        let dangling = root.join("dangling_link");
        symlink(tmp.path().join("does_not_exist"), &dangling).unwrap();
        assert!(matches!(
            create_file_safe(&dangling, "x.txt", &roots),
            Err(FsOpError::OutsideWorkspaceRoots(_))
        ));
        assert!(matches!(
            ensure_within_roots(&dangling.join("nonexistent").join("x.txt"), &roots),
            Err(FsOpError::OutsideWorkspaceRoots(_))
        ));
        delete_entry_safe(&dangling, &roots, DeleteMode::Permanent).unwrap();
        assert!(fs::symlink_metadata(&dangling).is_err());

        // Deleting `link_to_outside` itself removes ONLY the symlink, leaving `outside_dir` intact.
        delete_entry_safe(&link_to_outside, &roots, DeleteMode::Permanent).unwrap();
        assert!(fs::symlink_metadata(&link_to_outside).is_err());
        assert!(outside_dir.is_dir());
        assert_eq!(fs::read_to_string(&outside_file).unwrap(), "do-not-touch");

        // Deleting `link_to_git` removes ONLY the symlink, leaving `.git` intact.
        delete_entry_safe(&link_to_git, &roots, DeleteMode::Permanent).unwrap();
        assert!(fs::symlink_metadata(&link_to_git).is_err());
        assert!(git_dir.is_dir());

        // Renaming a symlink inside workspace renames only the link itself, leaving target intact.
        let rename_link = root.join("link_a");
        symlink(&outside_dir, &rename_link).unwrap();
        let renamed_link = rename_entry_safe(&rename_link, "link_b", &roots).unwrap();
        assert!(fs::symlink_metadata(&renamed_link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(fs::symlink_metadata(&rename_link).is_err());
        assert_eq!(fs::read_to_string(&outside_file).unwrap(), "do-not-touch");
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_workspace_root_is_confined_and_protected() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new().unwrap();
        let real_ws = tmp.path().join("real_ws");
        fs::create_dir(&real_ws).unwrap();
        let ws_link = tmp.path().join("ws_link");
        symlink(&real_ws, &ws_link).unwrap();

        let link_roots = vec![ws_link.clone()];
        let resolved_root = ensure_within_roots(&ws_link, &link_roots).unwrap();
        assert_eq!(resolved_root, fs::canonicalize(&real_ws).unwrap());

        assert!(matches!(
            delete_entry_safe(&ws_link, &link_roots, DeleteMode::Permanent),
            Err(FsOpError::WorkspaceRootProtected(_))
        ));

        let created = create_file_safe(&ws_link, "ok.txt", &link_roots).unwrap();
        assert!(created.is_file());

        // Valid symlinked workspace root with non-existent intermediate directories must resolve
        // cleanly within the canonical workspace root (regression test for #6).
        let canonical_real_ws = fs::canonicalize(&real_ws).unwrap();
        let nested_missing =
            ensure_within_roots(&ws_link.join("nonexistent").join("file.txt"), &link_roots)
                .unwrap();
        assert_eq!(
            nested_missing,
            canonical_real_ws.join("nonexistent").join("file.txt")
        );

        // An external symlink pointing to `real_ws` is NOT inside `allowed_roots = [real_ws]`.
        let external_link = tmp.path().join("external_link_to_ws");
        symlink(&real_ws, &external_link).unwrap();
        assert!(matches!(
            delete_entry_safe(&external_link, &[real_ws], DeleteMode::Permanent),
            Err(FsOpError::OutsideWorkspaceRoots(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn case_sensitive_fs_refuses_case_collision_with_distinct_file() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().to_path_buf();
        let roots = vec![root.clone()];

        let lower = create_file_safe(&root, "readme.md", &roots).unwrap();
        fs::write(&lower, "lower").unwrap();

        // Only run this assertion if the underlying filesystem is actually case-sensitive.
        if let Ok(upper) = create_file_safe(&root, "README.md", &roots) {
            fs::write(&upper, "upper").unwrap();
            assert!(matches!(
                rename_entry_safe(&lower, "README.md", &roots),
                Err(FsOpError::AlreadyExists(_))
            ));
            assert_eq!(fs::read_to_string(&lower).unwrap(), "lower");
            assert_eq!(fs::read_to_string(&upper).unwrap(), "upper");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn delete_trash_uses_xdg_trash_and_reports_unavailable_on_broken_trash() {
        use std::ffi::OsString;
        use std::os::unix::fs::symlink;
        use std::sync::Mutex;

        static ENV_LOCK: Mutex<()> = Mutex::new(());
        struct EnvGuard {
            prev: Option<OsString>,
        }
        impl Drop for EnvGuard {
            fn drop(&mut self) {
                match &self.prev {
                    Some(v) => std::env::set_var("XDG_DATA_HOME", v),
                    None => std::env::remove_var("XDG_DATA_HOME"),
                }
            }
        }

        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvGuard {
            prev: std::env::var_os("XDG_DATA_HOME"),
        };

        // Keep workspace and isolated XDG_DATA_HOME under the same parent temp dir
        // so both reside on the same filesystem mount.
        let tmp = TempDir::new().unwrap();
        let xdg_data = tmp.path().join("xdg_data");
        fs::create_dir(&xdg_data).unwrap();
        std::env::set_var("XDG_DATA_HOME", &xdg_data);

        let root = tmp.path().join("workspace");
        fs::create_dir(&root).unwrap();
        let roots = vec![root.clone()];

        // 1. Trashing a regular file moves it to `<xdg_data>/Trash/files`.
        let file = create_file_safe(&root, "trash_me.txt", &roots).unwrap();
        fs::write(&file, "hello trash").unwrap();
        delete_entry_safe(&file, &roots, DeleteMode::Trash).unwrap();
        assert!(!file.exists());
        assert!(xdg_data
            .join("Trash")
            .join("files")
            .join("trash_me.txt")
            .is_file());
        assert!(xdg_data
            .join("Trash")
            .join("info")
            .join("trash_me.txt.trashinfo")
            .is_file());

        // 2. Trashing a symlink moves only the symlink and keeps the target directory intact.
        let outside_dir = tmp.path().join("outside_target");
        fs::create_dir(&outside_dir).unwrap();
        let outside_file = outside_dir.join("keep.txt");
        fs::write(&outside_file, "safe").unwrap();
        let sym = root.join("sym_to_outside");
        symlink(&outside_dir, &sym).unwrap();
        delete_entry_safe(&sym, &roots, DeleteMode::Trash).unwrap();
        assert!(fs::symlink_metadata(&sym).is_err());
        assert!(outside_dir.is_dir());
        assert_eq!(fs::read_to_string(&outside_file).unwrap(), "safe");

        // 3. When the trash location is invalid (a regular file blocks creating `Trash/`),
        //    `DeleteMode::Trash` returns `TrashUnavailable` and preserves the file.
        let broken_xdg = tmp.path().join("not_a_dir");
        fs::write(&broken_xdg, "blocker").unwrap();
        std::env::set_var("XDG_DATA_HOME", &broken_xdg);

        let survivor = create_file_safe(&root, "survivor.txt", &roots).unwrap();
        fs::write(&survivor, "still here").unwrap();
        assert!(matches!(
            delete_entry_safe(&survivor, &roots, DeleteMode::Trash),
            Err(FsOpError::TrashUnavailable(_))
        ));
        assert_eq!(fs::read_to_string(&survivor).unwrap(), "still here");
    }
}
