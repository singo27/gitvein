//! Performance regression & stress tests for `gitvein-workspace`.
//!
//! Creates a realistic nested multi-repo temporary workspace with excluded directories
//! (`node_modules`, `target`, custom excludes), deep directory trees, and wide folders,
//! guarding:
//! - Bounded BFS repository discovery (`discover_workspace_repos`), exclude pruning,
//!   nested `parent_repo` linking, and `max_depth` / `max_dirs` bounds
//! - Lazy file-tree construction and on-demand expansion (`build_workspace_tree`,
//!   `load_children`, `toggle_dir_node`, `flatten_visible_nodes`)

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use gitvein_config::ResolvedRoot;
use gitvein_workspace::tree::{flatten_visible_nodes, toggle_dir_node};
use gitvein_workspace::{
    build_workspace_tree, discover_workspace_repos, load_children, resolve_repo_for_path, RepoId,
    RepoKind,
};
use tempfile::{tempdir, TempDir};

struct WorkspaceFixture {
    _tmp: TempDir,
    root: PathBuf,
    expected_depth4_repos: HashSet<PathBuf>,
    depth5_repo: PathBuf,
    excluded_repos: Vec<PathBuf>,
    parent_repo_path: PathBuf,
    nested_repo_paths: Vec<PathBuf>,
    wide_dir: PathBuf,
    wide_dir_expected_children: usize,
    shared_doc_path: PathBuf,
}

fn make_git_repo(path: &Path) {
    let git_dir = path.join(".git");
    fs::create_dir_all(&git_dir).unwrap();
    fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(path.join("README.md"), "# repo\n").unwrap();
}

fn make_git_pointer_repo(path: &Path, gitdir: &Path) {
    fs::create_dir_all(path).unwrap();
    fs::create_dir_all(gitdir).unwrap();
    fs::write(gitdir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(path.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
}

fn build_workspace_fixture() -> WorkspaceFixture {
    let tmp = tempdir().expect("create tempdir");
    let root = fs::canonicalize(tmp.path()).expect("canonicalize tempdir");

    let mut expected_depth4_repos = HashSet::new();

    // 1. Depth-1 primary repos (5 repos)
    for i in 0..5 {
        let p = root.join(format!("app_{i:02}"));
        make_git_repo(&p);
        expected_depth4_repos.insert(p);
    }

    // 2. Nested repos inside `app_00/packages/nested_0..2` (depth 3, parent = app_00)
    let parent_repo_path = root.join("app_00");
    let mut nested_repo_paths = Vec::new();
    for i in 0..3 {
        let nested = parent_repo_path
            .join("packages")
            .join(format!("nested_{i}"));
        make_git_repo(&nested);
        expected_depth4_repos.insert(nested.clone());
        nested_repo_paths.push(nested);
    }

    // 3. Depth-2 service repos (10 repos)
    for i in 0..10 {
        let p = root.join("services").join(format!("svc_{i:02}"));
        make_git_repo(&p);
        expected_depth4_repos.insert(p);
    }

    // 4. Linked worktree & submodule pointer repos (depth 2)
    let wt_gitdir = root.join("app_01/.git/worktrees/feat-perf");
    let wt_path = root.join("worktrees/feat-perf");
    make_git_pointer_repo(&wt_path, &wt_gitdir);
    expected_depth4_repos.insert(wt_path);

    let sub_gitdir = root.join("app_02/.git/modules/sub-core");
    let sub_path = root.join("app_02/sub-core");
    make_git_pointer_repo(&sub_path, &sub_gitdir);
    expected_depth4_repos.insert(sub_path);

    // 5. Depth-5 repo (must be skipped at max_depth=4, discovered at max_depth=5)
    let depth5_repo = root.join("deep/l2/l3/l4/too_deep_repo");
    make_git_repo(&depth5_repo);

    // 6. Non-git directory fan-out (~200 dirs across depths 2..3) to stress BFS & max_dirs
    for g in 0..10 {
        for sub in 0..18 {
            let d = root
                .join("fanout")
                .join(format!("group_{g:02}"))
                .join(format!("leaf_{sub:02}"));
            fs::create_dir_all(&d).unwrap();
        }
    }

    // 7. Excluded directories containing decoy `.git` repos & subtrees
    let mut excluded_repos = Vec::new();
    for (base, count) in [
        ("node_modules", 20usize),
        ("target", 20usize),
        ("generated_cache", 10usize),
    ] {
        let decoy_repo = root.join(base).join("decoy_repo");
        make_git_repo(&decoy_repo);
        excluded_repos.push(decoy_repo);
        for i in 0..count {
            let d = root.join(base).join(format!("pkg_{i:02}"));
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("index.js"), "module.exports = {};\n").unwrap();
        }
    }

    // 8. Non-Git shared documentation file
    let shared_docs = root.join("docs");
    fs::create_dir_all(&shared_docs).unwrap();
    let shared_doc_path = shared_docs.join("architecture.md");
    fs::write(&shared_doc_path, "# Workspace Architecture\n").unwrap();

    // 9. Wide directory with 50 subdirs + 500 files + excluded subdirs for `load_children` bench
    let wide_dir = root.join("wide_module");
    fs::create_dir_all(&wide_dir).unwrap();
    for i in 0usize..50 {
        let name = if i.is_multiple_of(2) {
            format!("Dir_{i:03}")
        } else {
            format!("dir_{i:03}")
        };
        let sub = wide_dir.join(name);
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("mod.rs"), "pub fn init() {}\n").unwrap();
    }
    for i in 0usize..500 {
        let name = if i.is_multiple_of(3) {
            format!("File_{i:03}.rs")
        } else {
            format!("file_{i:03}.rs")
        };
        fs::write(wide_dir.join(name), "// wide dir file\n").unwrap();
    }
    // Excluded directories inside `wide_dir` that must be filtered out by `load_children`
    fs::create_dir_all(wide_dir.join("node_modules/ignored")).unwrap();
    fs::create_dir_all(wide_dir.join("target/debug")).unwrap();
    fs::create_dir_all(wide_dir.join(".git")).unwrap();

    WorkspaceFixture {
        _tmp: tmp,
        root,
        expected_depth4_repos,
        depth5_repo,
        excluded_repos,
        parent_repo_path,
        nested_repo_paths,
        wide_dir,
        wide_dir_expected_children: 550,
        shared_doc_path,
    }
}

#[test]
fn perf_workspace_discovery_bounds_and_lazy_file_tree() {
    let setup_start = Instant::now();
    let fixture = build_workspace_fixture();
    let setup_ms = setup_start.elapsed().as_secs_f64() * 1000.0;

    let roots = vec![ResolvedRoot {
        path: fixture.root.clone(),
        display_name: "perf-workspace".into(),
    }];
    let mut custom_excludes = gitvein_config::DiscoveryConfig::default().exclude_dirs;
    custom_excludes.push("generated_cache".to_string());

    // 1. Bounded BFS repo discovery at max_depth=4
    let disc4_start = Instant::now();
    let disc4 = discover_workspace_repos(&roots, 4, 4_000, false, &custom_excludes);
    let disc4_elapsed = disc4_start.elapsed();

    assert!(!disc4.truncated);
    let found_roots: HashSet<PathBuf> = disc4.repos.iter().map(|r| r.root_path.clone()).collect();
    assert_eq!(found_roots, fixture.expected_depth4_repos);
    assert!(
        !found_roots.contains(&fixture.depth5_repo),
        "depth-5 repo must be pruned when max_depth=4"
    );
    for excl in &fixture.excluded_repos {
        assert!(
            !found_roots.contains(excl),
            "excluded repo {} must not be discovered",
            excl.display()
        );
    }

    // Verify nested parent_repo linking, worktree/submodule kinds, and longest-prefix lookup.
    let parent_repo = disc4
        .repo_by_root(&fixture.parent_repo_path)
        .expect("parent repo app_00 present");
    for nested_path in &fixture.nested_repo_paths {
        let nested = disc4
            .repo_by_root(nested_path)
            .expect("nested repo present");
        assert_eq!(nested.parent_repo.as_ref(), Some(&parent_repo.id));
        assert_eq!(
            resolve_repo_for_path(&disc4.repos, &nested_path.join("README.md")),
            Some(nested.id.clone())
        );
    }
    assert_eq!(
        resolve_repo_for_path(&disc4.repos, &fixture.parent_repo_path.join("README.md")),
        Some(parent_repo.id.clone())
    );
    assert_eq!(
        resolve_repo_for_path(&disc4.repos, &fixture.shared_doc_path),
        None
    );
    assert!(disc4.repos.iter().any(|r| r.kind == RepoKind::Worktree));
    assert!(disc4.repos.iter().any(|r| r.kind == RepoKind::Submodule));

    // 2. Verify max_depth=5 picks up the depth-5 repo
    let disc5 = discover_workspace_repos(&roots, 5, 4_000, false, &custom_excludes);
    assert!(!disc5.truncated);
    assert!(disc5.repo_by_root(&fixture.depth5_repo).is_some());

    // 3. Verify max_dirs bound truncates cleanly and quickly
    let bounded_start = Instant::now();
    let disc_bounded = discover_workspace_repos(&roots, 6, 40, false, &custom_excludes);
    let bounded_elapsed = bounded_start.elapsed();
    assert!(
        disc_bounded.truncated,
        "tight max_dirs=40 bound must trigger truncation on 200+ dir workspace"
    );

    // Also verify max_depth=0 inspects only the root itself
    let disc0 = discover_workspace_repos(&roots, 0, 4_000, false, &custom_excludes);
    assert!(!disc0.truncated);
    assert!(disc0.repos.is_empty());

    // 4. Lazy file-tree build & on-demand `load_children` / `toggle_dir_node`
    let tree_excludes = vec![
        "node_modules".to_string(),
        "target".to_string(),
        "generated_cache".to_string(),
    ];
    let tree_exclude_set: HashSet<String> = tree_excludes.iter().cloned().collect();
    let repo_map: HashMap<PathBuf, RepoId> = disc4
        .repos
        .iter()
        .map(|r| (r.root_path.clone(), r.id.clone()))
        .collect();

    let tree_build_start = Instant::now();
    let mut tree = build_workspace_tree(&roots, &disc4.repos, &tree_excludes);
    let tree_build_elapsed = tree_build_start.elapsed();

    assert!(!tree.is_empty());
    // Excluded directories must not appear at top level.
    for excluded_name in ["node_modules", "target", "generated_cache", ".git"] {
        assert!(
            !tree.iter().any(|n| n.name == excluded_name),
            "excluded dir '{excluded_name}' must not appear in file tree"
        );
    }
    // Laziness invariant: top-level dirs must NOT eagerly load children.
    for node in tree.iter().filter(|n| n.is_dir) {
        assert!(!node.expanded);
        assert!(!node.children_loaded);
        assert!(node.children.is_empty());
    }
    // Repo root binding attached on repo directories.
    let app0_node = tree
        .iter()
        .find(|n| n.path == fixture.parent_repo_path)
        .expect("app_00 in top-level tree");
    assert_eq!(app0_node.repo_root.as_ref(), Some(&parent_repo.id));

    // Direct `load_children` latency & ordering invariants on 550-entry wide directory.
    let load_wide_start = Instant::now();
    let wide_children = load_children(&fixture.wide_dir, 1, &repo_map, &tree_exclude_set);
    let load_wide_elapsed = load_wide_start.elapsed();

    assert_eq!(wide_children.len(), fixture.wide_dir_expected_children);
    assert!(wide_children
        .iter()
        .all(|n| n.name != "node_modules" && n.name != "target" && n.name != ".git"));
    // Directories must precede files, and each partition must be case-insensitively sorted.
    let first_file_idx = wide_children
        .iter()
        .position(|n| !n.is_dir)
        .expect("wide_dir contains files");
    assert_eq!(first_file_idx, 50);
    assert!(wide_children[..first_file_idx].iter().all(|n| n.is_dir));
    assert!(wide_children[first_file_idx..].iter().all(|n| !n.is_dir));
    assert!(wide_children[..first_file_idx].windows(2).all(|w| {
        (w[0].name.to_lowercase(), &w[0].name) <= (w[1].name.to_lowercase(), &w[1].name)
    }));
    assert!(wide_children[first_file_idx..].windows(2).all(|w| {
        (w[0].name.to_lowercase(), &w[0].name) <= (w[1].name.to_lowercase(), &w[1].name)
    }));

    // Multi-level lazy expansion via `toggle_dir_node` + `flatten_visible_nodes`.
    let initial_visible = flatten_visible_nodes(&tree).len();
    let expand_start = Instant::now();
    assert!(toggle_dir_node(
        &mut tree,
        &fixture.wide_dir,
        &repo_map,
        &tree_exclude_set
    ));
    assert!(toggle_dir_node(
        &mut tree,
        &fixture.parent_repo_path,
        &repo_map,
        &tree_exclude_set
    ));
    assert!(toggle_dir_node(
        &mut tree,
        &fixture.parent_repo_path.join("packages"),
        &repo_map,
        &tree_exclude_set
    ));
    let visible_expanded = flatten_visible_nodes(&tree).len();
    // Collapse wide_dir and verify visible count drops by exactly 550.
    assert!(toggle_dir_node(
        &mut tree,
        &fixture.wide_dir,
        &repo_map,
        &tree_exclude_set
    ));
    let visible_after_collapse = flatten_visible_nodes(&tree).len();
    let expand_elapsed = expand_start.elapsed();

    assert!(visible_expanded >= initial_visible + fixture.wide_dir_expected_children);
    assert_eq!(
        visible_expanded - visible_after_collapse,
        fixture.wide_dir_expected_children
    );

    eprintln!(
        "[perf][workspace] suite: setup={setup_ms:.2} ms, discover(depth=4, repos={})={:.2} ms, discover_bounded(max_dirs=40, truncated=true)={:.2} ms, tree_build={:.2} ms, load_children(550)={:.2} ms, toggle_expand={:.2} ms",
        disc4.repos.len(),
        disc4_elapsed.as_secs_f64() * 1000.0,
        bounded_elapsed.as_secs_f64() * 1000.0,
        tree_build_elapsed.as_secs_f64() * 1000.0,
        load_wide_elapsed.as_secs_f64() * 1000.0,
        expand_elapsed.as_secs_f64() * 1000.0,
    );

    // Generous CI-safe upper bounds for debug builds.
    assert!(
        disc4_elapsed.as_millis() < 2_000,
        "discover_workspace_repos regressed: {} ms",
        disc4_elapsed.as_millis()
    );
    assert!(
        bounded_elapsed.as_millis() < 1_000,
        "bounded max_dirs discovery regressed: {} ms",
        bounded_elapsed.as_millis()
    );
    assert!(
        tree_build_elapsed.as_millis() < 1_000,
        "build_workspace_tree regressed: {} ms",
        tree_build_elapsed.as_millis()
    );
    assert!(
        load_wide_elapsed.as_millis() < 1_000,
        "load_children(550) regressed: {} ms",
        load_wide_elapsed.as_millis()
    );
    assert!(
        expand_elapsed.as_millis() < 1_000,
        "toggle_dir_node expansion regressed: {} ms",
        expand_elapsed.as_millis()
    );
}
