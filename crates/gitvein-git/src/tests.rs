use super::*;
use gitvein_config::ResolvedRoot;
use gitvein_workspace::discover_workspace_repos;
use std::process::Command;
use std::time::Instant;
use tempfile::tempdir;

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "tester@example.com")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "tester@example.com")
        .output()
        .expect("git must run");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn nested_repo_dirty_files_do_not_pollute_parent_summary() {
    let dir = tempdir().unwrap();
    let parent = fs::canonicalize(dir.path()).unwrap().join("lib");
    let child = parent.join("proxy");
    fs::create_dir_all(&child).unwrap();

    git(&parent, &["init", "-b", "main"]);
    fs::write(parent.join("README.md"), "# lib\n").unwrap();
    git(&parent, &["add", "README.md"]);
    git(&parent, &["commit", "-m", "init lib"]);

    git(&child, &["init", "-b", "main"]);
    fs::write(child.join("VPS.md"), "# vps\n").unwrap();
    git(&child, &["add", "VPS.md"]);
    git(&child, &["commit", "-m", "init proxy"]);
    // Dirty nested child repo
    fs::write(child.join("VPS.md"), "# vps modified\n").unwrap();
    fs::write(child.join("NEW.md"), "untracked\n").unwrap();

    let disc = discover_workspace_repos(
        &[ResolvedRoot {
            path: parent.clone(),
            display_name: "lib".into(),
        }],
        4,
        4000,
        false,
        &[],
    );
    let parent_repo = disc.repo_by_root(&parent).unwrap();
    let child_repo = disc.repo_by_root(&child).unwrap();
    let service = GitService::default();

    let parent_children = disc.child_repo_roots(&parent_repo.id);
    let parent_summary = service.repo_summary(parent_repo, &parent_children).unwrap();
    let child_summary = service.repo_summary(child_repo, &[]).unwrap();

    assert_eq!(parent_summary.head_label, "main");
    assert_eq!(
        parent_summary.dirty_count, 0,
        "parent repo must not be polluted by nested child repo"
    );
    assert_eq!(child_summary.dirty_count, 2);

    // Verify commit details, uncommitted details, & uncommitted diff work end-to-end
    let page = service
        .load_graph_page(child_repo, &GraphQuery::default(), &[])
        .unwrap();
    assert_eq!(page.commits.len(), 1);
    assert!(page.uncommitted.is_some());

    let uncommitted = service.uncommitted_details(child_repo, &[]).unwrap();
    assert!(uncommitted.is_uncommitted);
    assert_eq!(uncommitted.files.len(), 2);
    assert!(uncommitted.body.is_ascii());

    let diff = service
        .file_diff(child_repo, &DiffTarget::Uncommitted, "VPS.md")
        .unwrap();
    match diff {
        DiffDocument::Text {
            total_additions,
            total_deletions,
            ..
        } => {
            assert_eq!(total_additions, 1);
            assert_eq!(total_deletions, 1);
        }
        other => panic!("expected text diff, got {other:?}"),
    }
}

#[test]
fn deleted_large_commit_file_and_renamed_compare_diff() {
    let dir = tempdir().unwrap();
    let repo_dir = fs::canonicalize(dir.path()).unwrap().join("repo");
    fs::create_dir_all(&repo_dir).unwrap();

    git(&repo_dir, &["init", "-b", "main"]);
    fs::write(repo_dir.join("big.txt"), "x".repeat(2048)).unwrap();
    fs::write(repo_dir.join("old_name.rs"), "fn a() {}\nfn b() {}\n").unwrap();
    git(&repo_dir, &["add", "."]);
    git(&repo_dir, &["commit", "-m", "initial"]);

    // Delete big.txt and rename old_name.rs -> new_name.rs with a small edit
    fs::remove_file(repo_dir.join("big.txt")).unwrap();
    fs::remove_file(repo_dir.join("old_name.rs")).unwrap();
    fs::write(repo_dir.join("new_name.rs"), "fn a() {}\nfn b_v2() {}\n").unwrap();
    git(&repo_dir, &["add", "-A"]);
    git(&repo_dir, &["commit", "-m", "delete big and rename"]);

    let disc = discover_workspace_repos(
        &[ResolvedRoot {
            path: repo_dir.clone(),
            display_name: "repo".into(),
        }],
        4,
        4000,
        false,
        &[],
    );
    let repo = disc.repo_by_root(&repo_dir).unwrap();
    let service = GitService::new(1024); // 1 KiB limit
    let page = service
        .load_graph_page(repo, &GraphQuery::default(), &[])
        .unwrap();
    assert_eq!(page.commits.len(), 2);
    let head = &page.commits[0].hash;
    let base = &page.commits[1].hash;

    // Deleted file > 1 KiB must be guarded as TooLarge rather than diffing full content
    let del_diff = service
        .file_diff(repo, &DiffTarget::Commit(head.clone()), "big.txt")
        .unwrap();
    assert!(matches!(
        del_diff,
        DiffDocument::TooLarge {
            size_bytes: 2048,
            limit_bytes: 1024,
            ..
        }
    ));

    // Compare diff with old_path diffs old_name.rs against new_name.rs (only 1 line changed)
    let ren_diff = service
        .file_diff_with_old_path(
            repo,
            &DiffTarget::Compare {
                from: base.clone(),
                to: head.clone(),
            },
            "new_name.rs",
            Some("old_name.rs"),
        )
        .unwrap();
    match ren_diff {
        DiffDocument::Text {
            total_additions,
            total_deletions,
            ..
        } => {
            assert_eq!(total_additions, 1);
            assert_eq!(total_deletions, 1);
        }
        other => panic!("expected text diff for rename, got {other:?}"),
    }
}

fn make_repo(base: &Path, name: &str) -> DiscoveredRepo {
    let dir = base.join(name);
    fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-b", "main"]);
    fs::write(dir.join("README.md"), format!("# {name}\n")).unwrap();
    git(&dir, &["add", "README.md"]);
    git(&dir, &["commit", "-m", "init"]);
    let canonical = fs::canonicalize(&dir).unwrap();
    let disc = discover_workspace_repos(
        &[ResolvedRoot {
            path: canonical.clone(),
            display_name: name.into(),
        }],
        2,
        1000,
        false,
        &[],
    );
    disc.repo_by_root(&canonical).unwrap().clone()
}

#[test]
fn lru_eviction_and_retain_repos_bound_cached_engines() {
    let dir = tempdir().unwrap();
    let r1 = make_repo(dir.path(), "r1");
    let r2 = make_repo(dir.path(), "r2");
    let r3 = make_repo(dir.path(), "r3");

    let service = GitService::with_max_cached_engines(DEFAULT_MAX_DIFF_FILE_BYTES, 2);
    let e1 = service.engine_for(&r1).unwrap();
    let _e2 = service.engine_for(&r2).unwrap();
    assert_eq!(service.cached_engine_count(), 2);

    // Touch r1 so r2 is the LRU entry, then open r3 -> r2 gets evicted.
    let e1_again = service.engine_for(&r1).unwrap();
    assert!(Arc::ptr_eq(&e1, &e1_again));
    let e3 = service.engine_for(&r3).unwrap();
    assert_eq!(service.cached_engine_count(), 2);

    // r1 and r3 remain cached; drop external refs so retain_repos can close evicted handles.
    drop(e1);
    drop(e1_again);
    drop(e3);
    let mut active = HashSet::new();
    active.insert(r3.id.clone());
    service.retain_repos(&active);
    assert_eq!(service.cached_engine_count(), 1);

    // Retaining an empty set clears all cached engines.
    service.retain_repos(&HashSet::new());
    assert_eq!(service.cached_engine_count(), 0);
}

#[test]
fn atomic_max_diff_file_bytes_updates_without_mut_ref() {
    let dir = tempdir().unwrap();
    let repo = make_repo(dir.path(), "atomic_limit");
    fs::write(repo.root_path.join("data.txt"), "a".repeat(200)).unwrap();
    git(&repo.root_path, &["add", "data.txt"]);
    git(&repo.root_path, &["commit", "-m", "add data"]);

    let service = Arc::new(GitService::new(100));
    assert_eq!(service.max_diff_file_bytes(), 100);
    let page = service
        .load_graph_page(&repo, &GraphQuery::default(), &[])
        .unwrap();
    let head = &page.commits[0].hash;

    // With 100-byte limit -> TooLarge
    let diff_small = service
        .file_diff(&repo, &DiffTarget::Commit(head.clone()), "data.txt")
        .unwrap();
    assert!(matches!(
        diff_small,
        DiffDocument::TooLarge {
            size_bytes: 200,
            limit_bytes: 100,
            ..
        }
    ));

    // Hot-update via &self on Arc<GitService> -> now renders as Text
    service.set_max_diff_file_bytes(1024);
    assert_eq!(service.max_diff_file_bytes(), 1024);
    let diff_raised = service
        .file_diff(&repo, &DiffTarget::Commit(head.clone()), "data.txt")
        .unwrap();
    assert!(matches!(
        diff_raised,
        DiffDocument::Text {
            total_additions: 1,
            total_deletions: 0,
            ..
        }
    ));
}

#[test]
fn unified_commit_diff_handles_root_edit_delete_rename_and_legacy_encodings() {
    let dir = tempdir().unwrap();
    let repo_dir = fs::canonicalize(dir.path()).unwrap().join("unified");
    fs::create_dir_all(&repo_dir).unwrap();
    git(&repo_dir, &["init", "-b", "main"]);

    // Commit 1 (root): UTF-8, GBK, UTF-16LE BOM, and a file to delete later
    fs::write(
        repo_dir.join("main.rs"),
        "fn main() {\n    println!(\"v1\");\n}\n",
    )
    .unwrap();
    fs::write(repo_dir.join("obsolete.txt"), "bye1\nbye2\n").unwrap();
    let (gbk_v1, _, _) = encoding_rs::GB18030.encode("标题\n旧内容\n");
    fs::write(repo_dir.join("gbk.txt"), &*gbk_v1).unwrap();
    let mut u16_v1 = vec![0xFF, 0xFE];
    for unit in "header\nold_val\n".encode_utf16() {
        u16_v1.extend_from_slice(&unit.to_le_bytes());
    }
    fs::write(repo_dir.join("utf16.txt"), &u16_v1).unwrap();
    git(&repo_dir, &["add", "."]);
    git(&repo_dir, &["commit", "-m", "root commit"]);

    // Commit 2: normal edit, delete, rename+edit, GBK edit, UTF-16LE edit
    fs::write(
        repo_dir.join("main.rs"),
        "fn main() {\n    println!(\"v2\");\n}\n",
    )
    .unwrap();
    fs::remove_file(repo_dir.join("obsolete.txt")).unwrap();
    fs::write(
        repo_dir.join("renamed.rs"),
        "fn main() {\n    println!(\"v1\");\n    println!(\"extra\");\n}\n",
    )
    .unwrap();
    let (gbk_v2, _, _) = encoding_rs::GB18030.encode("标题\n新内容\n");
    fs::write(repo_dir.join("gbk.txt"), &*gbk_v2).unwrap();
    let mut u16_v2 = vec![0xFF, 0xFE];
    for unit in "header\nnew_val\n".encode_utf16() {
        u16_v2.extend_from_slice(&unit.to_le_bytes());
    }
    fs::write(repo_dir.join("utf16.txt"), &u16_v2).unwrap();
    git(&repo_dir, &["add", "-A"]);
    git(&repo_dir, &["commit", "-m", "second commit"]);

    let disc = discover_workspace_repos(
        &[ResolvedRoot {
            path: repo_dir.clone(),
            display_name: "unified".into(),
        }],
        2,
        1000,
        false,
        &[],
    );
    let repo = disc.repo_by_root(&repo_dir).unwrap();
    let service = GitService::default();
    let page = service
        .load_graph_page(repo, &GraphQuery::default(), &[])
        .unwrap();
    assert_eq!(page.commits.len(), 2);
    let head = &page.commits[0].hash;
    let root = &page.commits[1].hash;

    // 1. Root commit diff: all lines added, 0 deletions
    let root_diff = service
        .file_diff(repo, &DiffTarget::Commit(root.clone()), "main.rs")
        .unwrap();
    assert!(matches!(
        root_diff,
        DiffDocument::Text {
            total_additions: 3,
            total_deletions: 0,
            ..
        }
    ));

    // 2. Normal edit on commit 2: 1 addition, 1 deletion
    let edit_diff = service
        .file_diff(repo, &DiffTarget::Commit(head.clone()), "main.rs")
        .unwrap();
    assert!(matches!(
        edit_diff,
        DiffDocument::Text {
            total_additions: 1,
            total_deletions: 1,
            ..
        }
    ));

    // 3. Deleted file on commit 2: 0 additions, 2 deletions
    let del_diff = service
        .file_diff(repo, &DiffTarget::Commit(head.clone()), "obsolete.txt")
        .unwrap();
    assert!(matches!(
        del_diff,
        DiffDocument::Text {
            total_additions: 0,
            total_deletions: 2,
            ..
        }
    ));

    // 4. Renamed file diff with old_path: diffs parent's main.rs against head's renamed.rs (+1/-0)
    let ren_diff = service
        .file_diff_with_old_path(
            repo,
            &DiffTarget::Commit(head.clone()),
            "renamed.rs",
            Some("main.rs"),
        )
        .unwrap();
    assert!(matches!(
        ren_diff,
        DiffDocument::Text {
            total_additions: 1,
            total_deletions: 0,
            ..
        }
    ));

    // 5. GBK commit diff decodes cleanly as Text (not Binary)
    let gbk_diff = service
        .file_diff(repo, &DiffTarget::Commit(head.clone()), "gbk.txt")
        .unwrap();
    match gbk_diff {
        DiffDocument::Text {
            hunks,
            total_additions,
            total_deletions,
            ..
        } => {
            assert_eq!(total_additions, 1);
            assert_eq!(total_deletions, 1);
            assert!(hunks[0].lines.iter().any(|l| l.content == "新内容"));
        }
        other => panic!("expected text diff for GBK commit file, got {other:?}"),
    }

    // 6. UTF-16LE BOM commit diff decodes cleanly as Text (not Binary)
    let u16_diff = service
        .file_diff(repo, &DiffTarget::Commit(head.clone()), "utf16.txt")
        .unwrap();
    match u16_diff {
        DiffDocument::Text {
            hunks,
            total_additions,
            total_deletions,
            ..
        } => {
            assert_eq!(total_additions, 1);
            assert_eq!(total_deletions, 1);
            assert!(hunks[0].lines.iter().any(|l| l.content == "new_val"));
        }
        other => panic!("expected text diff for UTF-16LE commit file, got {other:?}"),
    }

    // 7. Incremental pagination slice returns tail commits cleanly
    let slice = service
        .load_graph_commits_slice(repo, &GraphQuery::default(), 1)
        .unwrap();
    assert_eq!(slice.total_loaded, 2);
    assert_eq!(slice.commits.len(), 1);
    assert_eq!(slice.commits[0].hash, *root);
}

fn git_as(dir: &Path, args: &[&str], author_name: &str, author_email: &str) {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", author_name)
        .env("GIT_AUTHOR_EMAIL", author_email)
        .env("GIT_COMMITTER_NAME", author_name)
        .env("GIT_COMMITTER_EMAIL", author_email)
        .output()
        .expect("git must run");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn diff_context_lines_and_file_diff_with_context_expand_hunks() {
    let dir = tempdir().unwrap();
    let repo_dir = fs::canonicalize(dir.path()).unwrap().join("ctx_repo");
    fs::create_dir_all(&repo_dir).unwrap();
    git(&repo_dir, &["init", "-b", "main"]);

    let v1_lines: Vec<String> = (1..=25).map(|i| format!("row_{i}")).collect();
    let mut v2_lines = v1_lines.clone();
    v2_lines[3] = "row_4_changed".to_string();
    v2_lines[21] = "row_22_changed".to_string();

    fs::write(
        repo_dir.join("notes.txt"),
        format!("{}\n", v1_lines.join("\n")),
    )
    .unwrap();
    git(&repo_dir, &["add", "notes.txt"]);
    git(&repo_dir, &["commit", "-m", "v1"]);

    fs::write(
        repo_dir.join("notes.txt"),
        format!("{}\n", v2_lines.join("\n")),
    )
    .unwrap();
    git(&repo_dir, &["add", "notes.txt"]);
    git(&repo_dir, &["commit", "-m", "v2"]);

    let disc = discover_workspace_repos(
        &[ResolvedRoot {
            path: repo_dir.clone(),
            display_name: "ctx_repo".into(),
        }],
        2,
        1000,
        false,
        &[],
    );
    let repo = disc.repo_by_root(&repo_dir).unwrap();
    let service = GitService::default();
    let page = service
        .load_graph_page(repo, &GraphQuery::default(), &[])
        .unwrap();
    let head = &page.commits[0].hash;

    // Default context: 2 separate hunks with total line counts = 25
    let default_doc = service
        .file_diff(repo, &DiffTarget::Commit(head.clone()), "notes.txt")
        .unwrap();
    match default_doc {
        DiffDocument::Text {
            hunks,
            old_line_count,
            new_line_count,
            ..
        } => {
            assert_eq!(old_line_count, 25);
            assert_eq!(new_line_count, 25);
            assert_eq!(hunks.len(), 2);
            assert_eq!(hunks[0].old_start, 1);
            assert_eq!(hunks[0].old_count, 7);
            assert_eq!(hunks[1].old_start, 19);
            assert_eq!(hunks[1].old_count, 7);
        }
        other => panic!("expected text diff, got {other:?}"),
    }

    // Targeted context expansion between hunk 0 (ends at line 7) and hunk 1 (starts at line 19)
    let expanded = service
        .diff_context_lines(
            repo,
            &DiffTarget::Commit(head.clone()),
            "notes.txt",
            None,
            8,
            8,
            11,
        )
        .unwrap();
    assert_eq!(expanded.len(), 11);
    assert_eq!(expanded[0].kind, DiffLineKind::Context);
    assert_eq!(expanded[0].old_lineno, Some(8));
    assert_eq!(expanded[0].new_lineno, Some(8));
    assert_eq!(expanded[0].content, "row_8");
    assert_eq!(expanded[10].old_lineno, Some(18));
    assert_eq!(expanded[10].content, "row_18");

    // Full-file context via file_diff_with_context(..., usize::MAX)
    let full_doc = service
        .file_diff_with_context(
            repo,
            &DiffTarget::Commit(head.clone()),
            "notes.txt",
            None,
            usize::MAX,
        )
        .unwrap();
    match full_doc {
        DiffDocument::Text { hunks, .. } => {
            assert_eq!(hunks.len(), 1);
            assert_eq!(hunks[0].old_start, 1);
            assert_eq!(hunks[0].old_count, 25);
        }
        other => panic!("expected text diff, got {other:?}"),
    }
}

#[test]
fn search_history_file_at_revision_tag_details_authors_and_author_filter() {
    let dir = tempdir().unwrap();
    let repo_dir = fs::canonicalize(dir.path()).unwrap().join("rich_repo");
    fs::create_dir_all(&repo_dir).unwrap();
    git(&repo_dir, &["init", "-b", "main"]);

    // Commit 1 by Alice: UTF-8, GB18030, and binary PNG
    fs::write(
        repo_dir.join("app.rs"),
        "fn main() {\n    println!(\"v1\");\n}\n",
    )
    .unwrap();
    let (gbk_bytes, _, _) = encoding_rs::GB18030.encode("中文第一行\n中文第二行\n");
    fs::write(repo_dir.join("legacy.txt"), &*gbk_bytes).unwrap();
    let png_bytes = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x01, 0x02,
    ];
    fs::write(repo_dir.join("logo.png"), &png_bytes).unwrap();
    git_as(&repo_dir, &["add", "."], "Alice", "alice@example.com");
    git_as(
        &repo_dir,
        &["commit", "-m", "feat(core): initial bootstrap"],
        "Alice",
        "alice@example.com",
    );
    git_as(
        &repo_dir,
        &["tag", "v0.1-light"],
        "Alice",
        "alice@example.com",
    );

    // Commit 2 by Bob: update app.rs + add large.txt
    fs::write(
        repo_dir.join("app.rs"),
        "fn main() {\n    println!(\"v2\");\n}\n",
    )
    .unwrap();
    fs::write(repo_dir.join("large.txt"), "Z".repeat(2048)).unwrap();
    git_as(&repo_dir, &["add", "."], "Bob", "bob@example.com");
    git_as(
        &repo_dir,
        &["commit", "-m", "fix(auth): resolve TOKEN refresh bug"],
        "Bob",
        "bob@example.com",
    );

    // Commit 3 by Alice: annotated tag on HEAD
    fs::write(repo_dir.join("README.md"), "# Rich Repo\n").unwrap();
    git_as(
        &repo_dir,
        &["add", "README.md"],
        "Alice",
        "alice@example.com",
    );
    git_as(
        &repo_dir,
        &["commit", "-m", "docs: mention token setup"],
        "Alice",
        "alice@example.com",
    );
    git_as(
        &repo_dir,
        &["tag", "-a", "v1.0.0", "-m", "Release 1.0.0 notes"],
        "Release Bot",
        "bot@example.com",
    );

    // Stage a change in index and write a different change to working tree
    fs::write(repo_dir.join("app.rs"), "staged_line\n").unwrap();
    git(&repo_dir, &["add", "app.rs"]);
    fs::write(repo_dir.join("app.rs"), "working_tree_line\n").unwrap();

    let disc = discover_workspace_repos(
        &[ResolvedRoot {
            path: repo_dir.clone(),
            display_name: "rich_repo".into(),
        }],
        2,
        1000,
        false,
        &[],
    );
    let repo = disc.repo_by_root(&repo_dir).unwrap();
    let service = GitService::new(1024); // 1 KiB limit to test TooLarge

    // 1. search_history: case-insensitive regex + limit + empty query guard
    assert!(service.search_history(repo, "   ", 10).unwrap().is_empty());
    assert!(service.search_history(repo, "token", 0).unwrap().is_empty());
    let all_token_hits = service.search_history(repo, "token", 10).unwrap();
    assert_eq!(all_token_hits.len(), 2);
    assert!(all_token_hits.iter().any(|h| h.subject.contains("TOKEN")));
    assert!(all_token_hits
        .iter()
        .any(|h| h.subject.contains("token setup")));
    let limited_hits = service.search_history(repo, "token", 1).unwrap();
    assert_eq!(limited_hits.len(), 1);
    assert_eq!(limited_hits[0].short_hash.len(), 7);
    assert!(service.search_history(repo, "[unclosed", 10).is_err());

    // 2. file_at_revision: UTF-8, GB18030, Binary, TooLarge, INDEX, WORKING_TREE, path guard
    let page = service
        .load_graph_page(repo, &GraphQuery::default(), &[])
        .unwrap();
    assert_eq!(page.commits.len(), 3);
    let first_commit = &page.commits[2].hash;
    let head_commit = &page.commits[0].hash;

    match service
        .file_at_revision(repo, first_commit, "app.rs")
        .unwrap()
    {
        RevisionFileContent::Text {
            content,
            encoding,
            line_count,
        } => {
            assert_eq!(encoding, "UTF-8");
            assert_eq!(line_count, 3);
            assert!(content.contains("v1"));
        }
        other => panic!("expected UTF-8 text, got {other:?}"),
    }

    match service
        .file_at_revision(repo, first_commit, "legacy.txt")
        .unwrap()
    {
        RevisionFileContent::Text {
            content,
            encoding,
            line_count,
        } => {
            assert_eq!(encoding, "GB18030");
            assert_eq!(line_count, 2);
            assert_eq!(content, "中文第一行\n中文第二行\n");
        }
        other => panic!("expected GB18030 text, got {other:?}"),
    }

    match service
        .file_at_revision(repo, first_commit, "logo.png")
        .unwrap()
    {
        RevisionFileContent::Binary { bytes } => assert_eq!(bytes, png_bytes),
        other => panic!("expected Binary, got {other:?}"),
    }

    match service
        .file_at_revision(repo, head_commit, "large.txt")
        .unwrap()
    {
        RevisionFileContent::TooLarge { size_bytes } => assert_eq!(size_bytes, 2048),
        other => panic!("expected TooLarge, got {other:?}"),
    }

    match service
        .file_at_revision(repo, INDEX_REVISION, "app.rs")
        .unwrap()
    {
        RevisionFileContent::Text { content, .. } => assert_eq!(content, "staged_line\n"),
        other => panic!("expected indexed text, got {other:?}"),
    }

    match service
        .file_at_revision(repo, WORKING_TREE_REVISION, "app.rs")
        .unwrap()
    {
        RevisionFileContent::Text { content, .. } => {
            assert_eq!(content, "working_tree_line\n");
        }
        other => panic!("expected working tree text, got {other:?}"),
    }

    assert!(service
        .file_at_revision(repo, WORKING_TREE_REVISION, "../escape.txt")
        .is_err());
    assert!(service
        .file_at_revision(repo, head_commit, "does_not_exist.rs")
        .is_err());

    // 3. tag_details: annotated vs lightweight vs missing
    let annotated = service.tag_details(repo, "v1.0.0").unwrap();
    assert_eq!(annotated.name, "v1.0.0");
    assert!(annotated.is_annotated);
    assert_eq!(annotated.tagger_name, "Release Bot");
    assert_eq!(annotated.tagger_email, "bot@example.com");
    assert!(annotated.tagger_date > 0);
    assert_eq!(annotated.message, "Release 1.0.0 notes");

    let lightweight = service.tag_details(repo, "v0.1-light").unwrap();
    assert_eq!(lightweight.name, "v0.1-light");
    assert!(!lightweight.is_annotated);
    assert!(lightweight.tagger_name.is_empty());
    assert!(lightweight.message.contains("initial bootstrap"));

    assert!(service.tag_details(repo, "no-such-tag").is_err());

    // 4. repo_authors: distinct sorted authors
    let authors = service.repo_authors(repo).unwrap();
    assert_eq!(
        authors,
        vec![
            RepoAuthor {
                name: "Alice".to_string(),
                email: "alice@example.com".to_string(),
            },
            RepoAuthor {
                name: "Bob".to_string(),
                email: "bob@example.com".to_string(),
            },
        ]
    );

    // 5. Author-filtered GraphQuery (both load_graph_page and load_graph_commits_slice)
    let bob_query = GraphQuery {
        author: Some("Bob".to_string()),
        ..Default::default()
    };
    let bob_page = service.load_graph_page(repo, &bob_query, &[]).unwrap();
    assert_eq!(bob_page.commits.len(), 1);
    assert_eq!(bob_page.commits[0].author, "Bob");
    assert!(bob_page.uncommitted.is_none());

    let alice_query = GraphQuery {
        author: Some("Alice".to_string()),
        ..Default::default()
    };
    let alice_slice = service
        .load_graph_commits_slice(repo, &alice_query, 1)
        .unwrap();
    assert_eq!(alice_slice.total_loaded, 2);
    assert_eq!(alice_slice.commits.len(), 1);
    assert_eq!(alice_slice.commits[0].author, "Alice");
}

#[test]
fn repo_authors_returns_empty_for_unborn_repo() {
    let dir = tempdir().unwrap();
    let repo_dir = fs::canonicalize(dir.path()).unwrap().join("empty_repo");
    fs::create_dir_all(&repo_dir).unwrap();
    git(&repo_dir, &["init", "-b", "main"]);

    let disc = discover_workspace_repos(
        &[ResolvedRoot {
            path: repo_dir.clone(),
            display_name: "empty_repo".into(),
        }],
        2,
        1000,
        false,
        &[],
    );
    let repo = disc.repo_by_root(&repo_dir).unwrap();
    let service = GitService::default();
    assert!(service.repo_authors(repo).unwrap().is_empty());
}

#[test]
#[ignore = "local benchmark against ~/Share workspaces (run with --ignored --nocapture)"]
fn real_repo_benchmark_on_share() {
    let home = std::env::var("HOME").unwrap();
    let fusion = PathBuf::from(&home).join("Share/repo/e-commerce/fusion");
    if fusion.exists() {
        let t0 = Instant::now();
        let disc = discover_workspace_repos(
            &[ResolvedRoot {
                path: fusion.clone(),
                display_name: "fusion".into(),
            }],
            4,
            4000,
            false,
            &["dev-data".into(), "logs".into(), "temp".into()],
        );
        let disc_ms = t0.elapsed().as_millis();
        let service = Arc::new(GitService::default());

        let t1 = Instant::now();
        std::thread::scope(|s| {
            let handles: Vec<_> = disc
                .repos
                .iter()
                .map(|repo| {
                    let svc = Arc::clone(&service);
                    let children = disc.child_repo_roots(&repo.id);
                    s.spawn(move || svc.repo_summary(repo, &children))
                })
                .collect();
            for h in handles {
                let summary = h.join().unwrap().unwrap();
                eprintln!(
                    "  repo={} branch={} dirty={}",
                    summary.repo_id, summary.head_label, summary.dirty_count
                );
            }
        });
        let summary_ms = t1.elapsed().as_millis();
        eprintln!(
            "fusion discovery={}ms ({} repos), concurrent summary={}ms",
            disc_ms,
            disc.repos.len(),
            summary_ms
        );

        if let Some(first) = disc.repos.first() {
            let t2 = Instant::now();
            let page = service
                .load_graph_page(first, &GraphQuery::default(), &[])
                .unwrap();
            eprintln!(
                "first repo '{}' load_graph_page ({} commits) = {}ms",
                first.name,
                page.commits.len(),
                t2.elapsed().as_millis()
            );
        }
    }

    let lib = PathBuf::from(&home).join("Share/lib");
    if lib.exists() {
        let disc = discover_workspace_repos(
            &[ResolvedRoot {
                path: lib.clone(),
                display_name: "lib".into(),
            }],
            4,
            4000,
            false,
            &[],
        );
        eprintln!(
            "lib discovered {} repos: {:?}",
            disc.repos.len(),
            disc.repos.iter().map(|r| &r.name).collect::<Vec<_>>()
        );
        let service = GitService::default();
        for repo in &disc.repos {
            let children = disc.child_repo_roots(&repo.id);
            let summary = service.repo_summary(repo, &children).unwrap();
            eprintln!(
                "  lib repo={} branch={} dirty={} parent={:?}",
                repo.name, summary.head_label, summary.dirty_count, repo.parent_repo
            );
        }
    }
}
