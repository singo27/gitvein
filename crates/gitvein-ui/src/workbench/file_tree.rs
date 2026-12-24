//! Virtualized pure file tree sidebar with inline Git repository pills,
//! asynchronous directory expansion (zero UI-thread I/O), and localized UI strings.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use gitvein_workspace::{
    FileTreeNode, RepoId,
    tree::{flatten_visible_nodes, load_children},
};
use gpui::{
    App, Context, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    StatefulInteractiveElement as _, Styled, Window, div, prelude::FluentBuilder as _, px, rems,
    rgb, uniform_list,
};

use crate::i18n::{UiLocale, fmt_shortcut, strings};
use crate::settings::SettingsSection;
use crate::theme::GitVeinColors;

use super::WorkbenchWindow;

#[derive(Debug, Clone)]
pub(super) struct FlatTreeRow {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub depth: usize,
    pub repo_root: Option<RepoId>,
    pub is_truncation_placeholder: bool,
    pub expanded: bool,
}

pub(super) fn flatten_tree_rows(tree: &[FileTreeNode]) -> Vec<FlatTreeRow> {
    flatten_visible_nodes(tree)
        .into_iter()
        .map(|n| FlatTreeRow {
            path: n.path.clone(),
            name: n.name.clone(),
            is_dir: n.is_dir,
            depth: n.depth,
            repo_root: n.repo_root.clone(),
            is_truncation_placeholder: n.is_truncation_placeholder,
            expanded: n.expanded,
        })
        .collect()
}

/// Checks in-memory if `target_path` is already loaded; if so toggles its `expanded` flag
/// immediately without touching disk. Otherwise returns `Some(depth)` so the caller can load
/// its children asynchronously on `cx.background_executor()`.
pub(super) fn try_toggle_loaded_dir(nodes: &mut [FileTreeNode], target_path: &Path) -> Option<usize> {
    for node in nodes.iter_mut() {
        if !node.is_dir {
            continue;
        }
        if node.path == target_path {
            if node.children_loaded {
                node.expanded = !node.expanded;
                return None;
            }
            return Some(node.depth);
        }
        if node.expanded {
            if let Some(depth) = try_toggle_loaded_dir(&mut node.children, target_path) {
                return Some(depth);
            }
        }
    }
    None
}

/// Applies asynchronously loaded children to `target_path`, marks it loaded and expanded,
/// and returns `true` if the node was found.
pub(super) fn apply_loaded_dir_children(
    nodes: &mut [FileTreeNode],
    target_path: &Path,
    children: &mut Option<Vec<FileTreeNode>>,
) -> bool {
    for node in nodes.iter_mut() {
        if !node.is_dir {
            continue;
        }
        if node.path == target_path {
            if let Some(loaded) = children.take() {
                node.children = loaded;
                node.children_loaded = true;
                node.expanded = true;
                return true;
            }
            return false;
        }
        if node.expanded && apply_loaded_dir_children(&mut node.children, target_path, children) {
            return true;
        }
    }
    false
}

/// Merges a refreshed file tree (computed off the UI thread) with the live tree's current
/// `expanded` / `children_loaded` state so concurrent user directory toggles are preserved.
pub(super) fn merge_refreshed_tree_preserving_live_state(
    live: &[FileTreeNode],
    refreshed: &mut [FileTreeNode],
) {
    let live_map: HashMap<&Path, &FileTreeNode> = live
        .iter()
        .filter(|n| n.is_dir)
        .map(|n| (n.path.as_path(), n))
        .collect();
    for node in refreshed.iter_mut() {
        if !node.is_dir {
            continue;
        }
        if let Some(live_node) = live_map.get(node.path.as_path()) {
            node.expanded = live_node.expanded;
            if live_node.children_loaded && !node.children_loaded {
                node.children_loaded = true;
                node.children = live_node.children.clone();
            } else if live_node.children_loaded && node.children_loaded {
                merge_refreshed_tree_preserving_live_state(&live_node.children, &mut node.children);
            }
        }
    }
}

impl WorkbenchWindow {
    pub(super) fn toggle_file_tree_dir(
        &mut self,
        dir_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let needs_load_depth = if let Some(rt) = self.active_runtime_mut() {
            match try_toggle_loaded_dir(&mut rt.file_tree, &dir_path) {
                None => {
                    rt.rebuild_visible_rows();
                    cx.notify();
                    return;
                }
                Some(depth) => depth,
            }
        } else {
            return;
        };

        let Some(rt) = self.active_runtime() else {
            return;
        };
        let ws_id = self.active_workspace_id.clone();
        let gen = self.workspace_gen.load(Ordering::Relaxed);
        let gen_counter = std::sync::Arc::clone(&self.workspace_gen);
        let repo_map: HashMap<PathBuf, RepoId> = rt
            .discovery
            .repos
            .iter()
            .map(|r| (r.root_path.clone(), r.id.clone()))
            .collect();
        let excl: HashSet<String> = rt.exclude_dirs.iter().cloned().collect();
        let dir_for_bg = dir_path.clone();

        cx.spawn_in(window, async move |this, cx| {
            let children = cx
                .background_executor()
                .spawn(async move {
                    load_children(&dir_for_bg, needs_load_depth + 1, &repo_map, &excl)
                })
                .await;

            if gen_counter.load(Ordering::Relaxed) != gen {
                return;
            }

            let _ = this.update(cx, |wb, cx| {
                if wb.active_workspace_id != ws_id {
                    return;
                }
                if let Some(rt) = wb.runtimes.get_mut(&ws_id) {
                    let mut loaded = Some(children);
                    if apply_loaded_dir_children(&mut rt.file_tree, &dir_path, &mut loaded) {
                        rt.rebuild_visible_rows();
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn render_repo_pill(
        &self,
        id_prefix: &'static str,
        split_prefix: &'static str,
        idx: usize,
        repo_id: &RepoId,
        entity: Entity<WorkbenchWindow>,
        cx: &App,
    ) -> impl IntoElement {
        let c = self.colors;
        let summary = self
            .active_runtime()
            .and_then(|rt| rt.repo_summaries.get(repo_id));
        let branch = summary
            .map(|s| s.head_label.clone())
            .unwrap_or_else(|| "git".to_string());
        let dirty = summary.map_or(0, |s| s.dirty_count);
        let active = self.dock.is_repo_graph_visible(repo_id, cx);
        let rid_toggle = repo_id.clone();
        let rid_split = repo_id.clone();
        let ent_toggle = entity.clone();
        let ent_split = entity;
        let pill_h = px(self.appearance.scale(20.0));
        let branch_max_w = px(self.appearance.scale(66.0));

        div()
            .ml_auto()
            .flex()
            .items_center()
            .gap_1()
            .flex_shrink_0()
            .child(
                div()
                    .id((id_prefix, idx))
                    .h(pill_h)
                    .px_1p5()
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(if active {
                        GitVeinColors::with_alpha(c.primary, 0.72)
                    } else {
                        rgb(c.border).into()
                    })
                    .bg(if active {
                        GitVeinColors::with_alpha(c.primary, 0.22)
                    } else {
                        rgb(c.card).into()
                    })
                    .text_color(if active {
                        rgb(c.foreground)
                    } else {
                        rgb(c.muted_foreground)
                    })
                    .hover(move |s| s.border_color(rgb(c.primary)).text_color(rgb(c.foreground)))
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, window, cx| {
                        let rid = rid_toggle.clone();
                        ent_toggle.update(cx, |this, cx| {
                            this.toggle_repo_graph(rid, window, cx);
                        });
                    })
                    .child("⎇")
                    .child(div().max_w(branch_max_w).truncate().child(branch))
                    .when(dirty > 0, |d| {
                        d.child(
                            div()
                                .text_color(rgb(c.warning))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(format!("~{dirty}")),
                        )
                    }),
            )
            .child(
                div()
                    .id((split_prefix, idx))
                    .h(pill_h)
                    .px_1()
                    .rounded(px(4.0))
                    .bg(rgb(c.background))
                    .border_1()
                    .border_color(rgb(c.border))
                    .text_color(rgb(c.muted_foreground))
                    .hover(move |s| s.border_color(rgb(c.primary)).text_color(rgb(c.foreground)))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, window, cx| {
                        let rid = rid_split.clone();
                        ent_split.update(cx, |this, cx| {
                            this.open_repo_graph(rid, true, window, cx);
                        });
                    })
                    .child("◫"),
            )
    }

    pub(super) fn render_file_tree_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.colors;
        let locale = self.appearance.locale;
        let s = strings(locale);
        let ws_root_label = self
            .active_runtime()
            .and_then(|rt| rt.roots.first())
            .map(|r| format!("{}/", r.display_name))
            .or_else(|| self.active_ws_config().map(|w| w.name.clone()))
            .unwrap_or_else(|| s.sidebar.explorer.to_string());
        let root_repo_id = self
            .active_runtime()
            .and_then(|rt| rt.discovery.root_repo_id.clone());
        let repo_count = self
            .active_runtime()
            .map_or(0, |rt| rt.discovery.repos.len());
        let dirty_repos = self.active_runtime().map_or(0, |rt| {
            rt.repo_summaries
                .values()
                .filter(|sum| sum.dirty_count > 0)
                .count()
        });
        let excluded_count = self
            .active_runtime()
            .map_or(0, |rt| rt.exclude_dirs.len());
        let row_count = self
            .active_runtime()
            .map_or(0, |rt| rt.visible_rows.len());
        let wb_entity = cx.entity().clone();

        let footer_excluded = match locale {
            UiLocale::ZhCn => format!("已排除 {excluded_count} 类目录"),
            UiLocale::EnUs => format!("{excluded_count} excluded dirs"),
        };
        let footer_repos = match locale {
            UiLocale::ZhCn => {
                if dirty_repos > 0 {
                    format!("{repo_count} 仓 · {dirty_repos} 脏")
                } else {
                    format!("{repo_count} 仓")
                }
            }
            UiLocale::EnUs => {
                if dirty_repos > 0 {
                    format!("{repo_count} repos · {dirty_repos} dirty")
                } else {
                    format!("{repo_count} repos")
                }
            }
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .text_xs()
            .child(
                // Tree Header
                div()
                    .h(px(self.appearance.scale(36.0)))
                    .flex_shrink_0()
                    .px_2p5()
                    .bg(rgb(c.card))
                    .border_b_1()
                    .border_color(rgb(c.border))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .min_w_0()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(c.foreground))
                                    .truncate()
                                    .child(ws_root_label),
                            )
                            .when(root_repo_id.is_none() && repo_count > 0, |d| {
                                d.child(
                                    div()
                                        .text_color(rgb(c.muted_foreground))
                                        .flex_shrink_0()
                                        .child(format!("({repo_count} git)")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .flex_shrink_0()
                            .when_some(root_repo_id.as_ref(), |this, rid| {
                                this.child(self.render_repo_pill(
                                    "root-pill",
                                    "root-pill-split",
                                    0,
                                    rid,
                                    wb_entity.clone(),
                                    cx,
                                ))
                            })
                            .child(
                                div()
                                    .id("sidebar-open-search")
                                    .size(px(22.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(rgb(c.muted_foreground))
                                    .hover(move |st| {
                                        st.bg(rgb(c.accent)).text_color(rgb(c.foreground))
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_content_search(window, cx);
                                    }))
                                    .child("⌕"),
                            )
                            .child(
                                div()
                                    .id("sidebar-refresh-ws")
                                    .size(px(22.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(rgb(c.muted_foreground))
                                    .hover(move |st| {
                                        st.bg(rgb(c.accent)).text_color(rgb(c.foreground))
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let id = this.active_workspace_id.clone();
                                        if !id.is_empty() {
                                            this.load_workspace(id, false, window, cx);
                                            let msg = match this.appearance.locale {
                                                UiLocale::ZhCn => "已重新扫描工作区与 Git 状态",
                                                UiLocale::EnUs => {
                                                    "Rescanned workspace files & Git status"
                                                }
                                            };
                                            this.show_toast(msg, window, cx);
                                        }
                                    }))
                                    .child("↻"),
                            ),
                    ),
            )
            .child(if row_count == 0 {
                div()
                    .flex_1()
                    .p_4()
                    .text_color(rgb(c.muted_foreground))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(s.sidebar.no_workspaces_hint)
                    .child(
                        div()
                            .id("empty-open-settings")
                            .px_2p5()
                            .py_1p5()
                            .rounded(px(5.0))
                            .bg(rgb(c.primary))
                            .text_color(rgb(c.primary_foreground))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings(SettingsSection::Workspaces, window, cx);
                            }))
                            .child(s.sidebar.open_settings_or_add),
                    )
                    .child(
                        div()
                            .id("empty-open-config")
                            .px_2()
                            .py_1()
                            .rounded(px(4.0))
                            .bg(rgb(c.card))
                            .border_1()
                            .border_color(rgb(c.border))
                            .text_color(rgb(c.muted_foreground))
                            .hover(move |st| st.text_color(rgb(c.foreground)))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                let p = this.canonical_config_path.clone();
                                this.open_document(p, false, true, None, window, cx);
                            }))
                            .child(s.sidebar.edit_config_toml),
                    )
                    .into_any_element()
            } else {
                // Virtualized file tree body via `uniform_list`
                let ent_list = wb_entity.clone();
                div()
                    .flex_1()
                    .min_h_0()
                    .px_1p5()
                    .py_1()
                    .flex()
                    .flex_col()
                    .child(
                        uniform_list("file-tree-list", row_count, move |range, _window, cx| {
                            let wb = ent_list.read(cx);
                            let c = wb.colors;
                            let locale = wb.appearance.locale;
                            let tree_row_h = wb.appearance.tree_row_height();
                            let indent_step = wb.appearance.scale(12.0);
                            let indent_base = wb.appearance.scale(6.0);
                            let chevron_w = wb.appearance.scale(12.0);
                            let file_pad = wb.appearance.scale(14.0);
                            let Some(rt) = wb.active_runtime() else {
                                return Vec::new();
                            };

                            range
                                .map(|idx| {
                                    let Some(node) = rt.visible_rows.get(idx) else {
                                        return div().h(px(tree_row_h)).into_any_element();
                                    };
                                    let indent = (node.depth as f32) * indent_step + indent_base;
                                    if node.is_truncation_placeholder {
                                        let quick_key = fmt_shortcut("P");
                                        let notice = match locale {
                                            UiLocale::ZhCn => {
                                                format!("目录包含过多文件，请按 {quick_key} 快速搜索")
                                            }
                                            UiLocale::EnUs => format!(
                                                "Too many files in directory — press {quick_key} to Quick Open"
                                            ),
                                        };
                                        return div()
                                            .h(px(tree_row_h))
                                            .pl(px(indent + chevron_w))
                                            .flex()
                                            .items_center()
                                            .text_color(rgb(c.warning))
                                            .child(notice)
                                            .into_any_element();
                                    }
                                    if node.is_dir {
                                        let dir_path = node.path.clone();
                                        let repo_active = node
                                            .repo_root
                                            .as_ref()
                                            .is_some_and(|rid| wb.dock.is_repo_graph_visible(rid, cx));
                                        let ent_dir = ent_list.clone();
                                        div()
                                            .id(("tree-dir", idx))
                                            .h(px(tree_row_h))
                                            .w_full()
                                            .pl(px(indent))
                                            .pr_1p5()
                                            .rounded(px(4.0))
                                            .text_size(rems(0.8125))
                                            .bg(if repo_active {
                                                GitVeinColors::with_alpha(c.card, 0.8)
                                            } else {
                                                gpui::transparent_black()
                                            })
                                            .hover(move |st| {
                                                if !repo_active {
                                                    st.bg(GitVeinColors::with_alpha(
                                                        c.foreground,
                                                        0.06,
                                                    ))
                                                } else {
                                                    st
                                                }
                                            })
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .cursor_pointer()
                                            .on_click(move |_, window, cx| {
                                                let p = dir_path.clone();
                                                ent_dir.update(cx, |this, cx| {
                                                    this.toggle_file_tree_dir(p, window, cx);
                                                });
                                            })
                                            .child(
                                                div()
                                                    .w(px(chevron_w))
                                                    .flex_shrink_0()
                                                    .text_color(rgb(c.muted_foreground))
                                                    .child(if node.expanded { "▾" } else { "▸" }),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(rgb(c.foreground))
                                                    .child(node.name.clone()),
                                            )
                                            .when_some(node.repo_root.as_ref(), |d, rid| {
                                                d.child(wb.render_repo_pill(
                                                    "dir-pill",
                                                    "dir-pill-split",
                                                    idx + 1,
                                                    rid,
                                                    ent_list.clone(),
                                                    cx,
                                                ))
                                            })
                                            .into_any_element()
                                    } else {
                                        let is_open = wb.dock.is_doc_visible(&node.path, cx);
                                        let is_md = node.name.ends_with(".md");
                                        let open_path = node.path.clone();
                                        let split_path = node.path.clone();
                                        let ent_open = ent_list.clone();
                                        let ent_split = ent_list.clone();
                                        div()
                                            .id(("tree-file", idx))
                                            .h(px(tree_row_h))
                                            .w_full()
                                            .pl(px(indent + file_pad))
                                            .pr_1p5()
                                            .rounded(px(4.0))
                                            .text_size(rems(0.8125))
                                            .bg(if is_open {
                                                rgb(c.card).into()
                                            } else {
                                                gpui::transparent_black()
                                            })
                                            .text_color(if is_open {
                                                rgb(c.foreground)
                                            } else {
                                                rgb(c.muted_foreground)
                                            })
                                            .hover(move |st| {
                                                st.bg(GitVeinColors::with_alpha(
                                                    c.foreground,
                                                    0.06,
                                                ))
                                                .text_color(rgb(c.foreground))
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_1()
                                            .cursor_pointer()
                                            .on_click(move |_, window, cx| {
                                                let p = open_path.clone();
                                                ent_open.update(cx, |this, cx| {
                                                    this.open_document(
                                                        p, false, false, None, window, cx,
                                                    );
                                                });
                                            })
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .child(format!(
                                                        "{} {}",
                                                        if is_md { "◈" } else { "◇" },
                                                        node.name
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .id(("tree-file-split", idx))
                                                    .px_1()
                                                    .rounded(px(3.0))
                                                    .bg(rgb(c.background))
                                                    .border_1()
                                                    .border_color(rgb(c.border))
                                                    .text_color(rgb(c.muted_foreground))
                                                    .hover(move |st| {
                                                        st.border_color(rgb(c.primary))
                                                            .text_color(rgb(c.foreground))
                                                    })
                                                    .flex_shrink_0()
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        |_, _, cx| cx.stop_propagation(),
                                                    )
                                                    .on_click(move |_, window, cx| {
                                                        let p = split_path.clone();
                                                        ent_split.update(cx, |this, cx| {
                                                            this.open_document(
                                                                p, true, false, None, window, cx,
                                                            );
                                                        });
                                                    })
                                                    .child("◫"),
                                            )
                                            .into_any_element()
                                    }
                                })
                                .collect()
                        })
                        .track_scroll(&self.tree_scroll)
                        .flex_1()
                        .min_h_0(),
                    )
                    .into_any_element()
            })
            .child(
                // Footer
                div()
                    .h(px(self.appearance.scale(26.0)))
                    .flex_shrink_0()
                    .px_2p5()
                    .border_t_1()
                    .border_color(rgb(c.border))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_color(rgb(c.muted_foreground))
                    .child(footer_excluded)
                    .child(footer_repos),
            )
    }
}
