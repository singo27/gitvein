//! Commit graph row and uncommitted-changes row context menus.

use std::rc::Rc;

use gitvein_git::{RefBadge, RefBadgeKind};
use gpui::{Context, Pixels, Point, Window};
use gpui_component::menu::PopupMenuItem;

use super::{
    short_label, GitGraphContextMenuBuilder, GitGraphContextMenuRequest, GitGraphView, RowEntry,
};
use crate::context_menu::{format_commit_summary, ContextTarget};
use crate::i18n::strings;

impl GitGraphView {
    pub(super) fn open_graph_row_context_menu(
        &mut self,
        row_idx: usize,
        position: Point<Pixels>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_popups(cx);
        let Some(entry) = self.row_commit_at(row_idx) else {
            return;
        };

        let cm = strings(self.appearance.locale).context_menu;
        let weak = cx.entity().downgrade();

        match entry {
            RowEntry::Uncommitted(_) => {
                let target = ContextTarget::GitGraphUncommitted {
                    repo_id: self.repo.id.clone(),
                };
                let repo_root = self.repo.root_path.clone();
                let builder: GitGraphContextMenuBuilder = Rc::new(move |menu, _window, _cx| {
                    let weak_review = weak.clone();
                    let weak_refresh = weak.clone();
                    let reveal_root = repo_root.clone();
                    menu.item(PopupMenuItem::new(cm.review_working_tree).on_click(
                        move |_, window, cx| {
                            let _ = weak_review.update(cx, |this, cx| {
                                this.review_working_tree(window, cx);
                            });
                        },
                    ))
                    .item(PopupMenuItem::new(cm.refresh_working_tree).on_click(
                        move |_, window, cx| {
                            let _ = weak_refresh.update(cx, |this, cx| {
                                this.reload_graph(window, cx);
                            });
                        },
                    ))
                    .item(
                        PopupMenuItem::new(cm.reveal_repo_in_file_manager).on_click(
                            move |_, _, cx| {
                                cx.reveal_path(&reveal_root);
                            },
                        ),
                    )
                });
                cx.emit(GitGraphContextMenuRequest {
                    position,
                    target,
                    builder,
                });
            }
            RowEntry::Commit(commit) => {
                let hash = commit.hash.clone();
                let short_hash = commit.short_hash.clone();
                let subject = commit.subject.clone();
                let author = commit.author.clone();
                let parents = commit.parents.clone();
                let show_remotes = self.query.show_remote_branches;
                let visible_refs: Vec<RefBadge> = commit
                    .refs
                    .iter()
                    .filter(|r| show_remotes || r.kind != RefBadgeKind::RemoteBranch)
                    .cloned()
                    .collect();
                let selected_other = self
                    .selected_hash
                    .as_deref()
                    .filter(|sel| *sel != hash.as_str())
                    .map(short_label);
                let is_comparing = self.compare_hash.is_some();
                let has_filters = self.has_active_filters();
                let parent_items = self.format_parent_menu_items(&parents);

                let target = ContextTarget::GitGraphCommit {
                    repo_id: self.repo.id.clone(),
                    commit_hash: hash.clone(),
                };

                let builder: GitGraphContextMenuBuilder = Rc::new(move |mut menu, window, cx| {
                    let h_full = hash.clone();
                    let w_full = weak.clone();
                    let h_short = short_hash.clone();
                    let w_short = weak.clone();
                    let subj_copy = subject.clone();
                    let w_subj = weak.clone();
                    let h_msg = hash.clone();
                    let subj_msg = subject.clone();
                    let w_msg = weak.clone();
                    let summary = format_commit_summary(&short_hash, &subject);
                    let w_summary = weak.clone();

                    menu = menu
                        .item(
                            PopupMenuItem::new(cm.copy_full_hash).on_click(move |_, _, cx| {
                                let _ = w_full.update(cx, |this, cx| {
                                    this.copy_text_with_toast(
                                        h_full.clone(),
                                        cm.toast_copied_full_hash.to_string(),
                                        cx,
                                    );
                                });
                            }),
                        )
                        .item(
                            PopupMenuItem::new(cm.copy_short_hash).on_click(move |_, _, cx| {
                                let _ = w_short.update(cx, |this, cx| {
                                    this.copy_text_with_toast(
                                        h_short.clone(),
                                        cm.toast_copied_short_hash.to_string(),
                                        cx,
                                    );
                                });
                            }),
                        )
                        .item(PopupMenuItem::new(cm.copy_commit_subject).on_click(
                            move |_, _, cx| {
                                let _ = w_subj.update(cx, |this, cx| {
                                    this.copy_text_with_toast(
                                        subj_copy.clone(),
                                        cm.toast_copied.to_string(),
                                        cx,
                                    );
                                });
                            },
                        ))
                        .item(PopupMenuItem::new(cm.copy_commit_message).on_click(
                            move |_, window, cx| {
                                let _ = w_msg.update(cx, |this, cx| {
                                    this.copy_full_commit_message(
                                        h_msg.clone(),
                                        subj_msg.clone(),
                                        window,
                                        cx,
                                    );
                                });
                            },
                        ))
                        .item(PopupMenuItem::new(cm.copy_commit_summary).on_click(
                            move |_, _, cx| {
                                let _ = w_summary.update(cx, |this, cx| {
                                    this.copy_text_with_toast(
                                        summary.clone(),
                                        cm.toast_copied_summary.to_string(),
                                        cx,
                                    );
                                });
                            },
                        ))
                        .separator();

                    let h_base = hash.clone();
                    let w_base = weak.clone();
                    menu = menu.item(PopupMenuItem::new(cm.set_as_compare_base).on_click(
                        move |_, window, cx| {
                            let _ = w_base.update(cx, |this, cx| {
                                this.select_commit(h_base.clone(), false, window, cx);
                            });
                        },
                    ));

                    if let Some(sel_short) = &selected_other {
                        let h_cmp = hash.clone();
                        let w_cmp = weak.clone();
                        let cmp_label = format!("{} ({sel_short})", cm.compare_with_selected);
                        menu = menu.item(PopupMenuItem::new(cmp_label).on_click(
                            move |_, window, cx| {
                                let _ = w_cmp.update(cx, |this, cx| {
                                    this.select_commit(h_cmp.clone(), true, window, cx);
                                });
                            },
                        ));
                    }

                    if is_comparing {
                        let w_clear_cmp = weak.clone();
                        menu = menu.item(PopupMenuItem::new(cm.clear_compare).on_click(
                            move |_, window, cx| {
                                let _ = w_clear_cmp.update(cx, |this, cx| {
                                    this.clear_comparison(window, cx);
                                });
                            },
                        ));
                    }

                    menu = menu.separator();

                    let author_filter = author.clone();
                    let w_author = weak.clone();
                    menu = menu.item(PopupMenuItem::new(cm.filter_by_author).on_click(
                        move |_, window, cx| {
                            let _ = w_author.update(cx, |this, cx| {
                                this.filter_by_author(author_filter.clone(), window, cx);
                            });
                        },
                    ));

                    if !visible_refs.is_empty() {
                        let refs_for_sub = visible_refs.clone();
                        let w_refs = weak.clone();
                        menu =
                            menu.submenu(cm.refs_submenu, window, cx, move |mut sub, _, _| {
                                for (i, badge) in refs_for_sub.iter().enumerate() {
                                    if i > 0 {
                                        sub = sub.separator();
                                    }
                                    let ref_name_filter = badge.name.clone();
                                    let ref_kind = badge.kind;
                                    let w_filter = w_refs.clone();
                                    let ref_name_copy = badge.name.clone();
                                    let w_copy = w_refs.clone();
                                    sub = sub
                                        .item(
                                            PopupMenuItem::new(format!(
                                                "{}: {}",
                                                cm.filter_by_ref, badge.name
                                            ))
                                            .on_click(move |_, window, cx| {
                                                let _ = w_filter.update(cx, |this, cx| {
                                                    this.filter_by_ref(
                                                        ref_name_filter.clone(),
                                                        ref_kind,
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            }),
                                        )
                                        .item(
                                            PopupMenuItem::new(format!(
                                                "{}: {}",
                                                cm.copy_ref_name, badge.name
                                            ))
                                            .on_click(move |_, _, cx| {
                                                let _ = w_copy.update(cx, |this, cx| {
                                                    this.copy_text_with_toast(
                                                        ref_name_copy.clone(),
                                                        cm.toast_copied.to_string(),
                                                        cx,
                                                    );
                                                });
                                            }),
                                        );
                                }
                                sub
                            });
                    }

                    if parent_items.len() == 1 {
                        let (parent_hash, _) = parent_items[0].clone();
                        let parent_short = short_label(&parent_hash);
                        let w_parent = weak.clone();
                        menu = menu.item(
                            PopupMenuItem::new(format!("{} ({parent_short})", cm.jump_to_parent))
                                .on_click(move |_, window, cx| {
                                    let _ = w_parent.update(cx, |this, cx| {
                                        this.jump_to_commit(parent_hash.clone(), window, cx);
                                    });
                                }),
                        );
                    } else if parent_items.len() > 1 {
                        let parents_sub = parent_items.clone();
                        let w_parents = weak.clone();
                        menu = menu.submenu(cm.jump_to_parent, window, cx, move |mut sub, _, _| {
                            for (parent_hash, label) in &parents_sub {
                                let p = parent_hash.clone();
                                let w_p = w_parents.clone();
                                sub = sub.item(PopupMenuItem::new(label.clone()).on_click(
                                    move |_, window, cx| {
                                        let _ = w_p.update(cx, |this, cx| {
                                            this.jump_to_commit(p.clone(), window, cx);
                                        });
                                    },
                                ));
                            }
                            sub
                        });
                    }

                    if has_filters {
                        let w_clear = weak.clone();
                        menu = menu.item(PopupMenuItem::new(cm.clear_all_filters).on_click(
                            move |_, window, cx| {
                                let _ = w_clear.update(cx, |this, cx| {
                                    this.clear_all_filters(window, cx);
                                });
                            },
                        ));
                    }

                    menu
                });

                cx.emit(GitGraphContextMenuRequest {
                    position,
                    target,
                    builder,
                });
            }
        }
    }
}
