//! Performance regression & stress tests for `gitvein-graph`.
//!
//! Guards the DAG lane assignment engine against algorithmic regressions across:
//! - 10,000-commit realistic branch/merge topologies (`GraphLayout::from_page`)
//! - 500-commit incremental pagination parity (`GraphLayout::extend_commits`)
//! - Zero-lane `compact_list` mode for filtered commit views

use std::time::Instant;

use gitvein_git::{CommitRow, GraphPage, RepoId, UncommittedRow};
use gitvein_graph::{GraphLayout, GraphNodeKind, COLOR_COUNT};

const TOTAL_COMMITS: usize = 10_000;
const PAGE_SIZE: usize = 500;

/// Deterministically generates a `count`-commit DAG in topological order (newest first,
/// index 0 = HEAD, last index = root commit) with realistic branching, parallel work,
/// 2-parent merges, and occasional 3-parent merges while keeping active lanes bounded.
fn generate_synthetic_dag(count: usize) -> Vec<CommitRow> {
    assert!(count >= 2, "synthetic DAG requires at least 2 commits");

    let mut chronological: Vec<CommitRow> = Vec::with_capacity(count);
    let mut main_tip: Option<usize> = None;
    let mut feature_tips: [Option<usize>; 4] = [None; 4];
    let mut merge_count: usize = 0;

    let make_hash = |id: usize| format!("{id:040x}");

    for id in 0..count {
        let mut parent_ids: Vec<usize> = Vec::new();
        let is_head = id == count - 1;

        if id == 0 {
            // Root commit has no parents.
            main_tip = Some(0);
        } else if is_head {
            // HEAD advances main and merges one open feature branch if present.
            if let Some(m) = main_tip {
                parent_ids.push(m);
            }
            if let Some(slot) = feature_tips.iter_mut().find(|s| s.is_some()) {
                if let Some(f) = slot.take() {
                    if !parent_ids.contains(&f) {
                        parent_ids.push(f);
                        merge_count += 1;
                    }
                }
            }
            main_tip = Some(id);
        } else if id.is_multiple_of(97) {
            // Periodic 3-parent (octopus) merge when at least two feature branches are active.
            if let Some(m) = main_tip {
                parent_ids.push(m);
            }
            let mut merged = 0usize;
            for slot in &mut feature_tips {
                if merged >= 2 {
                    break;
                }
                if let Some(f) = slot.take() {
                    if !parent_ids.contains(&f) {
                        parent_ids.push(f);
                        merged += 1;
                    }
                }
            }
            if parent_ids.len() > 1 {
                merge_count += 1;
            }
            main_tip = Some(id);
        } else if id.is_multiple_of(23) {
            // Regular 2-parent merge from an active feature branch back into main.
            if let Some(m) = main_tip {
                parent_ids.push(m);
            }
            let slot_idx = (id / 23) % feature_tips.len();
            if let Some(f) = feature_tips[slot_idx]
                .take()
                .or_else(|| feature_tips.iter_mut().find_map(Option::take))
            {
                if !parent_ids.contains(&f) {
                    parent_ids.push(f);
                    merge_count += 1;
                }
            }
            main_tip = Some(id);
        } else if id.is_multiple_of(17) {
            // Fork a new feature branch into the first free slot (from main or another branch).
            if let Some(free_idx) = feature_tips.iter().position(Option::is_none) {
                let base = if id.is_multiple_of(34) {
                    feature_tips
                        .iter()
                        .flatten()
                        .copied()
                        .next()
                        .or(main_tip)
                        .unwrap()
                } else {
                    main_tip.unwrap()
                };
                parent_ids.push(base);
                feature_tips[free_idx] = Some(id);
            } else {
                parent_ids.push(main_tip.unwrap());
                main_tip = Some(id);
            }
        } else if id % 5 == 1 || id % 5 == 3 {
            // Advance one of the active feature branches (or main if none are open).
            let preferred = (id / 5) % feature_tips.len();
            if let Some(f) = feature_tips[preferred] {
                parent_ids.push(f);
                feature_tips[preferred] = Some(id);
            } else if let Some((idx, f)) = feature_tips
                .iter()
                .enumerate()
                .find_map(|(i, s)| s.map(|v| (i, v)))
            {
                parent_ids.push(f);
                feature_tips[idx] = Some(id);
            } else {
                parent_ids.push(main_tip.unwrap());
                main_tip = Some(id);
            }
        } else {
            // Advance main linearly.
            parent_ids.push(main_tip.unwrap());
            main_tip = Some(id);
        }

        let hash = make_hash(id);
        let short_hash = format!("{id:07x}");
        let parents = parent_ids.into_iter().map(make_hash).collect();

        chronological.push(CommitRow {
            hash,
            short_hash,
            parents,
            author: format!("dev-{}", id % 8),
            email: format!("dev-{}@gitvein.test", id % 8),
            timestamp: 1_700_000_000 + (id as i64) * 60,
            subject: format!("commit #{id}"),
            refs: Vec::new(),
            is_head,
            is_stash: false,
        });
    }

    assert!(
        merge_count >= 100,
        "expected realistic merge density, got only {merge_count} merges"
    );

    // Reverse into topological order (newest/HEAD first, root last).
    chronological.reverse();
    chronological
}

fn make_graph_page(commits: Vec<CommitRow>, with_uncommitted: bool) -> GraphPage {
    let head_hash = commits.first().map(|c| c.hash.clone());
    GraphPage {
        repo_id: RepoId("repo-perf-10k".into()),
        branches: vec!["main".into(), "feature/a".into(), "feature/b".into()],
        head_branch: Some("main".into()),
        head_hash: head_hash.clone(),
        uncommitted: with_uncommitted.then_some(UncommittedRow {
            dirty_count: 5,
            head_hash,
        }),
        commits,
        more_available: false,
    }
}

fn assert_layout_invariants(layout: &GraphLayout, commits: &[CommitRow], has_uncommitted: bool) {
    let expected_rows = commits.len() + usize::from(has_uncommitted);
    assert_eq!(layout.row_count(), expected_rows);
    assert_eq!(layout.has_uncommitted_row, has_uncommitted);
    assert!(!layout.compact_mode);
    assert!(
        layout.max_lanes >= 2 && layout.max_lanes <= 16,
        "expected realistic bounded lane count in [2, 16], got {}",
        layout.max_lanes
    );

    if has_uncommitted {
        let uncommitted_row = &layout.rows[0];
        assert_eq!(uncommitted_row.row_kind, GraphNodeKind::Uncommitted);
        assert_eq!(uncommitted_row.lane, 0);
        assert_eq!(uncommitted_row.parent_edges.len(), 1);
        assert!(uncommitted_row.parent_edges[0].dashed);
        assert_eq!(uncommitted_row.parent_edges[0].to_lane, 0);
    }

    let offset = usize::from(has_uncommitted);
    let head_row = &layout.rows[offset];
    assert_eq!(head_row.row_kind, GraphNodeKind::Head);
    if has_uncommitted {
        assert!(head_row.incoming_from_top);
    }

    let root_row = layout.rows.last().expect("non-empty layout");
    assert!(
        root_row.parent_edges.is_empty(),
        "root commit must have no parent edges"
    );

    for (idx, row) in layout.rows.iter().enumerate() {
        assert!(
            row.lane < layout.max_lanes,
            "row {idx} lane {} >= max_lanes {}",
            row.lane,
            layout.max_lanes
        );
        assert!(row.color_idx < COLOR_COUNT);

        for &(lane, color) in &row.through_lanes {
            assert!(lane < layout.max_lanes);
            assert_ne!(lane, row.lane);
            assert!(color < COLOR_COUNT);
        }
        for &(lane, color) in &row.merge_in_lanes {
            assert!(lane < layout.max_lanes);
            assert_ne!(lane, row.lane);
            assert!(color < COLOR_COUNT);
        }
        for edge in &row.parent_edges {
            assert!(edge.to_lane < layout.max_lanes);
            assert!(edge.color_idx < COLOR_COUNT);
        }

        if idx >= offset {
            let commit = &commits[idx - offset];
            assert_eq!(row.parent_edges.len(), commit.parents.len());
            let expected_kind = if commit.is_head {
                GraphNodeKind::Head
            } else if commit.parents.len() > 1 {
                GraphNodeKind::Merge
            } else {
                GraphNodeKind::Normal
            };
            assert_eq!(row.row_kind, expected_kind);
        }
    }
}

#[test]
fn perf_graph_10k_full_layout_and_invariants() {
    let commits = generate_synthetic_dag(TOTAL_COMMITS);
    let merge_rows = commits.iter().filter(|c| c.parents.len() > 1).count();
    let page = make_graph_page(commits.clone(), true);

    let start = Instant::now();
    let layout = GraphLayout::from_page(&page);
    let elapsed = start.elapsed();

    assert_layout_invariants(&layout, &commits, true);
    let width = layout.column_width(10.0, 14.0, 64.0);
    assert!(width >= 64.0);

    eprintln!(
        "[perf][graph] full {TOTAL_COMMITS}-commit layout: {:.2} ms (rows={}, max_lanes={}, merges={merge_rows}, width={width:.1}px)",
        elapsed.as_secs_f64() * 1000.0,
        layout.row_count(),
        layout.max_lanes,
    );

    // Generous CI-safe debug upper bound; typical debug runtime is < 50 ms.
    assert!(
        elapsed.as_millis() < 2_500,
        "10k full GraphLayout::from_page regressed: {} ms",
        elapsed.as_millis()
    );
}

#[test]
fn perf_graph_10k_incremental_pagination_parity() {
    let commits = generate_synthetic_dag(TOTAL_COMMITS);
    let full_page = make_graph_page(commits.clone(), true);
    let full_layout = GraphLayout::from_page(&full_page);

    let first_page = make_graph_page(commits[..PAGE_SIZE].to_vec(), true);

    let total_start = Instant::now();
    let mut incremental = GraphLayout::from_page(&first_page);
    let mut max_page_ms = total_start.elapsed().as_secs_f64() * 1000.0;
    let mut page_count = 1usize;

    for chunk in commits[PAGE_SIZE..].chunks(PAGE_SIZE) {
        let page_start = Instant::now();
        incremental.extend_commits(chunk);
        let page_ms = page_start.elapsed().as_secs_f64() * 1000.0;
        if page_ms > max_page_ms {
            max_page_ms = page_ms;
        }
        page_count += 1;
    }
    let total_elapsed = total_start.elapsed();

    assert_eq!(page_count, TOTAL_COMMITS / PAGE_SIZE);
    assert_eq!(incremental.row_count(), full_layout.row_count());
    assert_eq!(incremental.max_lanes, full_layout.max_lanes);
    assert_eq!(
        incremental.has_uncommitted_row,
        full_layout.has_uncommitted_row
    );
    assert_eq!(incremental.rows, full_layout.rows);

    eprintln!(
        "[perf][graph] incremental {TOTAL_COMMITS}-commit layout ({page_count} x {PAGE_SIZE} pages): total={:.2} ms, max_page={max_page_ms:.2} ms",
        total_elapsed.as_secs_f64() * 1000.0,
    );

    assert!(
        total_elapsed.as_millis() < 2_500,
        "10k incremental pagination regressed: {} ms",
        total_elapsed.as_millis()
    );
    assert!(
        max_page_ms < 500.0,
        "single 500-commit extend_commits page regressed: {max_page_ms:.2} ms"
    );
}

#[test]
fn perf_graph_10k_compact_list_mode() {
    // Disconnected commits with unseen parents would explode lanes in DAG mode,
    // but compact_list mode must stay O(1)/row with zero active lanes.
    let disconnected: Vec<CommitRow> = (0..5_000)
        .map(|i| CommitRow {
            hash: format!("f{i:039x}"),
            short_hash: format!("f{i:06x}"),
            parents: vec![format!("a{i:039x}"), format!("b{i:039x}")],
            author: "dev".into(),
            email: "dev@gitvein.test".into(),
            timestamp: 1_700_000_000 + i as i64,
            subject: format!("filtered hit #{i}"),
            refs: Vec::new(),
            is_head: i == 0,
            is_stash: false,
        })
        .collect();

    let start = Instant::now();
    let mut compact = GraphLayout::compact_list(5_000, true);
    compact.extend_commits(&disconnected);
    let elapsed = start.elapsed();

    assert!(compact.compact_mode);
    assert!(compact.has_uncommitted_row);
    assert_eq!(compact.max_lanes, 0);
    assert_eq!(compact.row_count(), TOTAL_COMMITS);
    assert_eq!(compact.column_width(10.0, 14.0, 64.0), 0.0);
    assert_eq!(compact.rows[0].row_kind, GraphNodeKind::Uncommitted);
    assert_eq!(compact.rows[5_000].row_kind, GraphNodeKind::Head);
    assert_eq!(compact.rows[5_001].row_kind, GraphNodeKind::Merge);

    for row in &compact.rows {
        assert_eq!(row.lane, 0);
        assert_eq!(row.color_idx, 0);
        assert!(!row.incoming_from_top);
        assert!(row.through_lanes.is_empty());
        assert!(row.merge_in_lanes.is_empty());
        assert!(row.parent_edges.is_empty());
    }

    eprintln!(
        "[perf][graph] compact_list {TOTAL_COMMITS} rows (5k init + 5k disconnected extend): {:.2} ms",
        elapsed.as_secs_f64() * 1000.0,
    );

    assert!(
        elapsed.as_millis() < 1_000,
        "compact_list 10k rows regressed: {} ms",
        elapsed.as_millis()
    );
}
