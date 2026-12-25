//! Bottom workbench statusbar with engine badge, watcher fallback indicator,
//! platform-aware localized shortcuts, active repo/branch right-click pill (SDD-08 §3.9),
//! UI zoom pill, and active panel summary.

use gitvein_workspace::{RepoId, WatchMode};
use gpui::{
    div, prelude::FluentBuilder as _, px, rgb, ClipboardItem, Context, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Pixels, Point,
    StatefulInteractiveElement as _, Styled, Window,
};
use gpui_component::menu::PopupMenuItem;

use crate::context_menu::ContextTarget;
use crate::i18n::{fmt_shortcut, strings, UiLocale};
use crate::theme::GitVeinColors;

use super::dock_manager::PanelEntry;
use super::WorkbenchWindow;

impl WorkbenchWindow {
    pub(super) fn open_statusbar_repo_menu(
        &mut self,
        repo_id: RepoId,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let branch = self
            .active_runtime()
            .and_then(|rt| rt.repo_summaries.get(&repo_id))
            .map(|sum| sum.head_label.clone())
            .unwrap_or_default();
        let s = strings(self.appearance.locale).context_menu;
        let wb = cx.entity().clone();
        let target = ContextTarget::StatusBarRepo {
            repo_id: repo_id.clone(),
        };

        self.open_context_menu(
            position,
            target,
            move |menu, _, _| {
                let wb_copy = wb.clone();
                let branch_copy = branch.clone();
                let wb_graph = wb.clone();
                let rid_graph = repo_id.clone();
                let wb_refresh = wb;
                let rid_refresh = repo_id;

                menu.item(
                    PopupMenuItem::new(s.copy_branch_name)
                        .disabled(branch_copy.is_empty())
                        .on_click(move |_, window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(branch_copy.clone()));
                            wb_copy.update(cx, |this, cx| {
                                this.show_toast(s.toast_copied_branch, window, cx);
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(s.open_git_graph).on_click(move |_, window, cx| {
                        let rid = rid_graph.clone();
                        wb_graph.update(cx, |this, cx| {
                            this.open_repo_graph(rid, false, window, cx);
                        });
                    }),
                )
                .item(
                    PopupMenuItem::new(s.refresh_repo).on_click(move |_, window, cx| {
                        let rid = rid_refresh.clone();
                        wb_refresh.update(cx, |this, cx| {
                            this.refresh_repo_summaries(vec![rid], true, window, cx);
                        });
                    }),
                )
            },
            window,
            cx,
        );
    }

    pub(super) fn render_statusbar(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = self.colors;
        let locale = self.appearance.locale;
        let s = strings(locale);

        let active_info = match self.dock.active_entry(window, cx) {
            Some(PanelEntry::GitGraph { title, .. }) => {
                format!("{} · {title}", s.statusbar.git_graph_readonly)
            }
            Some(PanelEntry::Document { title, .. }) => {
                format!("{title} · {}", s.statusbar.document_utf8)
            }
            Some(PanelEntry::RevisionSnapshot { title, .. }) => {
                format!("{title} · {}", s.statusbar.revision_snapshot_readonly)
            }
            None => s.statusbar.ready.to_string(),
        };

        let ctx_repo = self.resolve_context_repo_id(window, cx).and_then(|rid| {
            let rt = self.active_runtime()?;
            let repo = rt.discovery.repo_by_id(&rid)?;
            let summary = rt.repo_summaries.get(&rid);
            let branch = summary
                .map(|sum| sum.head_label.clone())
                .unwrap_or_else(|| "git".to_string());
            let ahead = summary.map_or(0, |sum| sum.ahead);
            let behind = summary.map_or(0, |sum| sum.behind);
            let dirty = summary.map_or(0, |sum| sum.dirty_count);
            Some((rid, repo.name.clone(), branch, ahead, behind, dirty))
        });

        let repo_overview_summary = self.active_runtime().and_then(|rt| {
            let total = rt.discovery.repos.len();
            if total == 0 {
                return None;
            }
            let dirty_repos = rt
                .repo_summaries
                .values()
                .filter(|sum| sum.dirty_count > 0)
                .count();
            let label = match locale {
                UiLocale::ZhCn => {
                    if dirty_repos > 0 {
                        format!("{total} 仓 · {dirty_repos} 脏")
                    } else {
                        format!("{total} 仓")
                    }
                }
                UiLocale::EnUs => {
                    if dirty_repos > 0 {
                        format!("{total} repos · {dirty_repos} dirty")
                    } else {
                        format!("{total} repos")
                    }
                }
            };
            Some(label)
        });
        let repo_overview_open = self.repo_overview.is_some();

        let fallback_hint = matches!(self.watcher_mode, Some(WatchMode::GitOnlyFallback));
        let scale_pct = (self.appearance.ui_scale * 100.0).round() as i32;

        let shortcut_hint = match locale {
            UiLocale::ZhCn => format!(
                "{} 命令 · {} 快开 · {} 搜索 · {} Graph · {} 总览 · {} 设置",
                fmt_shortcut("Shift+P"),
                fmt_shortcut("P"),
                fmt_shortcut("Shift+F"),
                fmt_shortcut("G"),
                fmt_shortcut("Shift+G"),
                fmt_shortcut(","),
            ),
            UiLocale::EnUs => format!(
                "{} Commands · {} Quick Open · {} Search · {} Graph · {} Repos · {} Settings",
                fmt_shortcut("Shift+P"),
                fmt_shortcut("P"),
                fmt_shortcut("Shift+F"),
                fmt_shortcut("G"),
                fmt_shortcut("Shift+G"),
                fmt_shortcut(","),
            ),
        };

        div()
            .h(px(self.appearance.statusbar_height()))
            .w_full()
            .flex_shrink_0()
            .bg(rgb(c.sidebar))
            .border_t_1()
            .border_color(rgb(c.border))
            .px_3()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .text_xs()
            .text_color(rgb(c.muted_foreground))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .flex_shrink_0()
                            .child(div().size(px(7.0)).rounded_full().bg(rgb(c.success)))
                            .child(s.statusbar.readonly_engine),
                    )
                    .when_some(
                        ctx_repo,
                        |this, (rid, repo_name, branch, ahead, behind, dirty)| {
                            let is_ctx_target =
                                self.context_menu.is_target(&ContextTarget::StatusBarRepo {
                                    repo_id: rid.clone(),
                                });
                            let rid_click = rid.clone();
                            let rid_ctx = rid;
                            this.child(
                                div()
                                    .id("statusbar-repo-pill")
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(4.0))
                                    .border_1()
                                    .border_color(if is_ctx_target {
                                        GitVeinColors::with_alpha(c.primary, 0.65)
                                    } else {
                                        rgb(c.border).into()
                                    })
                                    .bg(if is_ctx_target {
                                        GitVeinColors::with_alpha(c.primary, 0.12)
                                    } else {
                                        rgb(c.card).into()
                                    })
                                    .text_color(rgb(c.foreground))
                                    .hover(move |st| st.border_color(rgb(c.primary)))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .flex_shrink_0()
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_repo_graph(rid_click.clone(), false, window, cx);
                                    }))
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(
                                            move |this, ev: &MouseDownEvent, window, cx| {
                                                cx.stop_propagation();
                                                this.open_statusbar_repo_menu(
                                                    rid_ctx.clone(),
                                                    ev.position,
                                                    window,
                                                    cx,
                                                );
                                            },
                                        ),
                                    )
                                    .child("⎇")
                                    .child(format!("{repo_name} · {branch}"))
                                    .when(ahead > 0, |d| {
                                        d.child(
                                            div()
                                                .text_color(rgb(c.success))
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .child(format!("↑{ahead}")),
                                        )
                                    })
                                    .when(behind > 0, |d| {
                                        d.child(
                                            div()
                                                .text_color(rgb(c.link))
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .child(format!("↓{behind}")),
                                        )
                                    })
                                    .when(dirty > 0, |d| {
                                        d.child(
                                            div()
                                                .text_color(rgb(c.warning))
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .child(format!("~{dirty}")),
                                        )
                                    }),
                            )
                        },
                    )
                    .when_some(repo_overview_summary, |this, label| {
                        this.child(
                            div()
                                .id("statusbar-repo-overview-pill")
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(4.0))
                                .border_1()
                                .border_color(if repo_overview_open {
                                    GitVeinColors::with_alpha(c.primary, 0.72)
                                } else {
                                    rgb(c.border).into()
                                })
                                .bg(if repo_overview_open {
                                    GitVeinColors::with_alpha(c.primary, 0.16)
                                } else {
                                    rgb(c.card).into()
                                })
                                .text_color(rgb(c.foreground))
                                .hover(move |st| st.border_color(rgb(c.primary)))
                                .flex()
                                .items_center()
                                .gap_1()
                                .flex_shrink_0()
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_repo_overview(window, cx);
                                }))
                                .child("⊞")
                                .child(label),
                        )
                    })
                    .when(fallback_hint, |d| {
                        d.child(
                            div()
                                .text_color(rgb(c.warning))
                                .flex_shrink_0()
                                .child(s.statusbar.watcher_degraded),
                        )
                    })
                    .child(div().truncate().child(shortcut_hint)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .when(scale_pct != 100, |d| {
                        d.child(
                            div()
                                .px_1p5()
                                .rounded(px(3.0))
                                .bg(rgb(c.card))
                                .border_1()
                                .border_color(rgb(c.border))
                                .text_color(rgb(c.foreground))
                                .child(format!("{scale_pct}%")),
                        )
                    })
                    .child(active_info),
            )
    }
}
