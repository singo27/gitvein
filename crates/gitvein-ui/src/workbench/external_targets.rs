//! External CLI / single-instance IPC target path resolution, workspace matching,
//! and ephemeral workspace planning for `WorkbenchWindow`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gitvein_config::WorkspaceConfig;
use gitvein_workspace::RepoId;
use gpui::{Context, Window};

use super::WorkbenchWindow;

#[derive(Debug, Clone, PartialEq, Eq)]
enum ExternalTargetKind {
    CodeWorkspace(PathBuf),
    Directory(PathBuf),
    File(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WorkspaceMatchCandidate {
    id: String,
    roots: Vec<PathBuf>,
    code_workspace: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ExternalWorkspaceResolution {
    KeepActive,
    SwitchExisting(String),
    AddEphemeral(WorkspaceConfig),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExternalTargetPlan {
    workspace: ExternalWorkspaceResolution,
    files_to_open: Vec<PathBuf>,
}

impl WorkbenchWindow {
    /// Resolves incoming CLI / single-instance IPC target paths (directories, `.code-workspace`,
    /// or individual files) off the UI thread, switches to a matching or ephemeral workspace
    /// (respecting dirty-save prompts), and opens any requested file(s) in `DockManager`.
    pub fn open_external_targets(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        let workspaces_snapshot = self.config.workspaces.clone();
        let active_ws_id = self.active_workspace_id.clone();

        cx.spawn_in(window, async move |this, cx| {
            let plan = cx
                .background_executor()
                .spawn(async move {
                    let targets = resolve_and_classify_external_targets(&paths);
                    let candidates = resolve_workspace_match_candidates(&workspaces_snapshot);
                    plan_external_targets(&targets, &candidates, &active_ws_id)
                })
                .await;

            let Some(plan) = plan else {
                return;
            };

            let _ = this.update_in(cx, |wb, window, cx| {
                wb.apply_external_target_plan(plan, window, cx);
            });
        })
        .detach();
    }

    fn apply_external_target_plan(
        &mut self,
        plan: ExternalTargetPlan,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target_ws_id =
            match plan.workspace {
                ExternalWorkspaceResolution::KeepActive => self.active_workspace_id.clone(),
                ExternalWorkspaceResolution::SwitchExisting(id) => id,
                ExternalWorkspaceResolution::AddEphemeral(ws_cfg) => {
                    // Re-check deduplication against live workspaces in case two IPC requests raced.
                    if let Some(existing) = self.config.workspaces.iter().find(|w| {
                        w.roots == ws_cfg.roots && w.code_workspace == ws_cfg.code_workspace
                    }) {
                        existing.id.clone()
                    } else {
                        let existing_ids: HashSet<String> = self
                            .config
                            .workspaces
                            .iter()
                            .map(|w| w.id.clone())
                            .collect();
                        let mut cfg = ws_cfg;
                        if existing_ids.contains(&cfg.id) {
                            cfg.id = format!(
                                "cli-{}",
                                WorkspaceConfig::unique_id(&cfg.name, &existing_ids)
                            );
                        }
                        let id = cfg.id.clone();
                        // Ephemeral only — never written to config.toml
                        self.config.workspaces.insert(0, cfg);
                        id
                    }
                }
            };

        if target_ws_id == self.active_workspace_id {
            if self.active_runtime().is_some() {
                for file in plan.files_to_open {
                    self.open_document_canonical(file, false, false, None, window, cx);
                }
            } else {
                // Workspace is still loading asynchronously (e.g. cold start); queue files.
                self.pending_post_switch_files.extend(plan.files_to_open);
            }
            cx.notify();
            return;
        }

        self.pending_post_switch_files = plan.files_to_open;
        self.request_switch_workspace(target_ws_id, window, cx);
    }
}

fn is_code_workspace_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("code-workspace"))
}

fn resolve_and_classify_external_targets(raw_paths: &[PathBuf]) -> Vec<ExternalTargetKind> {
    let mut out = Vec::with_capacity(raw_paths.len());
    for raw in raw_paths {
        let expanded = gitvein_config::expand_tilde(&raw.to_string_lossy());
        let canonical = std::fs::canonicalize(&expanded).unwrap_or(expanded);
        if is_code_workspace_path(&canonical) {
            out.push(ExternalTargetKind::CodeWorkspace(canonical));
        } else if canonical.is_dir() {
            out.push(ExternalTargetKind::Directory(canonical));
        } else if canonical.is_file() {
            out.push(ExternalTargetKind::File(canonical));
        }
    }
    out
}

fn resolve_workspace_match_candidates(
    workspaces: &[WorkspaceConfig],
) -> Vec<WorkspaceMatchCandidate> {
    workspaces
        .iter()
        .map(|ws| {
            let roots = ws
                .roots
                .iter()
                .map(|r| {
                    let p = gitvein_config::expand_tilde(r);
                    std::fs::canonicalize(&p).unwrap_or(p)
                })
                .collect();
            let code_workspace = ws.code_workspace.as_deref().map(|cw| {
                let p = gitvein_config::expand_tilde(cw);
                std::fs::canonicalize(&p).unwrap_or(p)
            });
            WorkspaceMatchCandidate {
                id: ws.id.clone(),
                roots,
                code_workspace,
            }
        })
        .collect()
}

fn find_matching_workspace_for_path(
    target: &Path,
    is_code_ws: bool,
    candidates: &[WorkspaceMatchCandidate],
    active_ws_id: &str,
) -> Option<String> {
    if is_code_ws {
        return candidates
            .iter()
            .find(|c| c.code_workspace.as_deref() == Some(target))
            .map(|c| c.id.clone());
    }

    // Score by (exact_match, deepest root component count, is_active_workspace)
    let mut best: Option<(bool, usize, bool, String)> = None;
    for cand in candidates {
        for root in &cand.roots {
            if target == root || target.starts_with(root) {
                let exact = target == root;
                let depth = root.components().count();
                let is_active = cand.id == active_ws_id;
                let key = (exact, depth, is_active);
                let replace = match &best {
                    None => true,
                    Some((b_exact, b_depth, b_active, _)) => key > (*b_exact, *b_depth, *b_active),
                };
                if replace {
                    best = Some((exact, depth, is_active, cand.id.clone()));
                }
            }
        }
    }
    best.map(|(_, _, _, id)| id)
}

fn build_ephemeral_workspace_config(
    target: &Path,
    is_code_ws: bool,
    existing_ids: &HashSet<String>,
) -> WorkspaceConfig {
    let name = if is_code_ws {
        target
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Workspace".to_string())
    } else {
        target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Workspace".to_string())
    };
    let mut id = format!("cli-{}", name.to_lowercase().replace(' ', "-"));
    if existing_ids.contains(&id) {
        let path_hash = RepoId::from_canonical_path(target);
        id = format!("{id}-{}", &path_hash.0[..path_hash.0.len().min(12)]);
    }
    if existing_ids.contains(&id) {
        id = format!("cli-{}", WorkspaceConfig::unique_id(&name, existing_ids));
    }

    WorkspaceConfig {
        id,
        name,
        short_label: None,
        roots: if is_code_ws {
            Vec::new()
        } else {
            vec![target.to_string_lossy().into_owned()]
        },
        code_workspace: if is_code_ws {
            Some(target.to_string_lossy().into_owned())
        } else {
            None
        },
        max_depth: None,
        exclude_dirs: Vec::new(),
        ephemeral: true,
    }
}

fn plan_external_targets(
    targets: &[ExternalTargetKind],
    candidates: &[WorkspaceMatchCandidate],
    active_ws_id: &str,
) -> Option<ExternalTargetPlan> {
    if targets.is_empty() {
        return None;
    }

    let mut files_to_open: Vec<PathBuf> = Vec::new();
    let mut seen_files: HashSet<PathBuf> = HashSet::new();
    let mut primary_code_ws: Option<&Path> = None;
    let mut primary_dir: Option<&Path> = None;

    for t in targets {
        match t {
            ExternalTargetKind::CodeWorkspace(p) => {
                if primary_code_ws.is_none() {
                    primary_code_ws = Some(p.as_path());
                }
            }
            ExternalTargetKind::Directory(p) => {
                if primary_dir.is_none() {
                    primary_dir = Some(p.as_path());
                }
            }
            ExternalTargetKind::File(p) => {
                if seen_files.insert(p.clone()) {
                    files_to_open.push(p.clone());
                }
            }
        }
    }

    let existing_ids: HashSet<String> = candidates.iter().map(|c| c.id.clone()).collect();

    let workspace =
        if let Some(cw_path) = primary_code_ws {
            match find_matching_workspace_for_path(cw_path, true, candidates, active_ws_id) {
                Some(id) if id == active_ws_id => ExternalWorkspaceResolution::KeepActive,
                Some(id) => ExternalWorkspaceResolution::SwitchExisting(id),
                None => ExternalWorkspaceResolution::AddEphemeral(
                    build_ephemeral_workspace_config(cw_path, true, &existing_ids),
                ),
            }
        } else if let Some(dir_path) = primary_dir {
            match find_matching_workspace_for_path(dir_path, false, candidates, active_ws_id) {
                Some(id) if id == active_ws_id => ExternalWorkspaceResolution::KeepActive,
                Some(id) => ExternalWorkspaceResolution::SwitchExisting(id),
                None => ExternalWorkspaceResolution::AddEphemeral(
                    build_ephemeral_workspace_config(dir_path, false, &existing_ids),
                ),
            }
        } else {
            let first_file = files_to_open.first()?;
            match find_matching_workspace_for_path(first_file, false, candidates, active_ws_id) {
                Some(id) if id == active_ws_id => ExternalWorkspaceResolution::KeepActive,
                Some(id) => ExternalWorkspaceResolution::SwitchExisting(id),
                None => {
                    let parent = first_file.parent().unwrap_or(first_file.as_path());
                    ExternalWorkspaceResolution::AddEphemeral(build_ephemeral_workspace_config(
                        parent,
                        false,
                        &existing_ids,
                    ))
                }
            }
        };

    Some(ExternalTargetPlan {
        workspace,
        files_to_open,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws_cand(id: &str, roots: &[&str], cw: Option<&str>) -> WorkspaceMatchCandidate {
        WorkspaceMatchCandidate {
            id: id.to_string(),
            roots: roots.iter().map(PathBuf::from).collect(),
            code_workspace: cw.map(PathBuf::from),
        }
    }

    #[test]
    fn external_targets_match_existing_workspace_and_prefer_deepest_root() {
        let candidates = vec![
            ws_cand("parent-ws", &["/work"], None),
            ws_cand("sub-ws", &["/work/project-a"], None),
            ws_cand("code-ws", &[], Some("/work/multi.code-workspace")),
        ];

        // File inside nested workspace switches to deepest matching root
        let plan = plan_external_targets(
            &[ExternalTargetKind::File(PathBuf::from(
                "/work/project-a/src/lib.rs",
            ))],
            &candidates,
            "parent-ws",
        )
        .expect("plan");
        assert_eq!(
            plan.workspace,
            ExternalWorkspaceResolution::SwitchExisting("sub-ws".into())
        );
        assert_eq!(
            plan.files_to_open,
            vec![PathBuf::from("/work/project-a/src/lib.rs")]
        );

        // File inside already-active workspace keeps active without switching
        let keep_plan = plan_external_targets(
            &[
                ExternalTargetKind::File(PathBuf::from("/work/project-a/a.rs")),
                ExternalTargetKind::File(PathBuf::from("/work/project-a/a.rs")),
                ExternalTargetKind::File(PathBuf::from("/work/project-a/b.rs")),
            ],
            &candidates,
            "sub-ws",
        )
        .expect("plan");
        assert_eq!(keep_plan.workspace, ExternalWorkspaceResolution::KeepActive);
        assert_eq!(
            keep_plan.files_to_open,
            vec![
                PathBuf::from("/work/project-a/a.rs"),
                PathBuf::from("/work/project-a/b.rs"),
            ]
        );

        // .code-workspace exact match
        let cw_plan = plan_external_targets(
            &[ExternalTargetKind::CodeWorkspace(PathBuf::from(
                "/work/multi.code-workspace",
            ))],
            &candidates,
            "parent-ws",
        )
        .expect("plan");
        assert_eq!(
            cw_plan.workspace,
            ExternalWorkspaceResolution::SwitchExisting("code-ws".into())
        );
        assert!(cw_plan.files_to_open.is_empty());
    }

    #[test]
    fn external_targets_create_ephemeral_workspace_for_unmatched_dir_or_file() {
        let candidates = vec![ws_cand("cli-other", &["/existing/other"], None)];

        // Unmatched file -> ephemeral workspace rooted at parent dir
        let file_plan = plan_external_targets(
            &[ExternalTargetKind::File(PathBuf::from(
                "/tmp/scratch/notes.md",
            ))],
            &candidates,
            "cli-other",
        )
        .expect("plan");
        match file_plan.workspace {
            ExternalWorkspaceResolution::AddEphemeral(ws) => {
                assert!(ws.ephemeral);
                assert_eq!(ws.name, "scratch");
                assert_eq!(ws.roots, vec!["/tmp/scratch".to_string()]);
                assert!(ws.code_workspace.is_none());
            }
            other => panic!("expected ephemeral workspace, got {other:?}"),
        }
        assert_eq!(
            file_plan.files_to_open,
            vec![PathBuf::from("/tmp/scratch/notes.md")]
        );

        // Unmatched directory with colliding base id gets disambiguated ephemeral id
        let dir_plan = plan_external_targets(
            &[ExternalTargetKind::Directory(PathBuf::from("/tmp/other"))],
            &candidates,
            "cli-other",
        )
        .expect("plan");
        match dir_plan.workspace {
            ExternalWorkspaceResolution::AddEphemeral(ws) => {
                assert!(ws.ephemeral);
                assert_ne!(ws.id, "cli-other");
                assert!(ws.id.starts_with("cli-other-"));
                assert_eq!(ws.roots, vec!["/tmp/other".to_string()]);
            }
            other => panic!("expected ephemeral workspace, got {other:?}"),
        }

        // Unmatched .code-workspace -> ephemeral workspace with code_workspace field
        let cw_plan = plan_external_targets(
            &[ExternalTargetKind::CodeWorkspace(PathBuf::from(
                "/tmp/demo.code-workspace",
            ))],
            &candidates,
            "cli-other",
        )
        .expect("plan");
        match cw_plan.workspace {
            ExternalWorkspaceResolution::AddEphemeral(ws) => {
                assert!(ws.ephemeral);
                assert_eq!(ws.name, "demo");
                assert!(ws.roots.is_empty());
                assert_eq!(
                    ws.code_workspace.as_deref(),
                    Some("/tmp/demo.code-workspace")
                );
            }
            other => panic!("expected ephemeral workspace, got {other:?}"),
        }
    }
}
