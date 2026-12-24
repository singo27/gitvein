//! Pure Rust DAG lane assignment engine for Git commit graph rendering.
//!
//! Adapted from GitHalo (`client/src/ui/graph.rs`, Apache-2.0) and decoupled from GPUI,
//! extended with:
//! - Top `Uncommitted Changes` virtual row connected via a dashed edge to `HEAD`
//! - Explicit `merge_in_lanes` when multiple active lanes converge onto the same commit
//! - `LaneStateSnapshot` for O(K * L) incremental pagination without recomputing prior rows

use serde::{Deserialize, Serialize};
use gitvein_git::{CommitRow, GraphPage};

pub const COLOR_COUNT: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GraphNodeKind {
    Uncommitted,
    Head,
    Merge,
    Normal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParentEdge {
    pub to_lane: usize,
    pub color_idx: usize,
    pub dashed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphRowLayout {
    pub row_kind: GraphNodeKind,
    pub lane: usize,
    pub color_idx: usize,
    pub incoming_from_top: bool,
    /// Other lanes whose expected commit converged onto this row `(from_lane, color_idx)`.
    pub merge_in_lanes: Vec<(usize, usize)>,
    /// Active lanes passing vertically through this row `(lane, color_idx)`.
    pub through_lanes: Vec<(usize, usize)>,
    /// Edges going from this node downward to its parents.
    pub parent_edges: Vec<ParentEdge>,
}

/// Snapshot of active lanes after the last laid-out row, enabling incremental pagination.
#[derive(Debug, Clone, Default)]
pub struct LaneStateSnapshot {
    active_lanes: Vec<Option<(String, usize)>>,
    next_color: usize,
}

impl LaneStateSnapshot {
    fn next_color(&mut self) -> usize {
        let c = self.next_color % COLOR_COUNT;
        self.next_color = (self.next_color + 1) % COLOR_COUNT;
        c
    }
}

#[derive(Debug, Clone, Default)]
pub struct GraphLayout {
    pub rows: Vec<GraphRowLayout>,
    pub max_lanes: usize,
    pub has_uncommitted_row: bool,
    /// When `true`, rows are rendered as a flat compact list without DAG lanes
    /// (e.g. while Commit Graph text filtering is active).
    pub compact_mode: bool,
    tail_state: LaneStateSnapshot,
}

impl GraphLayout {
    /// Builds a complete layout from a `GraphPage` (including optional row 0 `UncommittedRow`).
    pub fn from_page(page: &GraphPage) -> Self {
        let mut layout = Self {
            rows: Vec::with_capacity(
                page.commits.len() + usize::from(page.uncommitted.is_some()),
            ),
            max_lanes: 1,
            has_uncommitted_row: page.uncommitted.is_some(),
            compact_mode: false,
            tail_state: LaneStateSnapshot::default(),
        };

        if let Some(uncommitted) = &page.uncommitted {
            let color_idx = layout.tail_state.next_color();
            let mut parent_edges = Vec::new();
            if let Some(head_hash) = &uncommitted.head_hash {
                layout.tail_state.active_lanes.push(Some((head_hash.clone(), color_idx)));
                parent_edges.push(ParentEdge {
                    to_lane: 0,
                    color_idx,
                    dashed: true,
                });
            }
            layout.rows.push(GraphRowLayout {
                row_kind: GraphNodeKind::Uncommitted,
                lane: 0,
                color_idx,
                incoming_from_top: false,
                merge_in_lanes: Vec::new(),
                through_lanes: Vec::new(),
                parent_edges,
            });
        }

        layout.extend_commits(&page.commits);
        layout
    }

    /// Builds a flat compact list layout with zero DAG lane tracking (`max_lanes == 0`).
    ///
    /// Intended for filtered commit views (such as text search), where disconnected commits
    /// would otherwise accumulate orphaned pass-through lanes and cause lane explosion.
    /// Each row takes O(1) work with no active-lane state.
    pub fn compact_list(row_count: usize, has_uncommitted_row: bool) -> Self {
        let mut rows = Vec::with_capacity(row_count);
        for idx in 0..row_count {
            let row_kind = if has_uncommitted_row && idx == 0 {
                GraphNodeKind::Uncommitted
            } else {
                GraphNodeKind::Normal
            };
            rows.push(GraphRowLayout {
                row_kind,
                lane: 0,
                color_idx: 0,
                incoming_from_top: false,
                merge_in_lanes: Vec::new(),
                through_lanes: Vec::new(),
                parent_edges: Vec::new(),
            });
        }
        Self {
            rows,
            max_lanes: 0,
            has_uncommitted_row: has_uncommitted_row && row_count > 0,
            compact_mode: true,
            tail_state: LaneStateSnapshot::default(),
        }
    }

    /// Total number of rows in the layout.
    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// Incrementally extends the layout with additional commits (e.g. next page of 1000 commits)
    /// continuing cleanly from `tail_state`.
    pub fn extend_commits(&mut self, commits: &[CommitRow]) {
        if self.compact_mode {
            self.rows.reserve(commits.len());
            for commit in commits {
                let row_kind = if commit.is_head {
                    GraphNodeKind::Head
                } else if commit.parents.len() > 1 {
                    GraphNodeKind::Merge
                } else {
                    GraphNodeKind::Normal
                };
                self.rows.push(GraphRowLayout {
                    row_kind,
                    lane: 0,
                    color_idx: 0,
                    incoming_from_top: false,
                    merge_in_lanes: Vec::new(),
                    through_lanes: Vec::new(),
                    parent_edges: Vec::new(),
                });
            }
            return;
        }
        for commit in commits {
            let row = layout_one_commit(&mut self.tail_state, commit);
            let row_width = row
                .lane
                .max(
                    row.through_lanes
                        .iter()
                        .map(|(l, _)| *l)
                        .max()
                        .unwrap_or(0),
                )
                .max(
                    row.merge_in_lanes
                        .iter()
                        .map(|(l, _)| *l)
                        .max()
                        .unwrap_or(0),
                )
                .max(
                    row.parent_edges
                        .iter()
                        .map(|e| e.to_lane)
                        .max()
                        .unwrap_or(0),
                )
                + 1;
            self.max_lanes = self.max_lanes.max(row_width);
            self.rows.push(row);
        }
    }

    /// Computes dynamic pixel width for the graph column given `inset` and lane `spacing`.
    /// Returns `0.0` in compact list mode so callers can collapse the graph column cleanly.
    pub fn column_width(&self, inset: f32, spacing: f32, min_width: f32) -> f32 {
        if self.compact_mode {
            return 0.0;
        }
        let computed = inset * 2.0 + (self.max_lanes.saturating_sub(1)) as f32 * spacing + 16.0;
        computed.max(min_width)
    }
}

fn layout_one_commit(state: &mut LaneStateSnapshot, commit: &CommitRow) -> GraphRowLayout {
    let existing = state
        .active_lanes
        .iter()
        .position(|slot| slot.as_ref().is_some_and(|(h, _)| h == &commit.hash));

    let lane = existing.unwrap_or_else(|| free_lane(&mut state.active_lanes));
    let color_idx = state.active_lanes[lane]
        .take()
        .map_or_else(|| state.next_color(), |(_, idx)| idx);

    // Any other active lane also expecting `commit.hash` converges into `lane`.
    let mut merge_in_lanes = Vec::new();
    for (idx, slot) in state.active_lanes.iter_mut().enumerate() {
        if idx != lane {
            if let Some((h, c)) = slot {
                if h == &commit.hash {
                    merge_in_lanes.push((idx, *c));
                    *slot = None;
                }
            }
        }
    }

    // Remaining occupied lanes pass straight through this row.
    let through_lanes: Vec<(usize, usize)> = state
        .active_lanes
        .iter()
        .enumerate()
        .filter_map(|(idx, slot)| slot.as_ref().map(|(_, c)| (idx, *c)))
        .collect();

    let mut parent_edges = Vec::with_capacity(commit.parents.len());
    for (parent_idx, parent_hash) in commit.parents.iter().enumerate() {
        if let Some((existing_lane, existing_color)) =
            state.active_lanes.iter().enumerate().find_map(|(idx, slot)| {
                slot.as_ref()
                    .filter(|(h, _)| h == parent_hash)
                    .map(|(_, c)| (idx, *c))
            })
        {
            parent_edges.push(ParentEdge {
                to_lane: existing_lane,
                color_idx: existing_color,
                dashed: false,
            });
            continue;
        }

        let (target_lane, target_color) = if parent_idx == 0 {
            (lane, color_idx)
        } else {
            (free_lane(&mut state.active_lanes), state.next_color())
        };
        state.active_lanes[target_lane] = Some((parent_hash.clone(), target_color));
        parent_edges.push(ParentEdge {
            to_lane: target_lane,
            color_idx: target_color,
            dashed: false,
        });
    }

    while state.active_lanes.last().is_some_and(Option::is_none) {
        state.active_lanes.pop();
    }

    let row_kind = if commit.is_head {
        GraphNodeKind::Head
    } else if commit.parents.len() > 1 {
        GraphNodeKind::Merge
    } else {
        GraphNodeKind::Normal
    };

    GraphRowLayout {
        row_kind,
        lane,
        color_idx,
        incoming_from_top: existing.is_some(),
        merge_in_lanes,
        through_lanes,
        parent_edges,
    }
}

fn free_lane<T>(lanes: &mut Vec<Option<T>>) -> usize {
    lanes.iter().position(Option::is_none).unwrap_or_else(|| {
        lanes.push(None);
        lanes.len() - 1
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitvein_git::{CommitRow, GraphPage, RepoId, UncommittedRow};

    fn make_commit(hash: &str, parents: &[&str], is_head: bool) -> CommitRow {
        CommitRow {
            hash: hash.to_string(),
            short_hash: hash.chars().take(7).collect(),
            parents: parents.iter().map(|s| (*s).to_string()).collect(),
            author: "dev".into(),
            email: "dev@example.com".into(),
            timestamp: 1_700_000_000,
            subject: format!("commit {hash}"),
            refs: Vec::new(),
            is_head,
            is_stash: false,
        }
    }

    #[test]
    fn graph_lane_assignment_linear_branch_and_merge() {
        // DAG:
        // Uncommitted -> C5 (HEAD, merge of C4 and C3)
        // C4 -> C2
        // C3 -> C2
        // C2 -> C1
        // C1 -> []
        let commits = vec![
            make_commit("c5", &["c4", "c3"], true),
            make_commit("c4", &["c2"], false),
            make_commit("c3", &["c2"], false),
            make_commit("c2", &["c1"], false),
            make_commit("c1", &[], false),
        ];

        let page = GraphPage {
            repo_id: RepoId("repo-test".into()),
            branches: vec!["main".into()],
            head_branch: Some("main".into()),
            head_hash: Some("c5".into()),
            uncommitted: Some(UncommittedRow {
                dirty_count: 2,
                head_hash: Some("c5".into()),
            }),
            commits: commits.clone(),
            more_available: false,
        };

        let layout = GraphLayout::from_page(&page);
        assert_eq!(layout.rows.len(), 6);
        assert!(layout.max_lanes >= 2);

        // Row 0: Uncommitted -> dashed edge down to lane 0
        assert_eq!(layout.rows[0].row_kind, GraphNodeKind::Uncommitted);
        assert_eq!(layout.rows[0].lane, 0);
        assert_eq!(layout.rows[0].parent_edges.len(), 1);
        assert!(layout.rows[0].parent_edges[0].dashed);

        // Row 1: C5 (Head & merge): incoming from Uncommitted, two parent edges (lane 0 & lane 1)
        assert_eq!(layout.rows[1].row_kind, GraphNodeKind::Head);
        assert!(layout.rows[1].incoming_from_top);
        assert_eq!(layout.rows[1].parent_edges.len(), 2);
        assert_eq!(layout.rows[1].parent_edges[0].to_lane, 0);
        assert_eq!(layout.rows[1].parent_edges[1].to_lane, 1);

        // Row 2: C4 on lane 0 while lane 1 passes through
        assert_eq!(layout.rows[2].lane, 0);
        assert_eq!(layout.rows[2].through_lanes.len(), 1);
        assert_eq!(layout.rows[2].through_lanes[0].0, 1);

        // Row 3: C3 on lane 1 merges its parent edge back into lane 0 (which already expects C2)
        assert_eq!(layout.rows[3].lane, 1);
        assert_eq!(layout.rows[3].parent_edges[0].to_lane, 0);

        // Row 4: C2 on lane 0 with no leftover through lanes
        assert_eq!(layout.rows[4].lane, 0);
        assert!(layout.rows[4].through_lanes.is_empty());

        // Row 5: C1 root commit has no parent edges
        assert_eq!(layout.rows[5].lane, 0);
        assert!(layout.rows[5].parent_edges.is_empty());
    }

    #[test]
    fn incremental_pagination_matches_single_pass() {
        let commits = vec![
            make_commit("c5", &["c4", "c3"], true),
            make_commit("c4", &["c2"], false),
            make_commit("c3", &["c2"], false),
            make_commit("c2", &["c1"], false),
            make_commit("c1", &[], false),
        ];
        let full_page = GraphPage {
            repo_id: RepoId("r".into()),
            branches: vec![],
            head_branch: None,
            head_hash: Some("c5".into()),
            uncommitted: None,
            commits: commits.clone(),
            more_available: false,
        };
        let full = GraphLayout::from_page(&full_page);

        let first_half = GraphPage {
            commits: commits[..2].to_vec(),
            ..full_page
        };
        let mut incremental = GraphLayout::from_page(&first_half);
        incremental.extend_commits(&commits[2..]);

        assert_eq!(full.rows, incremental.rows);
        assert_eq!(full.max_lanes, incremental.max_lanes);
        assert!(!full.compact_mode);
    }

    #[test]
    fn compact_list_mode_has_zero_lanes_and_supports_extend() {
        let mut compact = GraphLayout::compact_list(3, true);
        assert!(compact.compact_mode);
        assert!(compact.has_uncommitted_row);
        assert_eq!(compact.max_lanes, 0);
        assert_eq!(compact.row_count(), 3);
        assert_eq!(compact.column_width(10.0, 14.0, 64.0), 0.0);
        assert_eq!(compact.rows[0].row_kind, GraphNodeKind::Uncommitted);
        assert_eq!(compact.rows[1].row_kind, GraphNodeKind::Normal);
        assert_eq!(compact.rows[2].row_kind, GraphNodeKind::Normal);
        for row in &compact.rows {
            assert_eq!(row.lane, 0);
            assert!(row.through_lanes.is_empty());
            assert!(row.merge_in_lanes.is_empty());
            assert!(row.parent_edges.is_empty());
        }

        // Extending in compact mode preserves compact_mode and zero lane explosion even for
        // disconnected commits with unseen parents.
        let extra = vec![
            make_commit("x1", &["missing_a", "missing_b"], true),
            make_commit("x2", &["missing_c"], false),
        ];
        compact.extend_commits(&extra);
        assert_eq!(compact.row_count(), 5);
        assert_eq!(compact.max_lanes, 0);
        assert_eq!(compact.rows[3].row_kind, GraphNodeKind::Head);
        assert_eq!(compact.rows[4].row_kind, GraphNodeKind::Normal);

        // Empty compact list clears has_uncommitted_row.
        let empty = GraphLayout::compact_list(0, true);
        assert!(empty.compact_mode);
        assert!(!empty.has_uncommitted_row);
        assert_eq!(empty.row_count(), 0);
    }
}
