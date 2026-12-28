//! Pure formatting, navigation-index, author-dedup, and revision-resolution helpers for `GitGraphView`.

use std::collections::HashSet;

use gitvein_config::Locale;
use gitvein_git::{FileChangeKind, RepoAuthor, UNCOMMITTED_HASH, WORKING_TREE_REVISION};
use jiff::{tz::TimeZone, Timestamp};

use super::GraphNavAction;

pub(super) fn compute_nav_target_index(
    current: Option<usize>,
    total: usize,
    action: GraphNavAction,
    page_step: usize,
) -> Option<usize> {
    if total == 0 {
        return None;
    }
    let last = total - 1;
    let step = page_step.max(1);
    let next = match action {
        GraphNavAction::Up => current.map_or(0, |i| i.saturating_sub(1)),
        GraphNavAction::Down => current.map_or(0, |i| i.saturating_add(1).min(last)),
        GraphNavAction::Home => 0,
        GraphNavAction::End => last,
        GraphNavAction::PageUp => current.map_or(0, |i| i.saturating_sub(step)),
        GraphNavAction::PageDown => current.map_or(0, |i| i.saturating_add(step).min(last)),
    };
    Some(next.min(last))
}

pub(super) fn step_hunk_index(current: Option<usize>, total: usize, delta: isize) -> Option<usize> {
    if total == 0 {
        return None;
    }
    if delta >= 0 {
        let step = delta as usize;
        Some(match current {
            Some(idx) => (idx.min(total - 1) + step) % total,
            None => 0,
        })
    } else {
        let step = delta.unsigned_abs() % total;
        Some(match current {
            Some(idx) => (idx.min(total - 1) + total - step) % total,
            None => total - 1,
        })
    }
}

/// Resolves the concrete commit revision eligible for "Open File at Revision":
/// returns `None` for uncommitted working tree, or `to` when comparing two concrete commits.
pub(super) fn resolve_open_revision(
    selected_hash: Option<&str>,
    compare_hash: Option<&str>,
) -> Option<String> {
    let candidate = compare_hash.or(selected_hash)?;
    if candidate.is_empty() || candidate == UNCOMMITTED_HASH || candidate == WORKING_TREE_REVISION {
        None
    } else {
        Some(candidate.to_string())
    }
}

/// Sides of a new-tab file comparison opened from a changed-file row (parent ↔ this commit,
/// or HEAD ↔ live working tree).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileCompareSides {
    pub left_revision: Option<String>,
    pub left_path: String,
    pub right_revision: Option<String>,
    pub right_path: String,
    pub open_live_right: bool,
}

fn is_virtual_revision(hash: &str) -> bool {
    hash.is_empty() || hash == UNCOMMITTED_HASH || hash == WORKING_TREE_REVISION
}

fn concrete_revision(hash: Option<&str>) -> Option<String> {
    let hash = hash.map(str::trim).filter(|h| !h.is_empty())?;
    if is_virtual_revision(hash) {
        None
    } else {
        Some(hash.to_string())
    }
}

/// Picks left/right revisions and paths for a changed file, matching git-graph-rs "view diff in a
/// new tab": added files have no left side, deleted files have no right side, renames use
/// `old_path` on the left.
pub(super) fn resolve_file_compare_sides(
    selected_hash: Option<&str>,
    compare_hash: Option<&str>,
    parents: &[String],
    file_path: &str,
    old_path: &str,
    kind: FileChangeKind,
    disk_exists: bool,
) -> FileCompareSides {
    let left_path = if kind == FileChangeKind::Renamed && !old_path.is_empty() {
        old_path.to_string()
    } else {
        file_path.to_string()
    };
    let right_path = file_path.to_string();

    let (raw_left, raw_right, prefer_live_right) = if let Some(cmp) = compare_hash {
        (selected_hash, Some(cmp), is_virtual_revision(cmp))
    } else if selected_hash.is_some_and(is_virtual_revision) {
        (parents.first().map(String::as_str), None, true)
    } else {
        (parents.first().map(String::as_str), selected_hash, false)
    };

    let mut left_revision = concrete_revision(raw_left);
    let mut right_revision = concrete_revision(raw_right);
    let mut open_live_right = prefer_live_right && disk_exists;

    match kind {
        FileChangeKind::Added | FileChangeKind::Untracked => {
            left_revision = None;
        }
        FileChangeKind::Deleted => {
            right_revision = None;
            open_live_right = false;
        }
        FileChangeKind::Modified | FileChangeKind::Renamed => {}
    }

    if open_live_right {
        right_revision = None;
    }

    FileCompareSides {
        left_revision,
        left_path,
        right_revision,
        right_path,
        open_live_right,
    }
}

/// Deduplicates repository authors by case-insensitive name (keeping first email) while
/// preserving sort order so the Author filter dropdown has clean, unique entries matching
/// `git-graph-core`'s author-name filter semantics.
pub(super) fn dedupe_repo_authors(authors: Vec<RepoAuthor>) -> Vec<RepoAuthor> {
    let mut seen = HashSet::<String>::new();
    let mut out = Vec::with_capacity(authors.len());
    for author in authors {
        let name = author.name.trim();
        if name.is_empty() {
            continue;
        }
        let key = name.to_lowercase();
        if seen.insert(key) {
            out.push(RepoAuthor {
                name: name.to_string(),
                email: author.email.trim().to_string(),
            });
        }
    }
    out
}

pub(super) fn format_author_dropdown_label(author: &RepoAuthor) -> String {
    if author.email.is_empty() {
        author.name.clone()
    } else {
        format!("{} <{}>", author.name, author.email)
    }
}

pub(super) fn short_label(hash: &str) -> String {
    if hash == UNCOMMITTED_HASH {
        "WORK".to_string()
    } else {
        hash.chars().take(7).collect()
    }
}

pub(super) fn format_full_timestamp(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    Timestamp::from_second(ts)
        .ok()
        .map(|t| {
            t.to_zoned_datetime(TimeZone::system())
                .strftime("%a %b %d %Y %H:%M:%S %Z")
                .to_string()
        })
        .unwrap_or_default()
}

pub(super) fn format_timestamp(ts: i64, locale: Locale) -> String {
    if ts <= 0 {
        return String::new();
    }
    let now = Timestamp::now().as_second();
    let diff = now - ts;
    let is_en = locale == Locale::EnUs;
    if (0..60).contains(&diff) {
        return if is_en { "just now" } else { "刚刚" }.to_string();
    }
    if (60..3600).contains(&diff) {
        let mins = diff / 60;
        return if is_en {
            format!("{mins}m ago")
        } else {
            format!("{mins} 分钟前")
        };
    }
    if (3600..86400).contains(&diff) {
        let hrs = diff / 3600;
        return if is_en {
            format!("{hrs}h ago")
        } else {
            format!("{hrs} 小时前")
        };
    }
    if (86400..86400 * 7).contains(&diff) {
        let days = diff / 86400;
        return if is_en {
            format!("{days}d ago")
        } else {
            format!("{days} 天前")
        };
    }
    Timestamp::from_second(ts)
        .ok()
        .map(|t| {
            t.to_zoned_datetime(TimeZone::system())
                .strftime("%Y-%m-%d")
                .to_string()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::super::tag_popover::{format_tag_timestamp, format_tagger_line};
    use super::*;

    #[test]
    fn keyboard_nav_index_clamping_covers_all_actions() {
        for act in [
            GraphNavAction::Up,
            GraphNavAction::Down,
            GraphNavAction::Home,
            GraphNavAction::End,
            GraphNavAction::PageUp,
            GraphNavAction::PageDown,
        ] {
            assert_eq!(compute_nav_target_index(None, 0, act, 15), None);
            assert_eq!(compute_nav_target_index(Some(0), 0, act, 15), None);
        }

        assert_eq!(
            compute_nav_target_index(Some(0), 1, GraphNavAction::Down, 15),
            Some(0)
        );
        assert_eq!(
            compute_nav_target_index(Some(0), 1, GraphNavAction::Up, 15),
            Some(0)
        );
        assert_eq!(
            compute_nav_target_index(None, 1, GraphNavAction::End, 15),
            Some(0)
        );

        assert_eq!(
            compute_nav_target_index(None, 25, GraphNavAction::Down, 10),
            Some(0)
        );
        assert_eq!(
            compute_nav_target_index(Some(0), 25, GraphNavAction::Up, 10),
            Some(0)
        );
        assert_eq!(
            compute_nav_target_index(Some(0), 25, GraphNavAction::Down, 10),
            Some(1)
        );
        assert_eq!(
            compute_nav_target_index(Some(24), 25, GraphNavAction::Down, 10),
            Some(24)
        );
        assert_eq!(
            compute_nav_target_index(Some(12), 25, GraphNavAction::Home, 10),
            Some(0)
        );
        assert_eq!(
            compute_nav_target_index(Some(2), 25, GraphNavAction::End, 10),
            Some(24)
        );
        assert_eq!(
            compute_nav_target_index(Some(5), 25, GraphNavAction::PageUp, 10),
            Some(0)
        );
        assert_eq!(
            compute_nav_target_index(Some(18), 25, GraphNavAction::PageUp, 10),
            Some(8)
        );
        assert_eq!(
            compute_nav_target_index(Some(18), 25, GraphNavAction::PageDown, 10),
            Some(24)
        );
        assert_eq!(
            compute_nav_target_index(Some(4), 25, GraphNavAction::PageDown, 10),
            Some(14)
        );
    }

    #[test]
    fn step_hunk_index_wraps_and_handles_empty() {
        assert_eq!(step_hunk_index(None, 0, 1), None);
        assert_eq!(step_hunk_index(Some(0), 0, -1), None);
        assert_eq!(step_hunk_index(None, 3, 1), Some(0));
        assert_eq!(step_hunk_index(None, 3, -1), Some(2));
        assert_eq!(step_hunk_index(Some(0), 3, 1), Some(1));
        assert_eq!(step_hunk_index(Some(2), 3, 1), Some(0));
        assert_eq!(step_hunk_index(Some(0), 3, -1), Some(2));
        assert_eq!(step_hunk_index(Some(2), 3, -1), Some(1));
    }

    #[test]
    fn resolve_open_revision_rejects_uncommitted_and_picks_compare_target() {
        assert_eq!(resolve_open_revision(None, None), None);
        assert_eq!(resolve_open_revision(Some(UNCOMMITTED_HASH), None), None);
        assert_eq!(
            resolve_open_revision(Some(WORKING_TREE_REVISION), None),
            None
        );
        assert_eq!(
            resolve_open_revision(Some("abc1234"), None),
            Some("abc1234".to_string())
        );
        assert_eq!(
            resolve_open_revision(Some("abc1234"), Some("def5678")),
            Some("def5678".to_string())
        );
        assert_eq!(
            resolve_open_revision(Some("abc1234"), Some(UNCOMMITTED_HASH)),
            None
        );
    }

    #[test]
    fn resolve_file_compare_sides_covers_commit_uncommitted_and_rename() {
        use gitvein_git::FileChangeKind;

        let commit = resolve_file_compare_sides(
            Some("abc1234"),
            None,
            &["parent00".into()],
            "src/lib.rs",
            "src/lib.rs",
            FileChangeKind::Modified,
            true,
        );
        assert_eq!(commit.left_revision.as_deref(), Some("parent00"));
        assert_eq!(commit.right_revision.as_deref(), Some("abc1234"));
        assert!(!commit.open_live_right);

        let added = resolve_file_compare_sides(
            Some("abc1234"),
            None,
            &["parent00".into()],
            "src/new.rs",
            "src/new.rs",
            FileChangeKind::Added,
            true,
        );
        assert_eq!(added.left_revision, None);
        assert_eq!(added.right_revision.as_deref(), Some("abc1234"));

        let deleted = resolve_file_compare_sides(
            Some("abc1234"),
            None,
            &["parent00".into()],
            "gone.rs",
            "gone.rs",
            FileChangeKind::Deleted,
            false,
        );
        assert_eq!(deleted.left_revision.as_deref(), Some("parent00"));
        assert_eq!(deleted.right_revision, None);
        assert!(!deleted.open_live_right);

        let renamed = resolve_file_compare_sides(
            Some("abc1234"),
            None,
            &["parent00".into()],
            "src/new.rs",
            "src/old.rs",
            FileChangeKind::Renamed,
            true,
        );
        assert_eq!(renamed.left_path, "src/old.rs");
        assert_eq!(renamed.right_path, "src/new.rs");

        let uncommitted = resolve_file_compare_sides(
            Some(UNCOMMITTED_HASH),
            None,
            &["headhash".into()],
            "app.rs",
            "app.rs",
            FileChangeKind::Modified,
            true,
        );
        assert_eq!(uncommitted.left_revision.as_deref(), Some("headhash"));
        assert!(uncommitted.open_live_right);
        assert_eq!(uncommitted.right_revision, None);
    }

    #[test]
    fn author_and_tag_helpers_deduplicate_and_format_cleanly() {
        let deduped = dedupe_repo_authors(vec![
            RepoAuthor {
                name: "Alice".into(),
                email: "alice@example.com".into(),
            },
            RepoAuthor {
                name: "alice".into(),
                email: "alice@work.com".into(),
            },
            RepoAuthor {
                name: "  ".into(),
                email: "empty@example.com".into(),
            },
            RepoAuthor {
                name: "Bob".into(),
                email: String::new(),
            },
        ]);
        assert_eq!(deduped.len(), 2);
        assert_eq!(
            format_author_dropdown_label(&deduped[0]),
            "Alice <alice@example.com>"
        );
        assert_eq!(format_author_dropdown_label(&deduped[1]), "Bob");

        assert_eq!(
            format_tagger_line("Alice", "alice@example.com"),
            "Alice <alice@example.com>"
        );
        assert_eq!(format_tagger_line("Alice", ""), "Alice");
        assert_eq!(format_tagger_line("", "a@b.c"), "<a@b.c>");
        assert_eq!(format_tagger_line("", ""), "");
        assert_eq!(format_tag_timestamp(0), "");
        assert_eq!(format_tag_timestamp(-10), "");
        assert!(!format_tag_timestamp(1_700_000_000).is_empty());
    }
}
