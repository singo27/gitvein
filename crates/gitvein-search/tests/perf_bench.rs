//! Performance regression & stress tests for `gitvein-search`.
//!
//! Creates a deterministic 2,000-file temporary workspace across nested directories
//! (plus excluded `node_modules`/`target` decoys and binary files) and measures:
//! - `build_file_index` indexing latency & exclusion/repo attribution correctness
//! - `fuzzy_search_files` (`nucleo-matcher`) query latency & ranking correctness
//! - `search_workspace_content` (`ripgrep`) literal, regex, and truncated search latency
//! - `AtomicU64` generation-token cancellation correctness & responsiveness

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use gitvein_config::ResolvedRoot;
use gitvein_search::{
    build_file_index, fuzzy_search_files, search_workspace_content, ContentSearchQuery,
};
use gitvein_workspace::{discover_workspace_repos, DiscoveredRepo};
use tempfile::{tempdir, TempDir};

const EXPECTED_INDEXED_FILES: usize = 2_000;
const LITERAL_NEEDLE: &str = "GITVEIN_PERF_NEEDLE_ALPHA";
const EXPECTED_LITERAL_HITS: usize = 200;
const EXPECTED_REGEX_HITS: usize = 100;

struct SearchFixture {
    _tmp: TempDir,
    root: PathBuf,
    repos: Vec<DiscoveredRepo>,
    excludes: Vec<String>,
}

fn build_2000_file_fixture() -> SearchFixture {
    let tmp = tempdir().expect("create tempdir");
    let root = fs::canonicalize(tmp.path()).expect("canonicalize tempdir");

    // Two real-shaped Git repos + one non-Git shared docs root.
    for repo in ["service_alpha", "service_beta"] {
        let git_dir = root.join(repo).join(".git");
        fs::create_dir_all(&git_dir).unwrap();
        fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    }

    // Populate exactly 2,000 searchable files across nested directories:
    // - service_alpha: 10 modules x 4 subdirs x 20 files = 800 files
    // - service_beta:  10 modules x 4 subdirs x 20 files = 800 files
    // - docs:          10 sections x 4 subdirs x 10 files = 400 files
    let mut created = 0usize;

    let write_file = |path: &Path, idx: usize| {
        let mut content = format!(
            "// synthetic fixture file #{idx}\npub const MODULE_ID: usize = {idx};\nfn helper_{idx}(x: usize) -> usize {{ x + {idx} }}\n"
        );
        if idx.is_multiple_of(10) {
            content.push_str(&format!(
                "pub const TAG_{idx}: &str = \"{LITERAL_NEEDLE}\";\n"
            ));
        }
        if idx.is_multiple_of(20) {
            content.push_str(&format!(
                "pub fn compute_lane_layout_{idx}() -> usize {{ {idx} }}\n"
            ));
        }
        fs::write(path, content).unwrap();
    };

    for repo in ["service_alpha", "service_beta"] {
        for m in 0..10 {
            for s in 0..4 {
                let dir = root
                    .join(repo)
                    .join(format!("mod_{m:02}"))
                    .join(format!("sub_{s}"));
                fs::create_dir_all(&dir).unwrap();
                for f in 0..20 {
                    let filename = if repo == "service_alpha" && m == 3 && s == 2 && f == 7 {
                        "auth_token_validator.rs".to_string()
                    } else {
                        format!("file_{f:02}.rs")
                    };
                    write_file(&dir.join(filename), created);
                    created += 1;
                }
            }
        }
    }

    for sec in 0..10 {
        for s in 0..4 {
            let dir = root
                .join("docs")
                .join(format!("section_{sec:02}"))
                .join(format!("part_{s}"));
            fs::create_dir_all(&dir).unwrap();
            for f in 0..10 {
                let filename = if sec == 4 && s == 1 && f == 0 {
                    "architecture_overview.md".to_string()
                } else {
                    format!("doc_{f:02}.md")
                };
                write_file(&dir.join(filename), created);
                created += 1;
            }
        }
    }

    assert_eq!(created, EXPECTED_INDEXED_FILES);

    // Add excluded directory decoys containing the needles (must be pruned).
    for excl_dir in ["node_modules/fake_pkg", "target/debug/deps"] {
        let dir = root.join(excl_dir);
        fs::create_dir_all(&dir).unwrap();
        for i in 0..15 {
            fs::write(
                dir.join(format!("decoy_{i}.js")),
                format!("// {LITERAL_NEEDLE}\nfn compute_lane_layout_decoy_{i}() {{}}\n"),
            )
            .unwrap();
        }
    }

    // Add a binary file inside an included dir containing the needle (must be skipped by ripgrep).
    let bin_dir = root.join("service_alpha/assets");
    fs::create_dir_all(&bin_dir).unwrap();
    let mut bin_bytes = format!("{LITERAL_NEEDLE}\0").into_bytes();
    bin_bytes.extend_from_slice(&[0x00, 0x01, 0x02, 0xff, 0xfe]);
    fs::write(bin_dir.join("blob.bin"), bin_bytes).unwrap();

    let excludes = vec!["node_modules".into(), "target".into()];
    let discovery = discover_workspace_repos(
        &[ResolvedRoot {
            path: root.clone(),
            display_name: "perf-ws".into(),
        }],
        3,
        4_000,
        false,
        &excludes,
    );
    assert_eq!(discovery.repos.len(), 2);

    SearchFixture {
        _tmp: tmp,
        root,
        repos: discovery.repos,
        excludes,
    }
}

#[test]
fn perf_search_2000_files_index_fuzzy_ripgrep_and_cancel() {
    let setup_start = Instant::now();
    let fixture = build_2000_file_fixture();
    let setup_ms = setup_start.elapsed().as_secs_f64() * 1000.0;

    let roots = vec![fixture.root.clone()];

    // 1. FileIndex build (`build_file_index`)
    let index_start = Instant::now();
    let index = build_file_index(&roots, &fixture.repos, &fixture.excludes, 50_000);
    let index_elapsed = index_start.elapsed();

    // 2,000 source/doc files + 1 binary asset file (excluded dirs & .git are pruned).
    assert_eq!(index.len(), EXPECTED_INDEXED_FILES + 1);
    assert!(
        index.windows(2).all(|w| w[0].rel_path <= w[1].rel_path),
        "file index must be deterministically sorted by rel_path"
    );
    assert!(
        index
            .iter()
            .all(|f| !f.rel_path.contains("node_modules") && !f.rel_path.contains("target/")),
        "excluded directories must not appear in file index"
    );
    assert!(
        index.iter().any(
            |f| f.rel_path == "service_alpha/mod_03/sub_2/auth_token_validator.rs"
                && f.repo_id.is_some()
        ),
        "repo file must have repo_id attribution"
    );
    assert!(
        index.iter().any(
            |f| f.rel_path == "docs/section_04/part_1/architecture_overview.md"
                && f.repo_id.is_none()
        ),
        "shared non-git doc must have repo_id == None"
    );

    // 2. Nucleo fuzzy query latency (`fuzzy_search_files`)
    let fuzzy_queries = [
        (
            "alpha/auth_tok_val",
            "service_alpha/mod_03/sub_2/auth_token_validator.rs",
        ),
        (
            "docs/arch_over",
            "docs/section_04/part_1/architecture_overview.md",
        ),
        (
            "beta/mod_09/sub_3/file_19",
            "service_beta/mod_09/sub_3/file_19.rs",
        ),
    ];

    let fuzzy_start = Instant::now();
    for (query, expected_top) in fuzzy_queries {
        let hits = fuzzy_search_files(&index, query, 25);
        assert!(!hits.is_empty(), "expected fuzzy hits for '{query}'");
        assert!(hits.len() <= 25);
        assert_eq!(
            hits[0].file.rel_path, expected_top,
            "unexpected top fuzzy match for '{query}'"
        );
        assert!(
            hits.windows(2).all(|w| w[0].score >= w[1].score),
            "fuzzy hits must be sorted by descending score"
        );
    }
    let no_hits = fuzzy_search_files(&index, "definitely_no_such_path_zzz999", 25);
    assert!(no_hits.is_empty());
    let fuzzy_elapsed = fuzzy_start.elapsed();
    let fuzzy_avg_ms = fuzzy_elapsed.as_secs_f64() * 1000.0 / (fuzzy_queries.len() + 1) as f64;

    // 3. Ripgrep content search latency (literal, regex, truncation)
    let generation = Arc::new(AtomicU64::new(1));

    let literal_start = Instant::now();
    let literal_res = search_workspace_content(
        &roots,
        &fixture.repos,
        &fixture.excludes,
        &ContentSearchQuery {
            pattern: LITERAL_NEEDLE.into(),
            ..Default::default()
        },
        &generation,
        1,
    )
    .expect("literal search succeeds");
    let literal_elapsed = literal_start.elapsed();

    assert!(!literal_res.cancelled);
    assert!(!literal_res.truncated);
    assert_eq!(literal_res.total_matches, EXPECTED_LITERAL_HITS);
    assert_eq!(literal_res.groups.len(), EXPECTED_LITERAL_HITS);
    assert!(
        literal_res
            .groups
            .windows(2)
            .all(|w| w[0].relative_path <= w[1].relative_path),
        "content search groups must be sorted by relative_path"
    );
    for group in &literal_res.groups {
        assert!(!group.relative_path.contains("node_modules"));
        assert!(!group.relative_path.contains("target/"));
        assert_ne!(group.file_name, "blob.bin");
        for m in &group.matches {
            assert_eq!(m.highlight_ranges.len(), 1);
            assert_eq!(
                &m.line_preview[m.highlight_ranges[0].clone()],
                LITERAL_NEEDLE
            );
        }
    }

    let regex_start = Instant::now();
    let regex_res = search_workspace_content(
        &roots,
        &fixture.repos,
        &fixture.excludes,
        &ContentSearchQuery {
            pattern: r"pub\s+fn\s+compute_lane_layout_\d+".into(),
            use_regex: true,
            case_sensitive: true,
            ..Default::default()
        },
        &generation,
        1,
    )
    .expect("regex search succeeds");
    let regex_elapsed = regex_start.elapsed();

    assert!(!regex_res.cancelled);
    assert!(!regex_res.truncated);
    assert_eq!(regex_res.total_matches, EXPECTED_REGEX_HITS);
    assert_eq!(regex_res.groups.len(), EXPECTED_REGEX_HITS);

    let trunc_res = search_workspace_content(
        &roots,
        &fixture.repos,
        &fixture.excludes,
        &ContentSearchQuery {
            pattern: LITERAL_NEEDLE.into(),
            max_matches: 25,
            ..Default::default()
        },
        &generation,
        1,
    )
    .expect("truncated search succeeds");
    assert!(!trunc_res.cancelled);
    assert!(trunc_res.truncated);
    assert!(trunc_res.total_matches >= 25);

    // 4. AtomicU64 generation-token cancellation
    // 4a. Deterministic pre-stale generation short-circuits immediately.
    generation.store(2, Ordering::SeqCst);
    let cancel_start = Instant::now();
    let cancelled_res = search_workspace_content(
        &roots,
        &fixture.repos,
        &fixture.excludes,
        &ContentSearchQuery {
            pattern: LITERAL_NEEDLE.into(),
            ..Default::default()
        },
        &generation,
        1,
    )
    .expect("cancelled search returns Ok");
    let cancel_elapsed = cancel_start.elapsed();

    assert!(cancelled_res.cancelled);
    assert_eq!(cancelled_res.total_matches, 0);
    assert!(cancelled_res.groups.is_empty());

    // 4b. Concurrent generation bump during a broad search completes cleanly without hanging.
    let concurrent_gen = Arc::new(AtomicU64::new(10));
    let bumper_gen = Arc::clone(&concurrent_gen);
    let bumper = std::thread::spawn(move || {
        bumper_gen.fetch_add(1, Ordering::SeqCst);
    });
    let concurrent_start = Instant::now();
    let concurrent_res = search_workspace_content(
        &roots,
        &fixture.repos,
        &fixture.excludes,
        &ContentSearchQuery {
            pattern: "synthetic fixture".into(),
            max_matches: 10_000,
            ..Default::default()
        },
        &concurrent_gen,
        10,
    )
    .expect("concurrently cancelled search returns Ok");
    let concurrent_elapsed = concurrent_start.elapsed();
    bumper.join().expect("bumper thread finished");
    if concurrent_res.cancelled {
        assert!(concurrent_res.total_matches <= EXPECTED_INDEXED_FILES);
    }

    eprintln!(
        "[perf][search] 2,000-file suite: setup={setup_ms:.2} ms, index={:.2} ms, fuzzy(4q)={:.2} ms (avg={fuzzy_avg_ms:.2} ms), ripgrep_literal={:.2} ms (200 hits), ripgrep_regex={:.2} ms (100 hits), cancel_stale={:.2} ms, cancel_concurrent={:.2} ms (cancelled={})",
        index_elapsed.as_secs_f64() * 1000.0,
        fuzzy_elapsed.as_secs_f64() * 1000.0,
        literal_elapsed.as_secs_f64() * 1000.0,
        regex_elapsed.as_secs_f64() * 1000.0,
        cancel_elapsed.as_secs_f64() * 1000.0,
        concurrent_elapsed.as_secs_f64() * 1000.0,
        concurrent_res.cancelled,
    );

    // Generous CI-safe upper bounds for debug builds.
    assert!(
        index_elapsed.as_millis() < 3_000,
        "build_file_index regressed: {} ms",
        index_elapsed.as_millis()
    );
    assert!(
        fuzzy_elapsed.as_millis() < 1_000,
        "fuzzy_search_files regressed: {} ms",
        fuzzy_elapsed.as_millis()
    );
    assert!(
        literal_elapsed.as_millis() < 3_000,
        "ripgrep literal search regressed: {} ms",
        literal_elapsed.as_millis()
    );
    assert!(
        regex_elapsed.as_millis() < 3_000,
        "ripgrep regex search regressed: {} ms",
        regex_elapsed.as_millis()
    );
    assert!(
        cancel_elapsed.as_millis() < 100,
        "stale-generation cancellation should short-circuit immediately, took {} ms",
        cancel_elapsed.as_millis()
    );
    assert!(
        concurrent_elapsed.as_millis() < 3_000,
        "concurrent cancellation search regressed: {} ms",
        concurrent_elapsed.as_millis()
    );
}
