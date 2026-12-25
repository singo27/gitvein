//! `DockArea` + `DockSkin` panel registry, single-instance lookup, active-panel tracking,
//! split/focus/remove helpers, and `DockAreaState` JSON persistence & restoration.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gitvein_config::{PersistedTab, WorkspaceSessionState};
use gitvein_workspace::RepoId;
use gpui::{App, Axis, Entity, Focusable as _, Subscription, Window};
use gpui_component::dock::{
    panel_handle, DockArea, DockAreaState, DockLayout, DockPlacement, DockSkin, InsertTarget,
    NodeId, PaneNode, PaneRef, PanelId, PanelInfo, PanelState, PanelStyle,
};
use gpui_component::Placement;

use crate::context_menu::TabCloseItem;
use crate::editor::DocumentView;
use crate::git_graph::GitGraphView;
use crate::workbench::save_prompt::DirtyDocSummary;

/// Canonical identity of a registered dock panel (enforces single-instance per repo / file / revision).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct RevisionSnapshotKey {
    pub repo_id: RepoId,
    pub revision: String,
    pub rel_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum PanelKey {
    GitGraph(RepoId),
    Document(PathBuf),
    RevisionSnapshot(RevisionSnapshotKey),
}

/// Pure, GPUI-free panel registry index for lookup, deduplication, and unit testing.
#[derive(Debug, Default)]
pub(super) struct PanelRegistryIndex {
    by_id: HashMap<PanelId, PanelKey>,
    by_repo: HashMap<RepoId, PanelId>,
    by_path: HashMap<PathBuf, PanelId>,
    by_revision: HashMap<RevisionSnapshotKey, PanelId>,
    active_panel: Option<PanelId>,
    order: Vec<PanelId>,
}

impl PanelRegistryIndex {
    pub(super) fn register(&mut self, id: PanelId, key: PanelKey) {
        if let Some(old_key) = self.by_id.remove(&id) {
            self.remove_key_mapping(&old_key, id);
        }
        match &key {
            PanelKey::GitGraph(rid) => {
                if let Some(prev_id) = self.by_repo.insert(rid.clone(), id) {
                    if prev_id != id {
                        self.by_id.remove(&prev_id);
                        self.order.retain(|p| *p != prev_id);
                    }
                }
            }
            PanelKey::Document(path) => {
                if let Some(prev_id) = self.by_path.insert(path.clone(), id) {
                    if prev_id != id {
                        self.by_id.remove(&prev_id);
                        self.order.retain(|p| *p != prev_id);
                    }
                }
            }
            PanelKey::RevisionSnapshot(rev_key) => {
                if let Some(prev_id) = self.by_revision.insert(rev_key.clone(), id) {
                    if prev_id != id {
                        self.by_id.remove(&prev_id);
                        self.order.retain(|p| *p != prev_id);
                    }
                }
            }
        }
        self.by_id.insert(id, key);
        if !self.order.contains(&id) {
            self.order.push(id);
        }
    }

    pub(super) fn update_graph_repo(&mut self, id: PanelId, new_repo_id: RepoId) -> bool {
        let Some(PanelKey::GitGraph(old_repo)) = self.by_id.get(&id).cloned() else {
            return false;
        };
        if old_repo == new_repo_id {
            return true;
        }
        if self.by_repo.get(&old_repo) == Some(&id) {
            self.by_repo.remove(&old_repo);
        }
        self.by_repo.insert(new_repo_id.clone(), id);
        self.by_id.insert(id, PanelKey::GitGraph(new_repo_id));
        true
    }

    pub(super) fn remove(&mut self, id: PanelId) -> Option<PanelKey> {
        let key = self.by_id.remove(&id)?;
        self.remove_key_mapping(&key, id);
        self.order.retain(|p| *p != id);
        if self.active_panel == Some(id) {
            self.active_panel = self.order.last().copied();
        }
        Some(key)
    }

    pub(super) fn clear(&mut self) {
        self.by_id.clear();
        self.by_repo.clear();
        self.by_path.clear();
        self.by_revision.clear();
        self.active_panel = None;
        self.order.clear();
    }

    pub(super) fn id_for_repo(&self, repo_id: &RepoId) -> Option<PanelId> {
        self.by_repo.get(repo_id).copied()
    }

    pub(super) fn id_for_path(&self, canonical_path: &Path) -> Option<PanelId> {
        self.by_path.get(canonical_path).copied()
    }

    pub(super) fn id_for_revision(&self, key: &RevisionSnapshotKey) -> Option<PanelId> {
        self.by_revision.get(key).copied()
    }

    pub(super) fn active_panel(&self) -> Option<PanelId> {
        self.active_panel
    }

    pub(super) fn set_active_panel(&mut self, id: Option<PanelId>) {
        self.active_panel = id.filter(|pid| self.by_id.contains_key(pid));
    }

    pub(super) fn retain_live(&mut self, live: &HashSet<PanelId>) -> Vec<PanelId> {
        let dead: Vec<PanelId> = self
            .by_id
            .keys()
            .filter(|id| !live.contains(id))
            .copied()
            .collect();
        for id in &dead {
            self.remove(*id);
        }
        dead
    }

    /// Migrates all registered document paths matching `old_path` (exact file or directory prefix)
    /// to their relocated paths under `new_path`, returning `(panel_id, old_doc_path, new_doc_path)`.
    pub(super) fn migrate_document_paths(
        &mut self,
        old_path: &Path,
        new_path: &Path,
    ) -> Vec<(PanelId, PathBuf, PathBuf)> {
        let affected: Vec<(PanelId, PathBuf, PathBuf)> = self
            .by_id
            .iter()
            .filter_map(|(pid, key)| match key {
                PanelKey::Document(doc_path) => {
                    let relocated = if doc_path == old_path {
                        new_path.to_path_buf()
                    } else if let Ok(suffix) = doc_path.strip_prefix(old_path) {
                        new_path.join(suffix)
                    } else {
                        return None;
                    };
                    Some((*pid, doc_path.clone(), relocated))
                }
                PanelKey::GitGraph(_) | PanelKey::RevisionSnapshot(_) => None,
            })
            .collect();

        for (pid, old_doc_path, _) in &affected {
            if self.by_path.get(old_doc_path) == Some(pid) {
                self.by_path.remove(old_doc_path);
            }
        }
        for (pid, _, new_doc_path) in &affected {
            self.by_path.insert(new_doc_path.clone(), *pid);
            self.by_id
                .insert(*pid, PanelKey::Document(new_doc_path.clone()));
        }

        affected
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.by_id.len()
    }

    fn remove_key_mapping(&mut self, key: &PanelKey, id: PanelId) {
        match key {
            PanelKey::GitGraph(rid) => {
                if self.by_repo.get(rid) == Some(&id) {
                    self.by_repo.remove(rid);
                }
            }
            PanelKey::Document(path) => {
                if self.by_path.get(path) == Some(&id) {
                    self.by_path.remove(path);
                }
            }
            PanelKey::RevisionSnapshot(rev_key) => {
                if self.by_revision.get(rev_key) == Some(&id) {
                    self.by_revision.remove(rev_key);
                }
            }
        }
    }
}

/// Live entity entry stored for each open dock panel.
pub(super) enum PanelEntry {
    GitGraph {
        repo_id: RepoId,
        title: String,
        view: Entity<GitGraphView>,
        _subs: Vec<Subscription>,
    },
    Document {
        canonical_path: PathBuf,
        title: String,
        view: Entity<DocumentView>,
        _subs: Vec<Subscription>,
    },
    RevisionSnapshot {
        key: RevisionSnapshotKey,
        live_path: PathBuf,
        title: String,
        view: Entity<DocumentView>,
        _subs: Vec<Subscription>,
    },
}

impl PanelEntry {
    pub(super) fn is_graph(&self) -> bool {
        matches!(self, Self::GitGraph { .. })
    }

    pub(super) fn graph_repo_id(&self) -> Option<&RepoId> {
        match self {
            Self::GitGraph { repo_id, .. } => Some(repo_id),
            Self::Document { .. } | Self::RevisionSnapshot { .. } => None,
        }
    }

    pub(super) fn doc_path(&self) -> Option<&Path> {
        match self {
            Self::Document { canonical_path, .. } => Some(canonical_path.as_path()),
            Self::GitGraph { .. } | Self::RevisionSnapshot { .. } => None,
        }
    }

    pub(super) fn to_persisted(&self) -> Option<PersistedTab> {
        match self {
            Self::GitGraph { repo_id, .. } => Some(PersistedTab::GitGraph {
                repo_id: repo_id.0.clone(),
            }),
            Self::Document { canonical_path, .. } => Some(PersistedTab::Document {
                path: canonical_path.clone(),
            }),
            Self::RevisionSnapshot { .. } => None,
        }
    }
}

/// Pure, GPUI-free specification of a restored dock panel leaf.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RestoredPanelSpec {
    GitGraph { repo_id: RepoId },
    Document { path: PathBuf },
}

/// Pure, GPUI-free tree parsed from a persisted `DockAreaState.center` or legacy tabs.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum RestoredLayoutNode {
    Split {
        axis: Axis,
        children: Vec<(RestoredLayoutNode, Option<f32>)>,
    },
    Tabs {
        panels: Vec<RestoredPanelSpec>,
        active_index: usize,
    },
}

/// Parses a serialized `DockAreaState` JSON value into a validated, deduplicated
/// `RestoredLayoutNode` tree using caller-supplied validity predicates for repos and files.
pub(super) fn parse_dock_area_state<FR, FD>(
    value: &serde_json::Value,
    is_valid_repo: FR,
    is_valid_doc: FD,
) -> Option<RestoredLayoutNode>
where
    FR: Fn(&RepoId) -> bool,
    FD: Fn(&Path) -> bool,
{
    let state: DockAreaState = serde_json::from_value(value.clone()).ok()?;
    let mut seen: HashSet<PanelKey> = HashSet::new();
    parse_panel_state_node(&state.center, &is_valid_repo, &is_valid_doc, &mut seen)
}

fn parse_panel_state_node<FR, FD>(
    node: &PanelState,
    is_valid_repo: &FR,
    is_valid_doc: &FD,
    seen: &mut HashSet<PanelKey>,
) -> Option<RestoredLayoutNode>
where
    FR: Fn(&RepoId) -> bool,
    FD: Fn(&Path) -> bool,
{
    match &node.info {
        PanelInfo::Stack { sizes, axis } => {
            let axis = if *axis == 0 {
                Axis::Horizontal
            } else {
                Axis::Vertical
            };
            let mut children = Vec::new();
            for (ix, child) in node.children.iter().enumerate() {
                if let Some(parsed) =
                    parse_panel_state_node(child, is_valid_repo, is_valid_doc, seen)
                {
                    let size = sizes
                        .get(ix)
                        .map(|p| f32::from(*p))
                        .filter(|px_val| px_val.is_finite() && *px_val > 0.0);
                    children.push((parsed, size));
                }
            }
            if children.is_empty() {
                None
            } else if children.len() == 1 {
                Some(children.into_iter().next().unwrap().0)
            } else {
                Some(RestoredLayoutNode::Split { axis, children })
            }
        }
        PanelInfo::Tabs { active_index } => {
            let mut panels = Vec::new();
            let mut adjusted_active = *active_index;
            for (ix, child) in node.children.iter().enumerate() {
                if let Some(spec) = parse_panel_leaf(child, is_valid_repo, is_valid_doc, seen) {
                    panels.push(spec);
                } else if ix < *active_index {
                    adjusted_active = adjusted_active.saturating_sub(1);
                }
            }
            if panels.is_empty() {
                None
            } else {
                let active_index = adjusted_active.min(panels.len() - 1);
                Some(RestoredLayoutNode::Tabs {
                    panels,
                    active_index,
                })
            }
        }
        PanelInfo::Panel(_) => {
            let spec = parse_panel_leaf(node, is_valid_repo, is_valid_doc, seen)?;
            Some(RestoredLayoutNode::Tabs {
                panels: vec![spec],
                active_index: 0,
            })
        }
    }
}

fn parse_panel_leaf<FR, FD>(
    leaf: &PanelState,
    is_valid_repo: &FR,
    is_valid_doc: &FD,
    seen: &mut HashSet<PanelKey>,
) -> Option<RestoredPanelSpec>
where
    FR: Fn(&RepoId) -> bool,
    FD: Fn(&Path) -> bool,
{
    let PanelInfo::Panel(payload) = &leaf.info else {
        return None;
    };
    match leaf.panel_name.as_str() {
        "GitGraphView" => {
            let raw_id = payload.get("repo_id")?.as_str()?;
            if raw_id.is_empty() {
                return None;
            }
            let repo_id = RepoId(raw_id.to_string());
            if !is_valid_repo(&repo_id) {
                return None;
            }
            if !seen.insert(PanelKey::GitGraph(repo_id.clone())) {
                return None;
            }
            Some(RestoredPanelSpec::GitGraph { repo_id })
        }
        "DocumentView" => {
            let raw_path = payload.get("path")?.as_str()?;
            if raw_path.is_empty() {
                return None;
            }
            let path = PathBuf::from(raw_path);
            if !is_valid_doc(&path) {
                return None;
            }
            if !seen.insert(PanelKey::Document(path.clone())) {
                return None;
            }
            Some(RestoredPanelSpec::Document { path })
        }
        _ => None,
    }
}

/// Converts legacy `left_tabs` / `right_tabs` session fields into a `RestoredLayoutNode`
/// when `dock_layout` is absent or empty.
pub(super) fn legacy_tabs_to_layout<FR, FD>(
    ws_state: &WorkspaceSessionState,
    is_valid_repo: FR,
    is_valid_doc: FD,
) -> Option<RestoredLayoutNode>
where
    FR: Fn(&RepoId) -> bool,
    FD: Fn(&Path) -> bool,
{
    let mut seen = HashSet::new();
    let collect_side = |tabs: &[PersistedTab],
                        active_opt: Option<usize>,
                        seen: &mut HashSet<PanelKey>|
     -> Option<RestoredLayoutNode> {
        let mut panels = Vec::new();
        let target_active = active_opt.unwrap_or(0);
        let mut adjusted_active = target_active;
        for (ix, tab) in tabs.iter().enumerate() {
            let parsed = match tab {
                PersistedTab::GitGraph { repo_id } => {
                    let rid = RepoId(repo_id.clone());
                    if is_valid_repo(&rid) && seen.insert(PanelKey::GitGraph(rid.clone())) {
                        Some(RestoredPanelSpec::GitGraph { repo_id: rid })
                    } else {
                        None
                    }
                }
                PersistedTab::Document { path } => {
                    if is_valid_doc(path) && seen.insert(PanelKey::Document(path.clone())) {
                        Some(RestoredPanelSpec::Document { path: path.clone() })
                    } else {
                        None
                    }
                }
            };
            if let Some(spec) = parsed {
                panels.push(spec);
            } else if ix < target_active {
                adjusted_active = adjusted_active.saturating_sub(1);
            }
        }
        if panels.is_empty() {
            None
        } else {
            Some(RestoredLayoutNode::Tabs {
                active_index: adjusted_active.min(panels.len() - 1),
                panels,
            })
        }
    };

    let left = collect_side(&ws_state.left_tabs, ws_state.left_active_tab, &mut seen);
    let right = collect_side(&ws_state.right_tabs, ws_state.right_active_tab, &mut seen);

    match (left, right) {
        (Some(l), Some(r)) if ws_state.split_open => Some(RestoredLayoutNode::Split {
            axis: Axis::Horizontal,
            children: vec![(l, None), (r, None)],
        }),
        (Some(l), Some(r)) => {
            // Merge right tabs into left when split was closed
            if let (
                RestoredLayoutNode::Tabs {
                    mut panels,
                    active_index,
                },
                RestoredLayoutNode::Tabs {
                    panels: r_panels, ..
                },
            ) = (l, r)
            {
                panels.extend(r_panels);
                Some(RestoredLayoutNode::Tabs {
                    panels,
                    active_index,
                })
            } else {
                None
            }
        }
        (Some(l), None) => Some(l),
        (None, Some(r)) => Some(r),
        (None, None) => None,
    }
}

/// Collects all document paths mentioned anywhere in a `WorkspaceSessionState` so they can
/// be validated/canonicalized on a background thread prior to restoration.
pub(super) fn collect_persisted_doc_paths(ws_state: &WorkspaceSessionState) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    if let Some(val) = &ws_state.dock_layout {
        if let Ok(state) = serde_json::from_value::<DockAreaState>(val.clone()) {
            fn walk(node: &PanelState, out: &mut Vec<PathBuf>, seen: &mut HashSet<PathBuf>) {
                if node.panel_name == "DocumentView" {
                    if let PanelInfo::Panel(v) = &node.info {
                        if let Some(p) = v.get("path").and_then(|x| x.as_str()) {
                            let pb = PathBuf::from(p);
                            if seen.insert(pb.clone()) {
                                out.push(pb);
                            }
                        }
                    }
                }
                for child in &node.children {
                    walk(child, out, seen);
                }
            }
            walk(&state.center, &mut out, &mut seen);
        }
    }

    for tab in ws_state.left_tabs.iter().chain(&ws_state.right_tabs) {
        if let PersistedTab::Document { path } = tab {
            if seen.insert(path.clone()) {
                out.push(path.clone());
            }
        }
    }

    out
}

/// Manages the center `DockArea`, its `DockSkin`, the live panel entity registry,
/// and active-panel resolution across arbitrary horizontal/vertical splits.
pub(super) struct DockManager {
    dock_area: Entity<DockArea>,
    _dock_skin: Rc<DockSkin>,
    index: PanelRegistryIndex,
    entries: HashMap<PanelId, PanelEntry>,
    last_group_active: HashMap<NodeId, PanelId>,
}

impl DockManager {
    pub(super) fn new(window: &mut Window, cx: &mut App) -> Self {
        let (dock_area, dock_skin) = DockSkin::dock_area("workbench-dock", Some(1), window, cx);
        dock_skin.set_panel_style(PanelStyle::TabBar, cx);
        dock_skin.set_close_button_visible(false, cx);
        dock_skin.set_toggle_button_visible(false, cx);
        dock_area.update(cx, |area, cx| {
            area.set_center_emptiable(true, window, cx);
        });

        Self {
            dock_area,
            _dock_skin: dock_skin,
            index: PanelRegistryIndex::default(),
            entries: HashMap::new(),
            last_group_active: HashMap::new(),
        }
    }

    pub(super) fn dock_area(&self) -> &Entity<DockArea> {
        &self.dock_area
    }

    pub(super) fn is_empty(&self, cx: &App) -> bool {
        self.dock_area.read(cx).is_empty(DockPlacement::Center, cx)
    }

    pub(super) fn group_count(&self, cx: &App) -> usize {
        let Some(tree) = self.dock_area.read(cx).layout(DockPlacement::Center) else {
            return 0;
        };
        let mut count = 0usize;
        tree.root().walk(&mut |node| {
            if matches!(node.kind(), PaneRef::Tabs { panels, .. } if !panels.is_empty()) {
                count += 1;
            }
        });
        count
    }

    pub(super) fn all_tabs_groups(&self, cx: &App) -> Vec<(NodeId, Vec<PanelId>, usize)> {
        let Some(tree) = self.dock_area.read(cx).layout(DockPlacement::Center) else {
            return Vec::new();
        };
        let mut groups = Vec::new();
        tree.root().walk(&mut |node| {
            if let PaneRef::Tabs { panels, active_ix } = node.kind() {
                if !panels.is_empty() {
                    groups.push((node.id(), panels.to_vec(), active_ix));
                }
            }
        });
        groups
    }

    pub(super) fn visible_panel_ids(&self, cx: &App) -> HashSet<PanelId> {
        self.all_tabs_groups(cx)
            .into_iter()
            .filter_map(|(_, panels, active_ix)| panels.get(active_ix).copied())
            .collect()
    }

    pub(super) fn is_repo_graph_visible(&self, repo_id: &RepoId, cx: &App) -> bool {
        let Some(pid) = self.index.id_for_repo(repo_id) else {
            return false;
        };
        self.visible_panel_ids(cx).contains(&pid)
    }

    pub(super) fn is_doc_visible(&self, path: &Path, cx: &App) -> bool {
        let Some(pid) = self.index.id_for_path(path) else {
            return false;
        };
        self.visible_panel_ids(cx).contains(&pid)
    }

    pub(super) fn panel_id_for_repo(&self, repo_id: &RepoId) -> Option<PanelId> {
        self.index.id_for_repo(repo_id)
    }

    pub(super) fn panel_id_for_path(&self, canonical_path: &Path) -> Option<PanelId> {
        self.index.id_for_path(canonical_path)
    }

    pub(super) fn panel_id_for_revision(&self, key: &RevisionSnapshotKey) -> Option<PanelId> {
        self.index.id_for_revision(key)
    }

    /// Opens or focuses a deduplicated read-only revision snapshot tab (excluded from `state.json`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn open_revision_snapshot(
        &mut self,
        key: RevisionSnapshotKey,
        live_path: PathBuf,
        title: String,
        view: Entity<DocumentView>,
        subs: Vec<Subscription>,
        split_right: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> PanelId {
        if let Some(existing) = self.index.id_for_revision(&key) {
            self.select_panel(existing, window, cx);
            return existing;
        }
        self.insert_panel(
            PanelEntry::RevisionSnapshot {
                key,
                live_path,
                title,
                view,
                _subs: subs,
            },
            split_right,
            window,
            cx,
        )
    }

    pub(super) fn entry(&self, id: PanelId) -> Option<&PanelEntry> {
        self.entries.get(&id)
    }

    pub(super) fn entries(&self) -> impl Iterator<Item = (PanelId, &PanelEntry)> {
        self.entries.iter().map(|(id, e)| (*id, e))
    }

    pub(super) fn register_entry(&mut self, id: PanelId, entry: PanelEntry) {
        let key = match &entry {
            PanelEntry::GitGraph { repo_id, .. } => PanelKey::GitGraph(repo_id.clone()),
            PanelEntry::Document { canonical_path, .. } => {
                PanelKey::Document(canonical_path.clone())
            }
            PanelEntry::RevisionSnapshot { key, .. } => PanelKey::RevisionSnapshot(key.clone()),
        };
        self.index.register(id, key);
        self.entries.insert(id, entry);
    }

    pub(super) fn update_graph_repo(
        &mut self,
        id: PanelId,
        new_repo_id: RepoId,
        new_title: String,
    ) {
        self.index.update_graph_repo(id, new_repo_id.clone());
        if let Some(PanelEntry::GitGraph { repo_id, title, .. }) = self.entries.get_mut(&id) {
            *repo_id = new_repo_id;
            *title = new_title;
        }
    }

    /// Selects an already-registered panel inside `DockArea` and marks it active.
    pub(super) fn select_panel(&mut self, id: PanelId, window: &mut Window, cx: &mut App) {
        self.dock_area.update(cx, |area, cx| {
            area.select_panel(id, window, cx);
        });
        self.index.set_active_panel(Some(id));
        if let Some(entry) = self.entries.get(&id) {
            match entry {
                PanelEntry::GitGraph { view, .. } => {
                    let handle = view.read(cx).focus_handle(cx);
                    window.focus(&handle, cx);
                }
                PanelEntry::Document { view, .. } | PanelEntry::RevisionSnapshot { view, .. } => {
                    let handle = view.read(cx).focus_handle(cx);
                    window.focus(&handle, cx);
                }
            }
        }
    }

    /// Inserts a newly created panel entry into `DockArea` (splitting right if requested
    /// and a target tab group exists, or inserting into the active tab group otherwise).
    pub(super) fn insert_panel(
        &mut self,
        entry: PanelEntry,
        split_right: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> PanelId {
        let (id, handle) = match &entry {
            PanelEntry::GitGraph { view, .. } => {
                (PanelId::from(view.entity_id()), panel_handle(view.clone()))
            }
            PanelEntry::Document { view, .. } | PanelEntry::RevisionSnapshot { view, .. } => {
                (PanelId::from(view.entity_id()), panel_handle(view.clone()))
            }
        };
        self.register_entry(id, entry);
        self.place_new_panel(id, handle, split_right, window, cx);
        id
    }

    fn place_new_panel(
        &mut self,
        new_id: PanelId,
        handle: std::sync::Arc<dyn gpui_component::dock::BasePanelView>,
        split_right: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let target_node = self.active_or_first_group_node(window, cx);
        let groups_before = self.all_tabs_groups(cx);

        self.dock_area.update(cx, |area, cx| {
            area.add_panel_view(handle, DockPlacement::Center, None, window, cx);
            if split_right {
                if let Some(target) = target_node {
                    // If there's already another group different from `target` and we were asked to
                    // open in split right from a secondary action, check if we only have 1 group;
                    // always honor explicit split_right via `split_at` when splitting from `target`.
                    if groups_before.len() <= 1 {
                        area.split_at(target, new_id, Placement::Right, window, cx);
                    } else if let Some((other_node, _, _)) =
                        groups_before.iter().find(|(nid, _, _)| *nid != target)
                    {
                        area.move_panel(
                            new_id,
                            InsertTarget::Tabs {
                                node: *other_node,
                                ix: None,
                                activate: true,
                            },
                            window,
                            cx,
                        );
                    } else {
                        area.split_at(target, new_id, Placement::Right, window, cx);
                    }
                }
            } else if let Some(target) = target_node {
                let current_node = area
                    .layout(DockPlacement::Center)
                    .and_then(|t| t.find_panel_node(new_id));
                if current_node != Some(target) {
                    area.move_panel(
                        new_id,
                        InsertTarget::Tabs {
                            node: target,
                            ix: None,
                            activate: true,
                        },
                        window,
                        cx,
                    );
                }
            }
        });

        self.index.set_active_panel(Some(new_id));
    }

    /// Splits an existing registered panel into a new right-hand pane beside `target_node`.
    pub(super) fn split_existing_panel_right(
        &mut self,
        target_node: NodeId,
        panel_id: PanelId,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.dock_area.update(cx, |area, cx| {
            area.split_at(target_node, panel_id, Placement::Right, window, cx);
        });
        self.index.set_active_panel(Some(panel_id));
    }

    /// Returns `(group_node_id, tabs_in_group, total_groups)` for the tab group containing `panel_id`.
    pub(super) fn panel_group_info(
        &self,
        panel_id: PanelId,
        cx: &App,
    ) -> Option<(NodeId, usize, usize)> {
        let groups = self.all_tabs_groups(cx);
        let total_groups = groups.len();
        groups.into_iter().find_map(|(node_id, panels, _)| {
            panels
                .contains(&panel_id)
                .then_some((node_id, panels.len(), total_groups))
        })
    }

    /// Moves `panel_id` to another split group if one exists, or splits it right when its
    /// current group contains at least 2 tabs. Returns `true` if the panel was moved/split.
    pub(super) fn move_panel_to_other_split(
        &mut self,
        panel_id: PanelId,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let groups = self.all_tabs_groups(cx);
        let Some((my_node, my_panels, _)) = groups
            .iter()
            .find(|(_, panels, _)| panels.contains(&panel_id))
        else {
            return false;
        };

        if let Some((other_node, _, _)) = groups.iter().find(|(nid, _, _)| nid != my_node) {
            let target_node = *other_node;
            self.dock_area.update(cx, |area, cx| {
                area.move_panel(
                    panel_id,
                    InsertTarget::Tabs {
                        node: target_node,
                        ix: None,
                        activate: true,
                    },
                    window,
                    cx,
                );
            });
            self.index.set_active_panel(Some(panel_id));
            return true;
        }

        if my_panels.len() >= 2 {
            self.split_existing_panel_right(*my_node, panel_id, window, cx);
            return true;
        }

        false
    }

    /// Returns ordered [`TabCloseItem`] descriptors for every tab in the Dock tab group
    /// containing `anchor`, ready to feed into [`crate::context_menu::plan_tab_batch_close`].
    pub(super) fn tab_items_in_group_containing(
        &self,
        anchor: PanelId,
        cx: &App,
    ) -> Vec<TabCloseItem<PanelId>> {
        let groups = self.all_tabs_groups(cx);
        let Some((_, panels, _)) = groups
            .into_iter()
            .find(|(_, panels, _)| panels.contains(&anchor))
        else {
            return Vec::new();
        };

        panels
            .into_iter()
            .map(|pid| {
                let is_dirty = match self.entries.get(&pid) {
                    Some(PanelEntry::Document { view, .. }) => view.read(cx).is_dirty(),
                    _ => false,
                };
                TabCloseItem { id: pid, is_dirty }
            })
            .collect()
    }

    /// Migrates open document entries matching `old_path` (either the exact file or any
    /// descendant of a renamed directory) to their new paths under `new_path`.
    pub(super) fn migrate_renamed_paths(
        &mut self,
        old_path: &Path,
        new_path: &Path,
    ) -> Vec<(PanelId, PathBuf, PathBuf, Entity<DocumentView>)> {
        let relocated = self.index.migrate_document_paths(old_path, new_path);
        let mut out = Vec::with_capacity(relocated.len());
        for (pid, old_doc_path, new_doc_path) in relocated {
            if let Some(PanelEntry::Document {
                canonical_path,
                title,
                view,
                ..
            }) = self.entries.get_mut(&pid)
            {
                *canonical_path = new_doc_path.clone();
                if let Some(name) = new_doc_path.file_name() {
                    *title = name.to_string_lossy().into_owned();
                }
                out.push((pid, old_doc_path, new_doc_path, view.clone()));
            }
        }
        out
    }

    /// Returns all open document `PanelId`s whose canonical path equals `target` or lies
    /// inside `target` (for closing tabs after file/directory deletion).
    pub(super) fn panel_ids_under_path(&self, target: &Path) -> Vec<PanelId> {
        self.entries
            .iter()
            .filter_map(|(pid, entry)| match entry {
                PanelEntry::Document { canonical_path, .. }
                    if canonical_path == target || canonical_path.starts_with(target) =>
                {
                    Some(*pid)
                }
                _ => None,
            })
            .collect()
    }

    /// Merges all split groups back into the first tab group without closing any tabs.
    pub(super) fn collapse_splits_into_single_group(&mut self, window: &mut Window, cx: &mut App) {
        let groups = self.all_tabs_groups(cx);
        if groups.len() <= 1 {
            return;
        }
        let primary_node = groups[0].0;
        let to_move: Vec<PanelId> = groups[1..]
            .iter()
            .flat_map(|(_, panels, _)| panels.iter().copied())
            .collect();
        self.dock_area.update(cx, |area, cx| {
            for pid in to_move {
                area.move_panel(
                    pid,
                    InsertTarget::Tabs {
                        node: primary_node,
                        ix: None,
                        activate: false,
                    },
                    window,
                    cx,
                );
            }
        });
    }

    /// Removes a panel from `DockArea` and the registry.
    pub(super) fn remove_panel(&mut self, id: PanelId, window: &mut Window, cx: &mut App) {
        let Some(entry) = self.entries.remove(&id) else {
            return;
        };
        self.index.remove(id);
        match entry {
            PanelEntry::GitGraph { view, .. } => {
                self.dock_area.update(cx, |area, cx| {
                    area.remove_panel(view, window, cx);
                });
            }
            PanelEntry::Document { view, .. } | PanelEntry::RevisionSnapshot { view, .. } => {
                self.dock_area.update(cx, |area, cx| {
                    area.remove_panel(view, window, cx);
                });
            }
        }
    }

    /// Replaces the entire center layout with a freshly constructed `DockLayout`.
    pub(super) fn set_center_layout(
        &mut self,
        layout: DockLayout,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.dock_area.update(cx, |area, cx| {
            area.set_center(layout, window, cx);
        });
        self.sync_after_layout_change(window, cx);
    }

    /// Empties `DockArea` center and clears all panel registrations (used when switching workspaces).
    pub(super) fn clear_all(&mut self, window: &mut Window, cx: &mut App) {
        self.index.clear();
        self.entries.clear();
        self.last_group_active.clear();
        self.dock_area.update(cx, |area, cx| {
            area.set_center(DockLayout::h_split(), window, cx);
        });
    }

    /// Reconciles registry & active-panel tracking after `DockEvent::LayoutChanged`.
    pub(super) fn sync_after_layout_change(&mut self, window: &Window, cx: &App) {
        let groups = self.all_tabs_groups(cx);
        let mut live: HashSet<PanelId> = HashSet::new();
        let mut current_group_active: HashMap<NodeId, PanelId> = HashMap::new();
        let mut first_active: Option<PanelId> = None;

        for (node_id, panels, active_ix) in &groups {
            for pid in panels {
                live.insert(*pid);
            }
            if let Some(active_pid) = panels.get(*active_ix).copied() {
                current_group_active.insert(*node_id, active_pid);
                if first_active.is_none() {
                    first_active = Some(active_pid);
                }
            }
        }

        let dead = self.index.retain_live(&live);
        for id in dead {
            self.entries.remove(&id);
        }

        // Detect if a tab group's active tab changed (user clicked a tab).
        let changed_active = current_group_active.iter().find_map(|(node_id, pid)| {
            let prev = self.last_group_active.get(node_id);
            (prev != Some(pid)).then_some(*pid)
        });

        if let Some(pid) = changed_active {
            self.index.set_active_panel(Some(pid));
        } else if let Some(focused) = self.find_focused_panel(window, cx) {
            self.index.set_active_panel(Some(focused));
        } else if self
            .index
            .active_panel()
            .is_none_or(|pid| !live.contains(&pid))
        {
            self.index.set_active_panel(first_active);
        }

        self.last_group_active = current_group_active;
    }

    /// Updates tracked active panel if window focus moved into a visible dock panel.
    pub(super) fn sync_active_from_focus(&mut self, window: &Window, cx: &App) {
        if let Some(focused) = self.find_focused_panel(window, cx) {
            self.index.set_active_panel(Some(focused));
        }
    }

    /// Resolves the active panel for keyboard actions and statusbar display.
    pub(super) fn resolve_active_panel(&self, window: &Window, cx: &App) -> Option<PanelId> {
        if let Some(focused) = self.find_focused_panel(window, cx) {
            return Some(focused);
        }
        if let Some(pid) = self.index.active_panel() {
            if self.entries.contains_key(&pid) {
                return Some(pid);
            }
        }
        self.all_tabs_groups(cx)
            .into_iter()
            .find_map(|(_, panels, active_ix)| panels.get(active_ix).copied())
    }

    pub(super) fn active_entry(&self, window: &Window, cx: &App) -> Option<&PanelEntry> {
        let pid = self.resolve_active_panel(window, cx)?;
        self.entries.get(&pid)
    }

    pub(super) fn active_or_first_group_node(&self, window: &Window, cx: &App) -> Option<NodeId> {
        let tree = self.dock_area.read(cx).layout(DockPlacement::Center)?;
        if let Some(pid) = self.resolve_active_panel(window, cx) {
            if let Some(node) = tree.find_panel_node(pid) {
                return Some(node);
            }
        }
        first_tabs_node(tree.root())
    }

    fn find_focused_panel(&self, window: &Window, cx: &App) -> Option<PanelId> {
        let visible = self.visible_panel_ids(cx);
        for pid in visible {
            if let Some(entry) = self.entries.get(&pid) {
                let contains = match entry {
                    PanelEntry::GitGraph { view, .. } => {
                        view.read(cx).focus_handle(cx).contains_focused(window, cx)
                    }
                    PanelEntry::Document { view, .. }
                    | PanelEntry::RevisionSnapshot { view, .. } => {
                        view.read(cx).focus_handle(cx).contains_focused(window, cx)
                    }
                };
                if contains {
                    return Some(pid);
                }
            }
        }
        None
    }

    /// Returns all currently dirty open documents in deterministic tab order.
    pub(super) fn dirty_documents(&self, cx: &App) -> Vec<DirtyDocSummary> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for (_, panels, _) in self.all_tabs_groups(cx) {
            for pid in panels {
                if let Some(PanelEntry::Document {
                    canonical_path,
                    title,
                    view,
                    ..
                }) = self.entries.get(&pid)
                {
                    if view.read(cx).is_dirty() && seen.insert(canonical_path.clone()) {
                        out.push(DirtyDocSummary {
                            path: canonical_path.clone(),
                            title: title.clone(),
                        });
                    }
                }
            }
        }
        out
    }

    /// Returns canonical paths of all open documents (for the filesystem watcher).
    pub(super) fn open_document_paths(&self) -> Vec<PathBuf> {
        self.entries
            .values()
            .filter_map(|entry| entry.doc_path().map(Path::to_path_buf))
            .collect()
    }

    /// Dumps the live `DockAreaState` for JSON persistence in `state.json`,
    /// excluding ephemeral read-only revision snapshot tabs.
    pub(super) fn dump_state(&self, cx: &App) -> DockAreaState {
        let mut state = self.dock_area.read(cx).dump(cx);
        strip_non_persisted_panel_states(&mut state.center);
        state
    }

    /// Collects flat `PersistedTab`s in layout order for backward-compatible `left_tabs` persistence.
    pub(super) fn persisted_tabs(&self, cx: &App) -> Vec<PersistedTab> {
        let mut out = Vec::new();
        for (_, panels, _) in self.all_tabs_groups(cx) {
            for pid in panels {
                if let Some(tab) = self.entries.get(&pid).and_then(PanelEntry::to_persisted) {
                    out.push(tab);
                }
            }
        }
        out
    }
}

/// Recursively strips ephemeral `"RevisionSnapshot"` leaves from a serialized `PanelState` tree
/// so read-only historical revision tabs are never persisted to `state.json`.
pub(super) fn strip_non_persisted_panel_states(node: &mut PanelState) -> bool {
    match &mut node.info {
        PanelInfo::Panel(_) => node.panel_name != "RevisionSnapshot",
        PanelInfo::Tabs { active_index } => {
            let mut kept = Vec::with_capacity(node.children.len());
            let mut adjusted_active = *active_index;
            for (ix, mut child) in node.children.drain(..).enumerate() {
                if strip_non_persisted_panel_states(&mut child) {
                    kept.push(child);
                } else if ix < *active_index {
                    adjusted_active = adjusted_active.saturating_sub(1);
                }
            }
            node.children = kept;
            if node.children.is_empty() {
                *active_index = 0;
                false
            } else {
                *active_index = adjusted_active.min(node.children.len() - 1);
                true
            }
        }
        PanelInfo::Stack { sizes, .. } => {
            let mut kept_children = Vec::with_capacity(node.children.len());
            let mut kept_sizes = Vec::with_capacity(sizes.len());
            for (ix, mut child) in node.children.drain(..).enumerate() {
                if strip_non_persisted_panel_states(&mut child) {
                    kept_children.push(child);
                    if let Some(sz) = sizes.get(ix).copied() {
                        kept_sizes.push(sz);
                    }
                }
            }
            node.children = kept_children;
            *sizes = kept_sizes;
            !node.children.is_empty()
        }
    }
}

fn first_tabs_node(node: &PaneNode) -> Option<NodeId> {
    match node.kind() {
        PaneRef::Tabs { panels, .. } if !panels.is_empty() => Some(node.id()),
        PaneRef::Split { children, .. } => children.iter().find_map(first_tabs_node),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::px;

    #[test]
    fn panel_registry_index_lookup_dedup_and_repo_switch() {
        let mut idx = PanelRegistryIndex::default();
        let p1 = PanelId::from_u64(1);
        let p2 = PanelId::from_u64(2);
        let p3 = PanelId::from_u64(3);
        let r1 = RepoId("repo-a".into());
        let r2 = RepoId("repo-b".into());
        let doc_path = PathBuf::from("/ws/README.md");

        idx.register(p1, PanelKey::GitGraph(r1.clone()));
        idx.register(p2, PanelKey::Document(doc_path.clone()));
        idx.set_active_panel(Some(p2));

        assert_eq!(idx.id_for_repo(&r1), Some(p1));
        assert_eq!(idx.id_for_path(&doc_path), Some(p2));
        assert_eq!(idx.active_panel(), Some(p2));
        assert_eq!(idx.len(), 2);

        // Registering another PanelId with the same canonical path deduplicates cleanly
        idx.register(p3, PanelKey::Document(doc_path.clone()));
        assert_eq!(idx.id_for_path(&doc_path), Some(p3));
        assert_eq!(idx.len(), 2);

        // Switching repo on p1 updates lookup map
        assert!(idx.update_graph_repo(p1, r2.clone()));
        assert_eq!(idx.id_for_repo(&r1), None);
        assert_eq!(idx.id_for_repo(&r2), Some(p1));

        // Removing active panel falls back to surviving panel
        idx.set_active_panel(Some(p3));
        idx.remove(p3);
        assert_eq!(idx.id_for_path(&doc_path), None);
        assert_eq!(idx.active_panel(), Some(p1));
    }

    #[test]
    fn panel_registry_index_migrates_renamed_file_and_directory_children() {
        let mut idx = PanelRegistryIndex::default();
        let p_file = PanelId::from_u64(10);
        let p_child_a = PanelId::from_u64(11);
        let p_child_b = PanelId::from_u64(12);
        let p_sibling = PanelId::from_u64(13);

        idx.register(p_file, PanelKey::Document(PathBuf::from("/ws/old.md")));
        idx.register(p_child_a, PanelKey::Document(PathBuf::from("/ws/src/a.rs")));
        idx.register(
            p_child_b,
            PanelKey::Document(PathBuf::from("/ws/src/nested/b.rs")),
        );
        // Path prefix trap: `/ws/src2/c.rs` must NOT match `/ws/src`
        idx.register(
            p_sibling,
            PanelKey::Document(PathBuf::from("/ws/src2/c.rs")),
        );

        let moved_file =
            idx.migrate_document_paths(Path::new("/ws/old.md"), Path::new("/ws/new.md"));
        assert_eq!(moved_file.len(), 1);
        assert_eq!(idx.id_for_path(Path::new("/ws/old.md")), None);
        assert_eq!(idx.id_for_path(Path::new("/ws/new.md")), Some(p_file));

        let moved_dir = idx.migrate_document_paths(Path::new("/ws/src"), Path::new("/ws/lib"));
        assert_eq!(moved_dir.len(), 2);
        assert_eq!(idx.id_for_path(Path::new("/ws/src/a.rs")), None);
        assert_eq!(idx.id_for_path(Path::new("/ws/lib/a.rs")), Some(p_child_a));
        assert_eq!(
            idx.id_for_path(Path::new("/ws/lib/nested/b.rs")),
            Some(p_child_b)
        );
        // Sibling with shared string prefix must remain untouched
        assert_eq!(idx.id_for_path(Path::new("/ws/src2/c.rs")), Some(p_sibling));
    }

    #[test]
    fn parse_dock_area_state_reconstructs_nested_splits_and_deduplicates() {
        let mut left_tabs = PanelState::new("TabPanel");
        left_tabs.info = PanelInfo::tabs(1);
        left_tabs.add_child(PanelState {
            panel_name: "GitGraphView".into(),
            children: vec![],
            info: PanelInfo::panel(serde_json::json!({ "repo_id": "r1" })),
        });
        left_tabs.add_child(PanelState {
            panel_name: "DocumentView".into(),
            children: vec![],
            info: PanelInfo::panel(serde_json::json!({ "path": "/ws/a.rs" })),
        });

        let mut right_top = PanelState::new("TabPanel");
        right_top.info = PanelInfo::tabs(0);
        // Duplicate of /ws/a.rs should be skipped; /ws/missing.rs should be filtered out; /ws/b.md kept
        right_top.add_child(PanelState {
            panel_name: "DocumentView".into(),
            children: vec![],
            info: PanelInfo::panel(serde_json::json!({ "path": "/ws/a.rs" })),
        });
        right_top.add_child(PanelState {
            panel_name: "DocumentView".into(),
            children: vec![],
            info: PanelInfo::panel(serde_json::json!({ "path": "/ws/missing.rs" })),
        });
        right_top.add_child(PanelState {
            panel_name: "DocumentView".into(),
            children: vec![],
            info: PanelInfo::panel(serde_json::json!({ "path": "/ws/b.md" })),
        });

        let mut right_bottom = PanelState::new("TabPanel");
        right_bottom.info = PanelInfo::tabs(0);
        right_bottom.add_child(PanelState {
            panel_name: "GitGraphView".into(),
            children: vec![],
            info: PanelInfo::panel(serde_json::json!({ "repo_id": "r2" })),
        });

        let mut right_vsplit = PanelState::new("StackPanel");
        right_vsplit.info = PanelInfo::stack(vec![px(300.0), px(240.0)], Axis::Vertical);
        right_vsplit.add_child(right_top);
        right_vsplit.add_child(right_bottom);

        let mut center = PanelState::new("StackPanel");
        center.info = PanelInfo::stack(vec![px(520.0), px(480.0)], Axis::Horizontal);
        center.add_child(left_tabs);
        center.add_child(right_vsplit);

        let state = DockAreaState {
            version: Some(1),
            center,
            left_dock: None,
            right_dock: None,
            bottom_dock: None,
        };
        let json_val = serde_json::to_value(&state).unwrap();

        let parsed = parse_dock_area_state(
            &json_val,
            |rid| rid.0 == "r1" || rid.0 == "r2",
            |p| p == Path::new("/ws/a.rs") || p == Path::new("/ws/b.md"),
        )
        .expect("layout should parse");

        match parsed {
            RestoredLayoutNode::Split { axis, children } => {
                assert_eq!(axis, Axis::Horizontal);
                assert_eq!(children.len(), 2);
                assert_eq!(children[0].1, Some(520.0));
                assert_eq!(
                    children[0].0,
                    RestoredLayoutNode::Tabs {
                        panels: vec![
                            RestoredPanelSpec::GitGraph {
                                repo_id: RepoId("r1".into())
                            },
                            RestoredPanelSpec::Document {
                                path: PathBuf::from("/ws/a.rs")
                            },
                        ],
                        active_index: 1,
                    }
                );
                match &children[1].0 {
                    RestoredLayoutNode::Split {
                        axis: inner_axis,
                        children: inner,
                    } => {
                        assert_eq!(*inner_axis, Axis::Vertical);
                        assert_eq!(inner.len(), 2);
                        assert_eq!(
                            inner[0].0,
                            RestoredLayoutNode::Tabs {
                                panels: vec![RestoredPanelSpec::Document {
                                    path: PathBuf::from("/ws/b.md")
                                }],
                                active_index: 0,
                            }
                        );
                        assert_eq!(
                            inner[1].0,
                            RestoredLayoutNode::Tabs {
                                panels: vec![RestoredPanelSpec::GitGraph {
                                    repo_id: RepoId("r2".into())
                                }],
                                active_index: 0,
                            }
                        );
                    }
                    other => panic!("expected vertical split, got {other:?}"),
                }
            }
            other => panic!("expected horizontal split, got {other:?}"),
        }
    }

    #[test]
    fn parse_dock_area_state_invalid_or_empty_returns_none_and_falls_back_to_legacy() {
        let bad = serde_json::json!({ "not": "a dock state" });
        assert!(parse_dock_area_state(&bad, |_| true, |_| true).is_none());

        let ws_state = WorkspaceSessionState {
            split_open: true,
            left_tabs: vec![PersistedTab::GitGraph {
                repo_id: "r1".into(),
            }],
            left_active_tab: Some(0),
            right_tabs: vec![PersistedTab::Document {
                path: PathBuf::from("/ws/readme.md"),
            }],
            right_active_tab: Some(0),
            ..Default::default()
        };
        let legacy = legacy_tabs_to_layout(
            &ws_state,
            |rid| rid.0 == "r1",
            |p| p == Path::new("/ws/readme.md"),
        )
        .expect("legacy layout should convert");

        assert_eq!(
            legacy,
            RestoredLayoutNode::Split {
                axis: Axis::Horizontal,
                children: vec![
                    (
                        RestoredLayoutNode::Tabs {
                            panels: vec![RestoredPanelSpec::GitGraph {
                                repo_id: RepoId("r1".into())
                            }],
                            active_index: 0,
                        },
                        None,
                    ),
                    (
                        RestoredLayoutNode::Tabs {
                            panels: vec![RestoredPanelSpec::Document {
                                path: PathBuf::from("/ws/readme.md")
                            }],
                            active_index: 0,
                        },
                        None,
                    ),
                ],
            }
        );
    }

    #[test]
    fn panel_registry_index_deduplicates_revision_snapshots_independently_of_live_docs() {
        let mut idx = PanelRegistryIndex::default();
        let live_id = PanelId::from_u64(100);
        let rev_a_id = PanelId::from_u64(101);
        let rev_a_dup = PanelId::from_u64(102);
        let rev_b_id = PanelId::from_u64(103);

        let live_path = PathBuf::from("/ws/src/main.rs");
        let key_a = RevisionSnapshotKey {
            repo_id: RepoId("r1".into()),
            revision: "abc1234".into(),
            rel_path: "src/main.rs".into(),
        };
        let key_b = RevisionSnapshotKey {
            repo_id: RepoId("r1".into()),
            revision: "def5678".into(),
            rel_path: "src/main.rs".into(),
        };

        idx.register(live_id, PanelKey::Document(live_path.clone()));
        idx.register(rev_a_id, PanelKey::RevisionSnapshot(key_a.clone()));
        idx.register(rev_b_id, PanelKey::RevisionSnapshot(key_b.clone()));

        assert_eq!(idx.id_for_path(&live_path), Some(live_id));
        assert_eq!(idx.id_for_revision(&key_a), Some(rev_a_id));
        assert_eq!(idx.id_for_revision(&key_b), Some(rev_b_id));
        assert_eq!(idx.len(), 3);

        // Re-registering same revision key replaces previous panel id without touching live doc
        idx.register(rev_a_dup, PanelKey::RevisionSnapshot(key_a.clone()));
        assert_eq!(idx.id_for_revision(&key_a), Some(rev_a_dup));
        assert_eq!(idx.id_for_path(&live_path), Some(live_id));
        assert_eq!(idx.len(), 3);

        // Removing revision snapshot does not remove live document
        idx.remove(rev_a_dup);
        assert_eq!(idx.id_for_revision(&key_a), None);
        assert_eq!(idx.id_for_path(&live_path), Some(live_id));
        assert_eq!(idx.len(), 2);
    }

    #[test]
    fn strip_non_persisted_panel_states_excludes_revision_snapshots() {
        let mut left_tabs = PanelState::new("TabPanel");
        left_tabs.info = PanelInfo::tabs(1);
        left_tabs.add_child(PanelState {
            panel_name: "RevisionSnapshot".into(),
            children: vec![],
            info: PanelInfo::panel(serde_json::json!({})),
        });
        left_tabs.add_child(PanelState {
            panel_name: "DocumentView".into(),
            children: vec![],
            info: PanelInfo::panel(serde_json::json!({ "path": "/ws/a.rs" })),
        });

        let mut right_only_snap = PanelState::new("TabPanel");
        right_only_snap.info = PanelInfo::tabs(0);
        right_only_snap.add_child(PanelState {
            panel_name: "RevisionSnapshot".into(),
            children: vec![],
            info: PanelInfo::panel(serde_json::json!({})),
        });

        let mut center = PanelState::new("StackPanel");
        center.info = PanelInfo::stack(vec![px(500.0), px(400.0)], Axis::Horizontal);
        center.add_child(left_tabs);
        center.add_child(right_only_snap);

        assert!(strip_non_persisted_panel_states(&mut center));
        assert_eq!(center.children.len(), 1);
        assert_eq!(center.children[0].children.len(), 1);
        assert_eq!(center.children[0].children[0].panel_name, "DocumentView");
        assert!(matches!(
            center.children[0].info,
            PanelInfo::Tabs { active_index: 0 }
        ));
    }
}
