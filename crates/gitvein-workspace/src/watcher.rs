//! Debounced active-workspace filesystem and `.git` watcher with `inotify` fallback protection.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use async_channel::{Receiver, Sender, TrySendError};
use gitvein_config::ResolvedRoot;
use notify::{RecursiveMode, Watcher};
use notify_debouncer_mini::{new_debouncer, DebounceEventResult, DebouncedEventBatch, Debouncer};
use tracing::{debug, warn};

use crate::{resolve_repo_for_canonical_path, DiscoveredRepo, RepoId};

/// Above this estimated directory count, proactively fall back to `.git`-only watching
/// to avoid exhausting Linux `fs.inotify.max_user_watches`.
pub const DEFAULT_MAX_WATCH_DIRS: usize = 8_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchMode {
    /// Full recursive watch on workspace roots + `.git` metadata.
    Full,
    /// Degraded mode: only watch each discovered repo's `.git` key metadata files/dirs.
    GitOnlyFallback,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchSignal {
    /// One or more repositories changed `HEAD`, `refs/`, `packed-refs`, `index`, or `stash`.
    GitMetaChanged { repo_ids: Vec<RepoId> },
    /// Working tree files inside one or more repositories changed.
    WorktreeChanged {
        repo_ids: Vec<RepoId>,
        paths: Vec<PathBuf>,
    },
    /// Directory entries changed; refresh affected parent directories.
    TreeChanged { parent_dirs: Vec<PathBuf> },
    /// Currently open editor documents were modified on disk.
    OpenFileModified { paths: Vec<PathBuf> },
}

struct ActiveWatchState {
    debouncer: Debouncer<notify::RecommendedWatcher>,
    watched_paths: HashMap<PathBuf, RecursiveMode>,
    watched_dir_count: usize,
    max_watch_dirs: usize,
}

#[derive(Debug, Default)]
struct OpenFilesShared {
    version: u64,
    paths: Vec<PathBuf>,
    already_canonical: bool,
}

pub struct WorkspaceWatcher {
    state: Mutex<ActiveWatchState>,
    tx: Sender<WatchSignal>,
    pub receiver: Receiver<WatchSignal>,
    pub mode: WatchMode,
    open_files: Arc<RwLock<OpenFilesShared>>,
    open_files_version: Arc<AtomicU64>,
    overflow: Arc<AtomicBool>,
    exclude_dirs: HashSet<String>,
    roots: Vec<PathBuf>,
    repos: Vec<DiscoveredRepo>,
}

impl WorkspaceWatcher {
    /// Starts watching the active workspace with a `debounce_ms` window (default 250ms).
    /// Automatically degrades to `WatchMode::GitOnlyFallback` if directory count exceeds
    /// `DEFAULT_MAX_WATCH_DIRS` or if registering recursive watches hits `ENOSPC` / `MaxFilesWatch`.
    pub fn start(
        roots: &[ResolvedRoot],
        repos: Vec<DiscoveredRepo>,
        exclude_dirs: Vec<String>,
        debounce_ms: u64,
    ) -> Result<Self, notify::Error> {
        Self::start_with_max_watch_dirs(
            roots,
            repos,
            exclude_dirs,
            debounce_ms,
            DEFAULT_MAX_WATCH_DIRS,
        )
    }

    fn start_with_max_watch_dirs(
        roots: &[ResolvedRoot],
        repos: Vec<DiscoveredRepo>,
        exclude_dirs: Vec<String>,
        debounce_ms: u64,
        max_watch_dirs: usize,
    ) -> Result<Self, notify::Error> {
        let (tx, rx) = async_channel::bounded(256);
        let tx_cb = tx.clone();
        let open_files: Arc<RwLock<OpenFilesShared>> =
            Arc::new(RwLock::new(OpenFilesShared::default()));
        let open_files_cb = Arc::clone(&open_files);
        let open_files_version = Arc::new(AtomicU64::new(0));
        let open_files_ver_cb = Arc::clone(&open_files_version);
        let overflow = Arc::new(AtomicBool::new(false));
        let overflow_cb = Arc::clone(&overflow);
        let exclude_set: HashSet<String> = exclude_dirs.into_iter().collect();
        let exclude_set_for_cb = exclude_set.clone();
        let repos_cb = repos.clone();

        let roots_cb: Vec<PathBuf> = roots
            .iter()
            .map(|r| fs::canonicalize(&r.path).unwrap_or_else(|_| r.path.clone()))
            .collect();
        let roots_for_cb = roots_cb.clone();

        let mut cached_open_version = 0u64;
        let mut cached_open_files: HashSet<PathBuf> = HashSet::new();

        let mut debouncer = new_debouncer(
            Duration::from_millis(debounce_ms.max(20)),
            move |res: DebounceEventResult| match res {
                Ok(DebouncedEventBatch::Events(events)) => {
                    let paths: Vec<PathBuf> = events.into_iter().map(|e| e.path).collect();
                    if open_files_ver_cb.load(Ordering::Acquire) != cached_open_version {
                        let snapshot = open_files_cb
                            .read()
                            .map(|g| (g.version, g.paths.clone(), g.already_canonical))
                            .ok();
                        if let Some((ver, raw_paths, already_canonical)) = snapshot {
                            cached_open_files.clear();
                            if already_canonical {
                                cached_open_files.extend(raw_paths);
                            } else {
                                for p in raw_paths {
                                    let canonical = fs::canonicalize(&p).unwrap_or(p);
                                    cached_open_files.insert(canonical);
                                }
                            }
                            cached_open_version = ver;
                        }
                    }
                    let signals = classify_watch_batch(
                        &paths,
                        &roots_for_cb,
                        &repos_cb,
                        &exclude_set_for_cb,
                        &cached_open_files,
                    );
                    dispatch_watch_signals(&tx_cb, signals, &repos_cb, &roots_for_cb, &overflow_cb);
                }
                Ok(DebouncedEventBatch::Rescan) => {
                    overflow_cb.store(false, Ordering::Release);
                    emit_rescan_signals(&tx_cb, &repos_cb, &roots_for_cb, &overflow_cb);
                }
                Ok(_) => {}
                Err(err) => {
                    warn!("workspace watcher error: {err}");
                }
            },
        )?;

        let mut mode = WatchMode::Full;
        let mut watched_paths: HashMap<PathBuf, RecursiveMode> = HashMap::new();
        let mut watched_dir_count = 0usize;

        match plan_filtered_watches_counted(&roots_cb, &exclude_set, max_watch_dirs) {
            None => {
                warn!(
                    limit = max_watch_dirs,
                    "workspace exceeds watch dir threshold; using git-only fallback"
                );
                mode = WatchMode::GitOnlyFallback;
            }
            Some((watch_entries, dir_count)) => {
                let mut full_ok = true;
                for (path, rec_mode) in watch_entries {
                    if let Err(err) = debouncer.watcher().watch(&path, rec_mode) {
                        warn!(
                            path = %path.display(),
                            "watch failed ({err}); falling back to git-only watch"
                        );
                        full_ok = false;
                        break;
                    }
                    watched_paths.insert(path, rec_mode);
                }
                if !full_ok {
                    for p in watched_paths.keys() {
                        let _ = debouncer.watcher().unwatch(p);
                    }
                    watched_paths.clear();
                    mode = WatchMode::GitOnlyFallback;
                } else {
                    watched_dir_count = dir_count;
                }
            }
        }

        if mode == WatchMode::GitOnlyFallback {
            register_git_only_watches(debouncer.watcher(), &repos);
        } else {
            // Ensure every discovered repo's real `git_dir` (including out-of-tree worktrees/submodules)
            // has its key metadata watched without watching `.git/objects`.
            register_git_only_watches(debouncer.watcher(), &repos);
        }

        debug!(?mode, repo_count = repos.len(), "workspace watcher started");

        Ok(Self {
            state: Mutex::new(ActiveWatchState {
                debouncer,
                watched_paths,
                watched_dir_count,
                max_watch_dirs,
            }),
            tx,
            receiver: rx,
            mode,
            open_files,
            open_files_version,
            overflow,
            exclude_dirs: exclude_set,
            roots: roots_cb,
            repos,
        })
    }

    /// Updates the set of currently open editor file paths so disk modifications trigger
    /// `WatchSignal::OpenFileModified`.
    ///
    /// Performs **zero disk I/O** on the caller thread; non-canonical paths are canonicalized
    /// lazily on the background watcher thread when events arrive.
    pub fn set_open_files(&self, paths: impl IntoIterator<Item = PathBuf>) {
        self.update_open_files(paths, false);
    }

    /// Updates the set of currently open editor file paths when all entries are already
    /// canonicalized (e.g., from `DockManager::open_document_paths`), avoiding disk I/O
    /// on both the caller thread and the background watcher thread.
    pub fn set_open_files_canonical(&self, paths: impl IntoIterator<Item = PathBuf>) {
        self.update_open_files(paths, true);
    }

    fn update_open_files(&self, paths: impl IntoIterator<Item = PathBuf>, already_canonical: bool) {
        if let Ok(mut guard) = self.open_files.write() {
            let next_ver = guard.version.wrapping_add(1).max(1);
            guard.version = next_ver;
            guard.paths = paths.into_iter().collect();
            guard.already_canonical = already_canonical;
            self.open_files_version.store(next_ver, Ordering::Release);
        }
    }

    /// Dynamically watches any newly created, non-excluded subdirectories under `parent_dirs`
    /// that are currently watched with `RecursiveMode::NonRecursive`.
    /// Respects `DEFAULT_MAX_WATCH_DIRS` and `exclude_dirs`, and is a no-op in `GitOnlyFallback` mode.
    /// Returns the number of newly registered watch entries.
    pub fn watch_new_subdirs(&self, parent_dirs: &[PathBuf]) -> usize {
        if self.mode == WatchMode::GitOnlyFallback {
            return 0;
        }
        let Ok(mut state) = self.state.lock() else {
            return 0;
        };

        let mut added = 0usize;
        for raw_parent in parent_dirs {
            let parent = fs::canonicalize(raw_parent).unwrap_or_else(|_| raw_parent.clone());
            if state.watched_paths.get(&parent) != Some(&RecursiveMode::NonRecursive) {
                continue;
            }
            let Ok(entries) = fs::read_dir(&parent) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if !ft.is_dir() {
                    continue;
                }
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if name_str == ".git" || self.exclude_dirs.contains(name_str.as_ref()) {
                    continue;
                }
                let child = fs::canonicalize(entry.path()).unwrap_or_else(|_| entry.path());
                if state.watched_paths.contains_key(&child) {
                    continue;
                }

                let remaining = state.max_watch_dirs.saturating_sub(state.watched_dir_count);
                if remaining == 0 {
                    warn!(
                        limit = state.max_watch_dirs,
                        path = %child.display(),
                        "skipping dynamic watch for new subdir: watch dir limit reached"
                    );
                    break;
                }

                let Some((plan, dir_count)) = plan_filtered_watches_counted(
                    std::slice::from_ref(&child),
                    &self.exclude_dirs,
                    remaining,
                ) else {
                    warn!(
                        limit = state.max_watch_dirs,
                        path = %child.display(),
                        "skipping dynamic watch for new subdir: exceeds watch dir limit"
                    );
                    continue;
                };

                let mut registered_any = false;
                for (watch_path, rec_mode) in plan {
                    if state.watched_paths.contains_key(&watch_path) {
                        continue;
                    }
                    match state.debouncer.watcher().watch(&watch_path, rec_mode) {
                        Ok(()) => {
                            state.watched_paths.insert(watch_path, rec_mode);
                            added += 1;
                            registered_any = true;
                        }
                        Err(err) => {
                            warn!(
                                path = %watch_path.display(),
                                "failed to dynamically watch new subdir: {err}"
                            );
                        }
                    }
                }
                if registered_any {
                    state.watched_dir_count = state.watched_dir_count.saturating_add(dir_count);
                }
            }
        }
        added
    }

    /// Returns true if a previous batch overflowed the signal channel and a rescan is pending.
    pub fn has_pending_overflow(&self) -> bool {
        self.overflow.load(Ordering::Acquire)
    }

    /// Emits a coalesced rescan immediately if a prior batch overflowed the channel.
    /// Returns true if a rescan was emitted without overflowing.
    pub fn flush_overflow_if_needed(&self) -> bool {
        if self.overflow.swap(false, Ordering::AcqRel) {
            return emit_rescan_signals(&self.tx, &self.repos, &self.roots, &self.overflow);
        }
        false
    }
}

fn emit_rescan_signals(
    tx: &Sender<WatchSignal>,
    repos: &[DiscoveredRepo],
    roots: &[PathBuf],
    overflow: &AtomicBool,
) -> bool {
    let mut all_sent = true;
    if !repos.is_empty() {
        match tx.try_send(WatchSignal::GitMetaChanged {
            repo_ids: repos.iter().map(|r| r.id.clone()).collect(),
        }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                overflow.store(true, Ordering::Release);
                all_sent = false;
            }
            Err(TrySendError::Closed(_)) => return false,
        }
    }
    if !roots.is_empty() {
        match tx.try_send(WatchSignal::TreeChanged {
            parent_dirs: roots.to_vec(),
        }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                overflow.store(true, Ordering::Release);
                all_sent = false;
            }
            Err(TrySendError::Closed(_)) => return false,
        }
    }
    all_sent
}

fn dispatch_watch_signals(
    tx: &Sender<WatchSignal>,
    signals: Vec<WatchSignal>,
    repos: &[DiscoveredRepo],
    roots: &[PathBuf],
    overflow: &AtomicBool,
) {
    if overflow.swap(false, Ordering::AcqRel) && !emit_rescan_signals(tx, repos, roots, overflow) {
        return;
    }

    for sig in signals {
        match tx.try_send(sig) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                overflow.store(true, Ordering::Release);
                warn!("workspace watcher channel full; scheduling coalesced rescan");
                break;
            }
            Err(TrySendError::Closed(_)) => break,
        }
    }
}

fn register_git_only_watches(watcher: &mut dyn Watcher, repos: &[DiscoveredRepo]) {
    for repo in repos {
        if !repo.git_dir.exists() {
            continue;
        }
        let _ = watcher.watch(&repo.git_dir, RecursiveMode::NonRecursive);
        let refs_dir = repo.git_dir.join("refs");
        if refs_dir.exists() {
            let _ = watcher.watch(&refs_dir, RecursiveMode::Recursive);
        }
    }
}

/// Plans watches across `roots` while completely skipping `.git` and `exclude_dirs`
/// (e.g. `node_modules`, `target`, `dev-data`) so excluded subtrees never consume `inotify` watches.
/// Returns `None` if the number of non-excluded directories exceeds `limit`.
#[cfg(test)]
fn plan_filtered_watches(
    roots: &[PathBuf],
    exclude_dirs: &HashSet<String>,
    limit: usize,
) -> Option<Vec<(PathBuf, RecursiveMode)>> {
    plan_filtered_watches_counted(roots, exclude_dirs, limit).map(|(plan, _)| plan)
}

fn plan_filtered_watches_counted(
    roots: &[PathBuf],
    exclude_dirs: &HashSet<String>,
    limit: usize,
) -> Option<(Vec<(PathBuf, RecursiveMode)>, usize)> {
    fn walk_dir(
        dir: &Path,
        exclude_dirs: &HashSet<String>,
        limit: usize,
        dir_count: &mut usize,
        out: &mut Vec<(PathBuf, RecursiveMode)>,
    ) -> Option<bool> {
        *dir_count += 1;
        if *dir_count > limit {
            return None;
        }

        let Ok(entries) = fs::read_dir(dir) else {
            return Some(false);
        };

        let mut has_excluded_child = false;
        let mut child_dirs: Vec<PathBuf> = Vec::new();
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str == ".git" || exclude_dirs.contains(name_str.as_ref()) {
                has_excluded_child = true;
                continue;
            }
            child_dirs.push(entry.path());
        }

        let mut child_entries: Vec<(PathBuf, RecursiveMode)> = Vec::new();
        let mut any_descendant_excluded = has_excluded_child;
        for child in child_dirs {
            let child_has_excl =
                walk_dir(&child, exclude_dirs, limit, dir_count, &mut child_entries)?;
            if child_has_excl {
                any_descendant_excluded = true;
            }
        }

        if any_descendant_excluded {
            out.push((dir.to_path_buf(), RecursiveMode::NonRecursive));
            out.extend(child_entries);
        } else {
            // Entire subtree is free of `.git` and excluded directories: watch recursively in one call.
            out.push((dir.to_path_buf(), RecursiveMode::Recursive));
        }

        Some(any_descendant_excluded)
    }

    let mut dir_count = 0usize;
    let mut plan = Vec::new();
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        walk_dir(root, exclude_dirs, limit, &mut dir_count, &mut plan)?;
    }
    Some((plan, dir_count))
}

/// Pure function that filters noise and classifies a debounced batch of changed paths
/// into typed `WatchSignal` values.
pub fn classify_watch_batch(
    paths: &[PathBuf],
    roots: &[PathBuf],
    repos: &[DiscoveredRepo],
    exclude_dirs: &HashSet<String>,
    open_files: &HashSet<PathBuf>,
) -> Vec<WatchSignal> {
    let mut git_meta_repos: BTreeSet<RepoId> = BTreeSet::new();
    let mut worktree_repos: BTreeSet<RepoId> = BTreeSet::new();
    let mut worktree_paths: BTreeSet<PathBuf> = BTreeSet::new();
    let mut tree_parents: BTreeSet<PathBuf> = BTreeSet::new();
    let mut open_modified: BTreeSet<PathBuf> = BTreeSet::new();

    for raw_path in paths {
        if should_ignore_watch_path(raw_path, roots, repos, exclude_dirs) {
            continue;
        }

        if let Some(repo_id) = match_git_meta_repo(raw_path, repos) {
            git_meta_repos.insert(repo_id);
            continue;
        }

        // Ignore any other path inside a `.git` directory or linked `git_dir` that isn't a tracked metadata signal.
        if is_inside_git_dir(raw_path, roots, repos) {
            continue;
        }

        let canonical = fs::canonicalize(raw_path).unwrap_or_else(|_| raw_path.clone());
        if open_files.contains(&canonical) || open_files.contains(raw_path) {
            open_modified.insert(canonical.clone());
        }

        if let Some(repo_id) = resolve_repo_for_canonical_path(repos, &canonical) {
            worktree_repos.insert(repo_id);
            worktree_paths.insert(canonical.clone());
        }

        if let Some(parent) = canonical.parent() {
            tree_parents.insert(parent.to_path_buf());
        }
    }

    let mut signals = Vec::new();
    if !git_meta_repos.is_empty() {
        signals.push(WatchSignal::GitMetaChanged {
            repo_ids: git_meta_repos.into_iter().collect(),
        });
    }
    if !worktree_repos.is_empty() {
        signals.push(WatchSignal::WorktreeChanged {
            repo_ids: worktree_repos.into_iter().collect(),
            paths: worktree_paths.into_iter().collect(),
        });
    }
    if !tree_parents.is_empty() {
        signals.push(WatchSignal::TreeChanged {
            parent_dirs: tree_parents.into_iter().collect(),
        });
    }
    if !open_modified.is_empty() {
        signals.push(WatchSignal::OpenFileModified {
            paths: open_modified.into_iter().collect(),
        });
    }
    signals
}

/// Checks whether a filesystem watch event path should be dropped as noise.
/// Importantly, `exclude_dirs` is checked ONLY against path components *relative* to the
/// workspace root so workspaces living under ancestor directories named e.g. `/tmp`, `build`,
/// or `vendor` never have their events dropped.
pub fn should_ignore_watch_path(
    path: &Path,
    roots: &[PathBuf],
    repos: &[DiscoveredRepo],
    exclude_dirs: &HashSet<String>,
) -> bool {
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        if name.ends_with(".lock") {
            return true;
        }
    }

    // Check inside any known repo `git_dir` (handles normal `.git`, worktrees, and submodules).
    for repo in repos {
        if let Ok(rel_git) = path.strip_prefix(&repo.git_dir) {
            for comp in rel_git.components() {
                let s = comp.as_os_str().to_string_lossy();
                if s == "objects" || s == "logs" {
                    return true;
                }
            }
            return false;
        }
    }

    // Strip the longest matching workspace root so ancestor components above the root are never excluded.
    let rel_path = roots
        .iter()
        .filter_map(|r| path.strip_prefix(r).ok())
        .min_by_key(|rel| rel.components().count())
        .unwrap_or(path);

    let mut saw_git = false;
    for comp in rel_path.components() {
        let s = comp.as_os_str().to_string_lossy();
        if s == ".git" {
            saw_git = true;
            continue;
        }
        if saw_git {
            if s == "objects" || s == "logs" {
                return true;
            }
        } else if exclude_dirs.contains(s.as_ref()) {
            return true;
        }
    }
    false
}

fn is_inside_git_dir(path: &Path, roots: &[PathBuf], repos: &[DiscoveredRepo]) -> bool {
    if repos.iter().any(|r| path.starts_with(&r.git_dir)) {
        return true;
    }
    let rel = roots
        .iter()
        .filter_map(|r| path.strip_prefix(r).ok())
        .min_by_key(|rel| rel.components().count())
        .unwrap_or(path);
    rel.components()
        .any(|c| c.as_os_str() == std::ffi::OsStr::new(".git"))
}

fn match_git_meta_repo(path: &Path, repos: &[DiscoveredRepo]) -> Option<RepoId> {
    for repo in repos {
        if let Ok(rel) = path.strip_prefix(&repo.git_dir) {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if is_relevant_git_meta_rel(&rel_str) {
                return Some(repo.id.clone());
            }
        }
    }
    None
}

fn is_relevant_git_meta_rel(rel: &str) -> bool {
    rel == "HEAD"
        || rel == "index"
        || rel == "packed-refs"
        || rel == "MERGE_HEAD"
        || rel == "REBASE_HEAD"
        || rel == "CHERRY_PICK_HEAD"
        || rel == "ORIG_HEAD"
        || rel == "refs"
        || rel.starts_with("refs/")
}

/// Helper to spawn a forwarding task if callers want a custom channel.
pub fn forward_signal(tx: &Sender<WatchSignal>, signal: WatchSignal) {
    let _ = tx.try_send(signal);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RepoKind;
    use tempfile::tempdir;

    #[test]
    fn watcher_debounce_and_lockfile_filter() {
        let dir = tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let git_dir = root.join(".git");
        fs::create_dir_all(git_dir.join("objects/ab")).unwrap();
        fs::create_dir_all(git_dir.join("refs/heads")).unwrap();
        fs::create_dir_all(git_dir.join("logs")).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::create_dir_all(root.join("tmp/cache")).unwrap();
        let src_file = root.join("main.rs");
        fs::write(&src_file, "fn main() {}").unwrap();

        let repo_id = RepoId::from_canonical_path(&root);
        let repos = vec![DiscoveredRepo {
            id: repo_id.clone(),
            name: "demo".into(),
            root_path: root.clone(),
            git_dir: git_dir.clone(),
            kind: RepoKind::Normal,
            parent_repo: None,
        }];
        // Explicitly use the full DEFAULT_EXCLUDE_DIRS (which includes "tmp", "vendor", "build")
        // even though tempdir() lives under `/tmp` on Linux!
        let excludes: HashSet<String> = gitvein_config::DEFAULT_EXCLUDE_DIRS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let open: HashSet<PathBuf> = [src_file.clone()].into_iter().collect();
        let roots_vec = vec![root.clone()];

        // Noise events inside workspace must be completely ignored
        let noise_batch = vec![
            git_dir.join("index.lock"),
            git_dir.join("objects/ab/123456"),
            git_dir.join("logs/HEAD"),
            root.join("node_modules/pkg/index.js"),
            root.join("tmp/cache/scratch.txt"),
        ];
        assert!(
            classify_watch_batch(&noise_batch, &roots_vec, &repos, &excludes, &open).is_empty()
        );

        // Real signals under `/tmp/...` must NOT be dropped by ancestor `"tmp"` component
        let real_batch = vec![
            git_dir.join("HEAD"),
            git_dir.join("refs/heads/main"),
            src_file.clone(),
        ];
        let signals = classify_watch_batch(&real_batch, &roots_vec, &repos, &excludes, &open);
        assert!(signals.iter().any(|s| matches!(
            s,
            WatchSignal::GitMetaChanged { repo_ids } if repo_ids == std::slice::from_ref(&repo_id)
        )));
        assert!(signals.iter().any(|s| matches!(
            s,
            WatchSignal::WorktreeChanged { repo_ids, .. } if repo_ids == std::slice::from_ref(&repo_id)
        )));
        assert!(signals.iter().any(|s| matches!(
            s,
            WatchSignal::OpenFileModified { paths } if paths == std::slice::from_ref(&src_file)
        )));

        // Verify filtered watch plan excludes `node_modules`, `tmp`, and `.git`
        let plan = plan_filtered_watches(&roots_vec, &excludes, DEFAULT_MAX_WATCH_DIRS).unwrap();
        assert!(!plan.iter().any(|(p, _)| {
            p.ends_with("node_modules") || p.ends_with("tmp") || p.ends_with(".git")
        }));

        // Live debouncer coalesces rapid writes into a single batch with full DEFAULT_EXCLUDE_DIRS
        let resolved = vec![ResolvedRoot {
            path: root.clone(),
            display_name: "demo".into(),
        }];
        let default_excludes: Vec<String> = gitvein_config::DEFAULT_EXCLUDE_DIRS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let watcher = WorkspaceWatcher::start(&resolved, repos, default_excludes, 100).unwrap();
        watcher.set_open_files([src_file.clone()]);

        // Rapid burst of writes
        for i in 0..5 {
            fs::write(&src_file, format!("fn main() {{ /* {i} */ }}")).unwrap();
        }
        // Wait up to 2s for debounced signal
        let mut got_open = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            if let Ok(sig) = watcher.receiver.try_recv() {
                if matches!(sig, WatchSignal::OpenFileModified { .. }) {
                    got_open = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            got_open,
            "expected OpenFileModified signal from live debouncer"
        );
    }

    #[test]
    fn channel_overflow_triggers_coalesced_rescan_on_next_batch() {
        let dir = tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let repo_id = RepoId::from_canonical_path(&root);
        let repos = vec![DiscoveredRepo {
            id: repo_id.clone(),
            name: "demo".into(),
            root_path: root.clone(),
            git_dir: root.join(".git"),
            kind: RepoKind::Normal,
            parent_repo: None,
        }];
        let roots = vec![root.clone()];

        // Tiny channel of capacity 2 to deterministically trigger TrySendError::Full
        let (tx, rx) = async_channel::bounded(2);
        let overflow = AtomicBool::new(false);

        // Send 3 signals into a capacity-2 channel -> 3rd overflows and sets flag
        let burst = vec![
            WatchSignal::TreeChanged {
                parent_dirs: vec![root.join("a")],
            },
            WatchSignal::TreeChanged {
                parent_dirs: vec![root.join("b")],
            },
            WatchSignal::TreeChanged {
                parent_dirs: vec![root.join("c")],
            },
        ];
        dispatch_watch_signals(&tx, burst, &repos, &roots, &overflow);
        assert!(overflow.load(Ordering::Acquire));

        // Drain the 2 earlier signals
        assert!(rx.try_recv().is_ok());
        assert!(rx.try_recv().is_ok());
        assert!(rx.try_recv().is_err());

        // Next batch emits the coalesced rescan (GitMetaChanged for all repos + TreeChanged for roots)
        dispatch_watch_signals(&tx, Vec::new(), &repos, &roots, &overflow);
        assert!(!overflow.load(Ordering::Acquire));

        let sig1 = rx.try_recv().expect("expected GitMetaChanged rescan");
        let sig2 = rx.try_recv().expect("expected TreeChanged rescan");
        assert_eq!(
            sig1,
            WatchSignal::GitMetaChanged {
                repo_ids: vec![repo_id],
            }
        );
        assert_eq!(
            sig2,
            WatchSignal::TreeChanged {
                parent_dirs: vec![root],
            }
        );
    }

    #[test]
    fn dynamic_subdir_watching_registers_new_non_excluded_dirs() {
        let dir = tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let git_dir = root.join(".git");
        fs::create_dir_all(git_dir.join("refs/heads")).unwrap();
        fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();

        let repo_id = RepoId::from_canonical_path(&root);
        let repos = vec![DiscoveredRepo {
            id: repo_id,
            name: "demo".into(),
            root_path: root.clone(),
            git_dir,
            kind: RepoKind::Normal,
            parent_repo: None,
        }];
        let resolved = vec![ResolvedRoot {
            path: root.clone(),
            display_name: "demo".into(),
        }];
        let excludes = vec!["node_modules".to_string(), "target".to_string()];

        // Because `root` has `.git`, `root` is watched with RecursiveMode::NonRecursive
        let watcher =
            WorkspaceWatcher::start(&resolved, repos.clone(), excludes.clone(), 80).unwrap();
        assert_eq!(watcher.mode, WatchMode::Full);

        // Excluded subdir must NOT be watched
        let excluded_dir = root.join("target");
        fs::create_dir_all(&excluded_dir).unwrap();
        assert_eq!(watcher.watch_new_subdirs(std::slice::from_ref(&root)), 0);

        // New non-excluded subdir IS dynamically watched
        let new_pkg = root.join("new_pkg");
        fs::create_dir_all(&new_pkg).unwrap();
        assert_eq!(watcher.watch_new_subdirs(std::slice::from_ref(&root)), 1);
        // Calling again is idempotent (already watched)
        assert_eq!(watcher.watch_new_subdirs(std::slice::from_ref(&root)), 0);

        // Writing inside the dynamically watched subdir produces a live signal
        let new_file = new_pkg.join("lib.rs");
        fs::write(&new_file, "pub fn hi() {}\n").unwrap();
        let mut got_signal = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            if let Ok(sig) = watcher.receiver.try_recv() {
                if matches!(
                    sig,
                    WatchSignal::WorktreeChanged { .. } | WatchSignal::TreeChanged { .. }
                ) {
                    got_signal = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            got_signal,
            "expected watch signal from dynamically watched subdir"
        );

        // In GitOnlyFallback mode (triggered by tiny max_watch_dirs = 0), watch_new_subdirs is a no-op
        let fallback_watcher = WorkspaceWatcher::start_with_max_watch_dirs(
            &resolved,
            repos.clone(),
            excludes.clone(),
            80,
            0,
        )
        .unwrap();
        assert_eq!(fallback_watcher.mode, WatchMode::GitOnlyFallback);
        let another = root.join("another_pkg");
        fs::create_dir_all(&another).unwrap();
        assert_eq!(
            fallback_watcher.watch_new_subdirs(std::slice::from_ref(&root)),
            0
        );

        // Respects max_watch_dirs budget when adding new subdirs dynamically
        // Currently root has 2 non-excluded subdirs (new_pkg, another_pkg) + root itself = 3 dirs.
        let capped_watcher =
            WorkspaceWatcher::start_with_max_watch_dirs(&resolved, repos, excludes, 80, 3).unwrap();
        assert_eq!(capped_watcher.mode, WatchMode::Full);
        let over_cap_dir = root.join("over_cap_pkg");
        fs::create_dir_all(&over_cap_dir).unwrap();
        assert_eq!(
            capped_watcher.watch_new_subdirs(std::slice::from_ref(&root)),
            0
        );
    }

    #[test]
    fn set_open_files_canonical_and_lazy_non_canonical_both_emit_open_file_modified() {
        let dir = tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let file_a = root.join("a.rs");
        let file_b = root.join("b.rs");
        fs::write(&file_a, "fn a() {}\n").unwrap();
        fs::write(&file_b, "fn b() {}\n").unwrap();

        let resolved = vec![ResolvedRoot {
            path: root.clone(),
            display_name: "demo".into(),
        }];
        let watcher = WorkspaceWatcher::start(&resolved, Vec::new(), Vec::new(), 60).unwrap();

        // 1. Pre-canonicalized fast path
        watcher.set_open_files_canonical([file_a.clone()]);
        fs::write(&file_a, "fn a() { /* updated */ }\n").unwrap();

        let mut got_a = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            if let Ok(WatchSignal::OpenFileModified { paths }) = watcher.receiver.try_recv() {
                if paths.contains(&file_a) {
                    got_a = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            got_a,
            "expected OpenFileModified via set_open_files_canonical"
        );

        // 2. Non-canonical path (with `..` segment) is canonicalized lazily on the watcher thread
        fs::create_dir_all(root.join("sub_dir")).unwrap();
        let non_canonical_b = root.join("sub_dir/../b.rs");
        watcher.set_open_files([non_canonical_b]);
        fs::write(&file_b, "fn b() { /* updated */ }\n").unwrap();

        let mut got_b = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            if let Ok(WatchSignal::OpenFileModified { paths }) = watcher.receiver.try_recv() {
                if paths.contains(&file_b) {
                    got_b = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            got_b,
            "expected OpenFileModified via lazy background canonicalization in set_open_files"
        );
    }
}
