//! Static configuration (`config.toml`), volatile session state (`state.json`),
//! and VS Code `.code-workspace` (JSON5/JSONC) parsing for GitVein.
//!
//! Hard invariant: GitVein never writes configuration or cache files into any
//! user repository or workspace directory.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const CONFIG_VERSION: u32 = 1;
pub const ENV_CONFIG_PATH: &str = "GITVEIN_CONFIG_PATH";
pub const DEFAULT_UI_SCALE: f32 = 1.0;
pub const MIN_UI_SCALE: f32 = 0.80;
pub const MAX_UI_SCALE: f32 = 1.50;
pub const UI_SCALE_STEP: f32 = 0.05;

pub const DEFAULT_EXCLUDE_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    ".next",
    ".nuxt",
    "vendor",
    "Pods",
    "venv",
    ".venv",
    "__pycache__",
    ".gradle",
    ".idea",
    ".vscode",
    ".cache",
    ".cargo",
    ".turbo",
    ".parcel-cache",
    "coverage",
    "DerivedData",
    "tmp",
];

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read file {path}: {source}")]
    ReadFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to write file {path}: {source}")]
    WriteFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse config TOML at {path}: {source}")]
    ParseToml {
        path: PathBuf,
        #[source]
        source: Box<toml::de::Error>,
    },
    #[error("failed to serialize config TOML: {0}")]
    SerializeToml(#[from] toml::ser::Error),
    #[error("failed to parse state JSON at {path}: {source}")]
    ParseJson {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("failed to serialize state JSON: {0}")]
    SerializeJson(#[from] serde_json::Error),
    #[error("failed to parse .code-workspace at {path}: {source}")]
    ParseCodeWorkspace {
        path: PathBuf,
        #[source]
        source: Box<json5::Error>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreset {
    #[default]
    Gitvein,
    TokyoNight,
    Catppuccin,
    Nord,
    OneDark,
    Gruvbox,
    Github,
    RosePine,
}

impl ThemePreset {
    pub const ALL: [Self; 8] = [
        Self::Gitvein,
        Self::TokyoNight,
        Self::Catppuccin,
        Self::Nord,
        Self::OneDark,
        Self::Gruvbox,
        Self::Github,
        Self::RosePine,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Gitvein => "GitVein",
            Self::TokyoNight => "Tokyo Night",
            Self::Catppuccin => "Catppuccin",
            Self::Nord => "Nord",
            Self::OneDark => "One Dark",
            Self::Gruvbox => "Gruvbox",
            Self::Github => "GitHub",
            Self::RosePine => "Rosé Pine",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UiDensity {
    Compact,
    #[default]
    Comfortable,
    Spacious,
}

impl UiDensity {
    pub const ALL: [Self; 3] = [Self::Compact, Self::Comfortable, Self::Spacious];

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::Comfortable => "Comfortable",
            Self::Spacious => "Spacious",
        }
    }

    pub const fn display_name_for_locale(self, locale: Locale) -> &'static str {
        match (self, locale) {
            (Self::Compact, Locale::ZhCn) => "紧凑",
            (Self::Comfortable, Locale::ZhCn) => "默认",
            (Self::Spacious, Locale::ZhCn) => "宽松",
            (Self::Compact, Locale::EnUs) => "Compact",
            (Self::Comfortable, Locale::EnUs) => "Comfortable",
            (Self::Spacious, Locale::EnUs) => "Spacious",
        }
    }

    pub fn graph_row_height(self) -> f32 {
        match self {
            Self::Compact => 24.0,
            Self::Comfortable => 28.0,
            Self::Spacious => 32.0,
        }
    }

    pub fn tree_row_height(self) -> f32 {
        match self {
            Self::Compact => 24.0,
            Self::Comfortable => 26.0,
            Self::Spacious => 30.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Locale {
    #[default]
    ZhCn,
    EnUs,
}

impl Locale {
    pub const ALL: [Self; 2] = [Self::ZhCn, Self::EnUs];

    pub const fn code(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::EnUs => "en-US",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::ZhCn => "简体中文",
            Self::EnUs => "English",
        }
    }

    pub fn from_code(code: &str) -> Self {
        let normalized = code.trim().to_ascii_lowercase();
        if normalized.starts_with("en") {
            Self::EnUs
        } else {
            Self::ZhCn
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DiffMode {
    #[default]
    SideBySide,
    Inline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum InspectorPos {
    #[default]
    Bottom,
    Right,
}

/// Where the workspace list docks in the workbench chrome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkspacePanelPos {
    /// Stacked above the file tree in the left sidebar.
    Top,
    /// Dedicated right sidebar, leaving the file tree full-height on the left.
    #[default]
    Right,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub version: u32,
    pub ui: UiConfig,
    pub discovery: DiscoveryConfig,
    pub git: GitViewConfig,
    pub workspaces: Vec<WorkspaceConfig>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            ui: UiConfig::default(),
            discovery: DiscoveryConfig::default(),
            git: GitViewConfig::default(),
            workspaces: Vec::new(),
        }
    }
}

impl AppConfig {
    /// Clamps numeric fields to safe bounds and trims blank optional strings.
    pub fn sanitize(&mut self) {
        self.version = CONFIG_VERSION;
        let raw_scale = if self.ui.ui_scale.is_finite() {
            self.ui.ui_scale
        } else {
            DEFAULT_UI_SCALE
        };
        self.ui.ui_scale = (raw_scale.clamp(MIN_UI_SCALE, MAX_UI_SCALE) * 100.0).round() / 100.0;
        let raw_font = if self.ui.font_size.is_finite() {
            self.ui.font_size
        } else {
            13.0
        };
        self.ui.font_size = raw_font.clamp(10.0, 24.0);
        let raw_sidebar = if self.ui.sidebar_width.is_finite() {
            self.ui.sidebar_width
        } else {
            280.0
        };
        self.ui.sidebar_width = raw_sidebar.clamp(180.0, 520.0);
        if let Some(f) = &self.ui.ui_font_family {
            let trimmed = f.trim();
            if trimmed.is_empty() {
                self.ui.ui_font_family = None;
            } else if trimmed.len() != f.len() {
                self.ui.ui_font_family = Some(trimmed.to_string());
            }
        }
        if let Some(f) = &self.ui.font_family {
            let trimmed = f.trim();
            if trimmed.is_empty() {
                self.ui.font_family = None;
            } else if trimmed.len() != f.len() {
                self.ui.font_family = Some(trimmed.to_string());
            }
        }

        self.discovery.max_depth = self.discovery.max_depth.clamp(1, 12);
        self.discovery.max_dirs = self.discovery.max_dirs.clamp(100, 100_000);
        self.discovery.exclude_dirs = dedup_clean_strings(&self.discovery.exclude_dirs);

        self.git.initial_commit_batch = self.git.initial_commit_batch.clamp(50, 5_000);
        self.git.commit_page_size = self.git.commit_page_size.clamp(50, 5_000);
        self.git.watch_debounce_ms = self.git.watch_debounce_ms.clamp(50, 5_000);
        self.git.max_diff_file_bytes = self
            .git
            .max_diff_file_bytes
            .clamp(64 * 1024, 50 * 1024 * 1024);

        for ws in &mut self.workspaces {
            ws.name = ws.name.trim().to_string();
            if ws.name.is_empty() {
                ws.name = ws.id.clone();
            }
            if let Some(sl) = &ws.short_label {
                let t = sl.trim();
                if t.is_empty() {
                    ws.short_label = None;
                } else {
                    ws.short_label = Some(t.chars().take(2).collect());
                }
            }
            if let Some(md) = ws.max_depth {
                ws.max_depth = Some(md.clamp(1, 12));
            }
            if let Some(cw) = &ws.code_workspace {
                let t = cw.trim();
                if t.is_empty() {
                    ws.code_workspace = None;
                } else if t.len() != cw.len() {
                    ws.code_workspace = Some(t.to_string());
                }
            }
            ws.roots = dedup_clean_strings(&ws.roots);
            ws.exclude_dirs = dedup_clean_strings(&ws.exclude_dirs);
        }
    }

    /// Resets UI, discovery, and Git preferences to defaults while keeping configured workspaces.
    pub fn reset_preferences_keep_workspaces(&mut self) {
        self.ui = UiConfig::default();
        self.discovery = DiscoveryConfig::default();
        self.git = GitViewConfig::default();
    }

    /// Returns a clone with ephemeral (e.g. CLI-opened) workspaces removed for persistence.
    pub fn without_ephemeral_workspaces(&self) -> Self {
        let mut cloned = self.clone();
        cloned.workspaces.retain(|ws| !ws.ephemeral);
        cloned
    }
}

fn dedup_clean_strings(items: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        let trimmed = item.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub theme: ThemeMode,
    pub theme_preset: ThemePreset,
    pub locale: Locale,
    pub ui_scale: f32,
    pub ui_font_family: Option<String>,
    pub font_family: Option<String>,
    pub font_size: f32,
    pub density: UiDensity,
    pub default_diff_mode: DiffMode,
    pub default_inspector_pos: InspectorPos,
    pub workspace_panel_pos: WorkspacePanelPos,
    pub sidebar_width: f32,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            theme_preset: ThemePreset::Gitvein,
            locale: Locale::default(),
            ui_scale: DEFAULT_UI_SCALE,
            ui_font_family: None,
            font_family: None,
            font_size: 13.0,
            density: UiDensity::Comfortable,
            default_diff_mode: DiffMode::SideBySide,
            default_inspector_pos: InspectorPos::Bottom,
            workspace_panel_pos: WorkspacePanelPos::Right,
            sidebar_width: 280.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscoveryConfig {
    pub max_depth: usize,
    pub max_dirs: usize,
    pub follow_symlinks: bool,
    pub exclude_dirs: Vec<String>,
}

impl Default for DiscoveryConfig {
    fn default() -> Self {
        Self {
            max_depth: 4,
            max_dirs: 4_000,
            follow_symlinks: false,
            exclude_dirs: DEFAULT_EXCLUDE_DIRS
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GitViewConfig {
    pub initial_commit_batch: u32,
    pub commit_page_size: u32,
    pub watch_debounce_ms: u64,
    pub max_diff_file_bytes: usize,
}

impl Default for GitViewConfig {
    fn default() -> Self {
        Self {
            initial_commit_batch: 500,
            commit_page_size: 1000,
            watch_debounce_ms: 250,
            max_diff_file_bytes: 2 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct WorkspaceConfig {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub short_label: Option<String>,
    #[serde(default)]
    pub roots: Vec<String>,
    #[serde(default)]
    pub code_workspace: Option<String>,
    #[serde(default)]
    pub max_depth: Option<usize>,
    #[serde(default)]
    pub exclude_dirs: Vec<String>,
    #[serde(skip)]
    pub ephemeral: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedRoot {
    pub path: PathBuf,
    pub display_name: String,
}

impl WorkspaceConfig {
    /// Generates a unique ASCII slug ID for a newly added workspace.
    pub fn unique_id(name: &str, existing: &HashSet<String>) -> String {
        let mut slug = String::new();
        let mut prev_dash = false;
        for ch in name.chars() {
            if ch.is_ascii_alphanumeric() {
                slug.push(ch.to_ascii_lowercase());
                prev_dash = false;
            } else if !prev_dash && !slug.is_empty() {
                slug.push('-');
                prev_dash = true;
            }
        }
        let base = slug.trim_matches('-');
        let base = if base.is_empty() { "workspace" } else { base };
        if !existing.contains(base) {
            return base.to_string();
        }
        for n in 2..=9_999 {
            let candidate = format!("{base}-{n}");
            if !existing.contains(&candidate) {
                return candidate;
            }
        }
        format!("{base}-{}", existing.len() + 1)
    }

    /// Returns the 2-character badge label for the left Workspace Rail.
    pub fn effective_short_label(&self) -> String {
        if let Some(label) = &self.short_label {
            let trimmed = label.trim();
            if !trimmed.is_empty() {
                return trimmed.chars().take(2).collect();
            }
        }
        let trimmed = self.name.trim();
        let label: String = trimmed.chars().take(2).collect();
        if label.is_empty() {
            "WS".to_string()
        } else {
            label
        }
    }

    pub fn effective_max_depth(&self, global: &DiscoveryConfig) -> usize {
        self.max_depth.unwrap_or(global.max_depth)
    }

    pub fn effective_exclude_dirs(&self, global: &DiscoveryConfig) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for dir in global.exclude_dirs.iter().chain(&self.exclude_dirs) {
            if seen.insert(dir.clone()) {
                out.push(dir.clone());
            }
        }
        out
    }

    /// Primary human-readable path string for the title bar.
    pub fn display_path(&self) -> String {
        if let Some(cw) = &self.code_workspace {
            return cw.clone();
        }
        self.roots.first().cloned().unwrap_or_default()
    }

    /// Resolves and deduplicates all roots from `roots` and `code_workspace`.
    /// If one root is an ancestor of another (e.g. `.` and `ginko` in a `.code-workspace`),
    /// only the top-most ancestor is retained so the file tree never duplicates files.
    pub fn resolve_roots(&self) -> Result<Vec<ResolvedRoot>, ConfigError> {
        let mut raw_roots: Vec<ResolvedRoot> = Vec::new();

        for root in &self.roots {
            let expanded = expand_tilde(root);
            let canonical = canonicalize_or_normalize(&expanded);
            let display_name = canonical
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| root.clone());
            raw_roots.push(ResolvedRoot {
                path: canonical,
                display_name,
            });
        }

        if let Some(cw_raw) = &self.code_workspace {
            let cw_path = expand_tilde(cw_raw);
            let parsed = parse_code_workspace(&cw_path)?;
            raw_roots.extend(parsed);
        }

        Ok(deduplicate_overlapping_roots(raw_roots))
    }
}

#[derive(Debug, Deserialize)]
struct CodeWorkspaceFile {
    #[serde(default)]
    folders: Vec<CodeWorkspaceFolder>,
}

#[derive(Debug, Deserialize)]
struct CodeWorkspaceFolder {
    path: String,
    #[serde(default)]
    name: Option<String>,
}

/// Parses a VS Code `.code-workspace` file using `json5` (supporting comments and trailing commas).
pub fn parse_code_workspace(path: &Path) -> Result<Vec<ResolvedRoot>, ConfigError> {
    let raw = fs::read_to_string(path).map_err(|source| ConfigError::ReadFile {
        path: path.to_path_buf(),
        source,
    })?;
    let parsed: CodeWorkspaceFile =
        json5::from_str(&raw).map_err(|source| ConfigError::ParseCodeWorkspace {
            path: path.to_path_buf(),
            source: Box::new(source),
        })?;
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut out = Vec::with_capacity(parsed.folders.len());
    for folder in parsed.folders {
        let expanded = expand_tilde(&folder.path);
        let joined = if expanded.is_absolute() {
            expanded
        } else {
            base_dir.join(expanded)
        };
        let canonical = canonicalize_or_normalize(&joined);
        let display_name = folder.name.unwrap_or_else(|| {
            canonical
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| folder.path.clone())
        });
        out.push(ResolvedRoot {
            path: canonical,
            display_name,
        });
    }
    Ok(deduplicate_overlapping_roots(out))
}

/// Removes exact duplicates and any root that is a strict descendant of another root.
pub fn deduplicate_overlapping_roots(mut roots: Vec<ResolvedRoot>) -> Vec<ResolvedRoot> {
    // Sort shortest component count first so ancestors are always kept before descendants.
    roots.sort_by(|a, b| {
        a.path
            .components()
            .count()
            .cmp(&b.path.components().count())
            .then_with(|| a.path.cmp(&b.path))
    });

    let mut kept: Vec<ResolvedRoot> = Vec::with_capacity(roots.len());
    for candidate in roots {
        let covered = kept.iter().any(|existing| {
            candidate.path == existing.path || candidate.path.starts_with(&existing.path)
        });
        if !covered {
            kept.push(candidate);
        }
    }
    kept
}

/// Expands a leading `~` or `~/` using the current user's home directory.
pub fn expand_tilde(input: &str) -> PathBuf {
    expand_tilde_with_home(input, user_home_dir().as_deref())
}

pub fn expand_tilde_with_home(input: &str, home: Option<&Path>) -> PathBuf {
    if input == "~" {
        if let Some(h) = home {
            return h.to_path_buf();
        }
    } else if let Some(rest) = input
        .strip_prefix("~/")
        .or_else(|| input.strip_prefix("~\\"))
    {
        if let Some(h) = home {
            return h.join(rest);
        }
    }
    PathBuf::from(input)
}

/// Replaces `$HOME` prefix with `~` so saved `config.toml` remains portable across machines.
pub fn shorten_home_path(path: &Path) -> String {
    shorten_home_path_with_home(path, user_home_dir().as_deref())
}

pub fn shorten_home_path_with_home(path: &Path, home: Option<&Path>) -> String {
    if let Some(h) = home {
        if let Ok(rel) = path.strip_prefix(h) {
            if rel.as_os_str().is_empty() {
                return "~".to_string();
            }
            return format!("~/{}", rel.display());
        }
    }
    path.display().to_string()
}

fn user_home_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf())
}

fn canonicalize_or_normalize(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| lexical_normalize(path))
}

fn lexical_normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !matches!(
                    out.components().next_back(),
                    Some(Component::RootDir | Component::Prefix(_))
                ) {
                    out.push(comp.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Resolves the path to `config.toml` according to SDD-01 priority rules.
pub fn resolve_config_path() -> PathBuf {
    resolve_config_path_with_env(
        std::env::var_os(ENV_CONFIG_PATH).map(PathBuf::from),
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
    )
}

pub fn resolve_config_path_with_env(
    env_override: Option<PathBuf>,
    xdg_config_home: Option<PathBuf>,
) -> PathBuf {
    if let Some(override_path) = env_override {
        if !override_path.as_os_str().is_empty() {
            let s = override_path.to_string_lossy();
            return expand_tilde(&s);
        }
    }

    #[cfg(target_os = "linux")]
    {
        if let Some(xdg) = xdg_config_home {
            if !xdg.as_os_str().is_empty() {
                return xdg.join("gitvein").join("config.toml");
            }
        }
        if let Some(home) = user_home_dir() {
            return home.join(".config").join("gitvein").join("config.toml");
        }
    }

    #[cfg(not(target_os = "linux"))]
    let _ = xdg_config_home;

    if let Some(proj) = ProjectDirs::from("", "", "gitvein") {
        return proj.config_dir().join("config.toml");
    }

    PathBuf::from("config.toml")
}

/// Resolves the path to volatile session state `state.json`.
pub fn resolve_state_path() -> PathBuf {
    resolve_state_path_with_env(std::env::var_os("XDG_STATE_HOME").map(PathBuf::from))
}

pub fn resolve_state_path_with_env(xdg_state_home: Option<PathBuf>) -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        if let Some(xdg) = xdg_state_home {
            if !xdg.as_os_str().is_empty() {
                return xdg.join("gitvein").join("state.json");
            }
        }
        if let Some(home) = user_home_dir() {
            return home
                .join(".local")
                .join("state")
                .join("gitvein")
                .join("state.json");
        }
    }

    #[cfg(not(target_os = "linux"))]
    let _ = xdg_state_home;

    if let Some(proj) = ProjectDirs::from("", "", "gitvein") {
        if let Some(state_dir) = proj.state_dir() {
            return state_dir.join("state.json");
        }
        return proj.data_local_dir().join("state.json");
    }

    PathBuf::from("state.json")
}

/// Loads `config.toml` from `path`. If it does not exist, generates a clean default
/// `config.toml` (without touching any business repositories) and returns it.
pub fn load_or_init_config(path: &Path) -> Result<AppConfig, ConfigError> {
    if !path.exists() {
        let default_cfg = AppConfig::default();
        let rendered = render_default_config_toml(&default_cfg)?;
        write_file_atomic_preserving_symlink(path, rendered.as_bytes())?;
        return Ok(default_cfg);
    }
    load_config(path)
}

pub fn load_config(path: &Path) -> Result<AppConfig, ConfigError> {
    let raw = fs::read_to_string(path).map_err(|source| ConfigError::ReadFile {
        path: path.to_path_buf(),
        source,
    })?;
    let cfg: AppConfig = toml::from_str(&raw).map_err(|source| ConfigError::ParseToml {
        path: path.to_path_buf(),
        source: Box::new(source),
    })?;
    Ok(cfg)
}

pub fn save_config(path: &Path, config: &AppConfig) -> Result<(), ConfigError> {
    let persistable = config.without_ephemeral_workspaces();
    let serialized = toml::to_string_pretty(&persistable)?;
    write_file_atomic_preserving_symlink(path, serialized.as_bytes())
}

fn render_default_config_toml(config: &AppConfig) -> Result<String, ConfigError> {
    let body = toml::to_string_pretty(config)?;
    Ok(format!(
        "# GitVein configuration (supports symlinking to e.g. ~/Share/lib/gitvein/config.toml)\n\
         # Example workspace entries:\n\
         #\n\
         # [[workspaces]]\n\
         # id = \"my-ws\"\n\
         # name = \"My Workspace\"\n\
         # roots = [\"~/projects/my-ws\"]\n\
         # exclude_dirs = [\"dev-data\", \"logs\"]\n\
         #\n\
         # [[workspaces]]\n\
         # id = \"code-ws\"\n\
         # name = \"Code Workspace\"\n\
         # code_workspace = \"~/projects/app.code-workspace\"\n\n\
         {body}"
    ))
}

/* ---------- Volatile session state (`state.json`) ---------- */

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowBoundsState {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PersistedTab {
    GitGraph { repo_id: String },
    Document { path: PathBuf },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct WorkspaceSessionState {
    pub last_repo_id: Option<String>,
    pub split_open: bool,
    pub active_pane: String,
    pub left_tabs: Vec<PersistedTab>,
    pub left_active_tab: Option<usize>,
    pub right_tabs: Vec<PersistedTab>,
    pub right_active_tab: Option<usize>,
    #[serde(default)]
    pub dock_layout: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSessionState {
    pub version: u32,
    pub window_bounds: Option<WindowBoundsState>,
    pub active_workspace_id: Option<String>,
    pub sidebar_open: bool,
    pub sidebar_width: Option<f32>,
    pub sidebar_workspaces_height: Option<f32>,
    pub sidebar_workspaces_width: Option<f32>,
    pub sidebar_workspaces_collapsed: bool,
    pub sidebar_files_collapsed: bool,
    pub workspace_states: BTreeMap<String, WorkspaceSessionState>,
}

impl Default for AppSessionState {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            window_bounds: None,
            active_workspace_id: None,
            sidebar_open: true,
            sidebar_width: None,
            sidebar_workspaces_height: None,
            sidebar_workspaces_width: None,
            sidebar_workspaces_collapsed: false,
            sidebar_files_collapsed: false,
            workspace_states: BTreeMap::new(),
        }
    }
}

pub fn load_session_state(path: &Path) -> Result<AppSessionState, ConfigError> {
    if !path.exists() {
        return Ok(AppSessionState::default());
    }
    let raw = fs::read_to_string(path).map_err(|source| ConfigError::ReadFile {
        path: path.to_path_buf(),
        source,
    })?;
    let state: AppSessionState =
        serde_json::from_str(&raw).map_err(|source| ConfigError::ParseJson {
            path: path.to_path_buf(),
            source,
        })?;
    Ok(state)
}

pub fn save_session_state(path: &Path, state: &AppSessionState) -> Result<(), ConfigError> {
    let serialized = serde_json::to_string_pretty(state)?;
    write_file_atomic_preserving_symlink(path, serialized.as_bytes())
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
const MAX_SYMLINK_HOPS: usize = 40;

#[derive(Debug, Clone)]
enum OwnedPathComponent {
    Prefix(std::ffi::OsString),
    RootDir,
    CurDir,
    ParentDir,
    Normal(std::ffi::OsString),
}

fn push_components_front(queue: &mut std::collections::VecDeque<OwnedPathComponent>, path: &Path) {
    let mut parts = Vec::new();
    for comp in path.components() {
        let owned = match comp {
            std::path::Component::Prefix(p) => {
                OwnedPathComponent::Prefix(p.as_os_str().to_os_string())
            }
            std::path::Component::RootDir => OwnedPathComponent::RootDir,
            std::path::Component::CurDir => OwnedPathComponent::CurDir,
            std::path::Component::ParentDir => OwnedPathComponent::ParentDir,
            std::path::Component::Normal(s) => OwnedPathComponent::Normal(s.to_os_string()),
        };
        parts.push(owned);
    }
    for part in parts.into_iter().rev() {
        queue.push_front(part);
    }
}

/// Resolves the final write destination for `path` using left-to-right POSIX-style
/// component symlink resolution so symlinks are never clobbered.
///
/// Handles regular symlinks, chained symlinks, relative dangling symlinks (including
/// paths crossing symlinked directories followed by `..` and dangling parent directory
/// symlinks), and rejects symlink cycles.
fn resolve_atomic_write_target(path: &Path) -> Result<PathBuf, ConfigError> {
    let anchored = if path.is_absolute() {
        path.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path)
    } else {
        path.to_path_buf()
    };

    let mut queue = std::collections::VecDeque::new();
    push_components_front(&mut queue, &anchored);

    let mut resolved = PathBuf::new();
    let mut hops = 0usize;

    while let Some(comp) = queue.pop_front() {
        match comp {
            OwnedPathComponent::Prefix(prefix) => {
                resolved = PathBuf::from(prefix);
            }
            OwnedPathComponent::RootDir => {
                let prefix = match resolved.components().next() {
                    Some(std::path::Component::Prefix(p)) => Some(p.as_os_str().to_os_string()),
                    _ => None,
                };
                resolved = prefix.map(PathBuf::from).unwrap_or_default();
                resolved.push(std::path::MAIN_SEPARATOR_STR);
            }
            OwnedPathComponent::CurDir => {}
            OwnedPathComponent::ParentDir => {
                if matches!(
                    resolved.components().next_back(),
                    Some(std::path::Component::Normal(_))
                ) {
                    resolved.pop();
                } else if !matches!(
                    resolved.components().next_back(),
                    Some(std::path::Component::RootDir | std::path::Component::Prefix(_))
                ) {
                    resolved.push("..");
                }
            }
            OwnedPathComponent::Normal(name) => {
                resolved.push(&name);
                match fs::symlink_metadata(&resolved) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        hops += 1;
                        if hops > MAX_SYMLINK_HOPS {
                            return Err(ConfigError::WriteFile {
                                path: path.to_path_buf(),
                                source: std::io::Error::new(
                                    std::io::ErrorKind::InvalidInput,
                                    "too many levels of symbolic links",
                                ),
                            });
                        }
                        let link_target =
                            fs::read_link(&resolved).map_err(|source| ConfigError::WriteFile {
                                path: resolved.clone(),
                                source,
                            })?;
                        resolved.pop();
                        push_components_front(&mut queue, &link_target);
                    }
                    Ok(_) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(source) => {
                        return Err(ConfigError::WriteFile {
                            path: resolved,
                            source,
                        });
                    }
                }
            }
        }
    }

    Ok(resolved)
}

/// Atomically writes `bytes` to `path` via a sibling temporary file + `fs::rename`.
///
/// - If `path` is a symlink (including chained or dangling symlinks), resolves the
///   symlink target first so the symlink itself is never replaced.
/// - Preserves existing target Unix permissions (such as `0o755` scripts or `0o600`
///   private files) without exposing private data under a looser umask.
pub fn write_file_atomic_preserving_symlink(path: &Path, bytes: &[u8]) -> Result<(), ConfigError> {
    let target = resolve_atomic_write_target(path)?;
    let existing_permissions = fs::metadata(&target).ok().map(|m| m.permissions());

    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|source| ConfigError::WriteFile {
                path: target.clone(),
                source,
            })?;
        }
    }

    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "gitvein".to_string());
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let suffix = format!(".tmp.{}.{seq}", std::process::id());
    let max_prefix = 240usize.saturating_sub(suffix.len() + 1);
    let safe_name = if file_name.len() <= max_prefix {
        file_name
    } else {
        let mut end = max_prefix;
        while end > 0 && !file_name.is_char_boundary(end) {
            end -= 1;
        }
        file_name[..end].to_string()
    };
    let tmp_path = parent.join(format!(".{safe_name}{suffix}"));

    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};

        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        if existing_permissions.is_some() {
            // Create private before writing so 0o600 files are never transiently world-readable.
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&tmp_path)
            .map_err(|source| ConfigError::WriteFile {
                path: tmp_path.clone(),
                source,
            })?;
        if let Err(source) = file.write_all(bytes).and_then(|()| file.flush()) {
            drop(file);
            let _ = fs::remove_file(&tmp_path);
            return Err(ConfigError::WriteFile {
                path: tmp_path,
                source,
            });
        }
        if let Some(perms) = existing_permissions {
            if let Err(err) = file.set_permissions(perms.clone()) {
                let fallback = fs::Permissions::from_mode(perms.mode() & 0o777);
                if file.set_permissions(fallback).is_err() {
                    drop(file);
                    let _ = fs::remove_file(&tmp_path);
                    return Err(ConfigError::WriteFile {
                        path: tmp_path,
                        source: err,
                    });
                }
            }
        }
    }

    #[cfg(not(unix))]
    {
        fs::write(&tmp_path, bytes).map_err(|source| ConfigError::WriteFile {
            path: tmp_path.clone(),
            source,
        })?;
        if let Some(perms) = existing_permissions {
            let _ = fs::set_permissions(&tmp_path, perms);
        }
    }

    if let Err(source) = fs::rename(&tmp_path, &target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(ConfigError::WriteFile {
            path: target,
            source,
        });
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn config_toml_roundtrip_and_tilde_expansion() {
        let dir = tempdir().unwrap();
        let home = dir.path().join("home");
        fs::create_dir_all(&home).unwrap();

        assert_eq!(
            expand_tilde_with_home("~/Share/lib", Some(&home)),
            home.join("Share/lib")
        );
        assert_eq!(expand_tilde_with_home("~", Some(&home)), home);
        assert_eq!(
            expand_tilde_with_home("/abs/path", Some(&home)),
            PathBuf::from("/abs/path")
        );
        assert_eq!(
            shorten_home_path_with_home(&home.join("Share/lib"), Some(&home)),
            "~/Share/lib"
        );
        assert_eq!(shorten_home_path_with_home(&home, Some(&home)), "~");

        let override_path = dir.path().join("custom/config.toml");
        assert_eq!(ENV_CONFIG_PATH, "GITVEIN_CONFIG_PATH");
        assert_eq!(
            resolve_config_path_with_env(Some(override_path.clone()), None),
            override_path
        );

        #[cfg(target_os = "linux")]
        {
            let xdg_cfg = dir.path().join("xdg-config");
            assert_eq!(
                resolve_config_path_with_env(None, Some(xdg_cfg.clone())),
                xdg_cfg.join("gitvein").join("config.toml")
            );
            let xdg_state = dir.path().join("xdg-state");
            assert_eq!(
                resolve_state_path_with_env(Some(xdg_state.clone())),
                xdg_state.join("gitvein").join("state.json")
            );
        }

        // Missing file initializes cleanly with defaults
        let init_cfg = load_or_init_config(&override_path).unwrap();
        let raw_init = fs::read_to_string(&override_path).unwrap();
        assert!(raw_init.contains("# GitVein configuration"));
        assert_eq!(init_cfg.version, CONFIG_VERSION);
        assert_eq!(init_cfg.discovery.max_depth, 4);
        assert!(init_cfg
            .discovery
            .exclude_dirs
            .contains(&"node_modules".to_string()));
        assert!(override_path.exists());

        // Roundtrip with workspaces
        let mut cfg = init_cfg;
        cfg.workspaces.push(WorkspaceConfig {
            id: "fusion".into(),
            name: "Fusion".into(),
            short_label: None,
            roots: vec!["~/Share/repo/e-commerce/fusion".into()],
            code_workspace: None,
            max_depth: Some(5),
            exclude_dirs: vec!["dev-data".into(), "logs".into()],
            ephemeral: false,
        });
        save_config(&override_path, &cfg).unwrap();
        let reloaded = load_config(&override_path).unwrap();
        assert_eq!(reloaded, cfg);
        assert_eq!(reloaded.workspaces[0].effective_short_label(), "Fu");

        // Atomic state.json save and load
        let state_path = dir.path().join("state/state.json");
        let mut state = AppSessionState {
            active_workspace_id: Some("fusion".into()),
            window_bounds: Some(WindowBoundsState {
                x: 100.0,
                y: 80.0,
                width: 1440.0,
                height: 900.0,
                maximized: false,
            }),
            ..Default::default()
        };
        state.workspace_states.insert(
            "fusion".into(),
            WorkspaceSessionState {
                last_repo_id: Some("repo-1".into()),
                split_open: true,
                active_pane: "left".into(),
                left_tabs: vec![PersistedTab::GitGraph {
                    repo_id: "repo-1".into(),
                }],
                left_active_tab: Some(0),
                right_tabs: vec![PersistedTab::Document {
                    path: PathBuf::from("/tmp/readme.md"),
                }],
                right_active_tab: Some(0),
                dock_layout: Some(serde_json::json!({"version": 1, "center": "tabs"})),
            },
        );
        save_session_state(&state_path, &state).unwrap();
        let loaded_state = load_session_state(&state_path).unwrap();
        assert_eq!(loaded_state, state);

        // Legacy state.json without `dock_layout` deserializes cleanly with `dock_layout: None`.
        let legacy_json = r#"{"last_repo_id":"repo-1","split_open":false}"#;
        let legacy_ws: WorkspaceSessionState = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(legacy_ws.dock_layout, None);
    }

    #[test]
    fn code_workspace_jsonc_parsing() {
        let dir = tempdir().unwrap();
        let ws_dir = dir.path().join("ginko-workspace");
        fs::create_dir_all(ws_dir.join("ginko")).unwrap();
        fs::create_dir_all(ws_dir.join("ginko-plugins")).unwrap();
        let external_dir = dir.path().join("shared-notes");
        fs::create_dir_all(&external_dir).unwrap();

        let cw_file = ws_dir.join("ginko.code-workspace");
        fs::write(
            &cw_file,
            r#"{
                // VS Code workspace with comments & trailing commas
                "folders": [
                    { "path": ".", "name": "Root" },
                    { "path": "ginko" },
                    { "path": "ginko-plugins", },
                    { "path": "../shared-notes", "name": "Notes" },
                ],
                "settings": { "editor.tabSize": 2, },
            }"#,
        )
        .unwrap();

        let roots = parse_code_workspace(&cw_file).unwrap();
        // "." covers both "ginko" and "ginko-plugins", so only ws_dir and shared-notes remain
        assert_eq!(roots.len(), 2);
        let paths: Vec<PathBuf> = roots.iter().map(|r| r.path.clone()).collect();
        assert!(paths.contains(&fs::canonicalize(&ws_dir).unwrap()));
        assert!(paths.contains(&fs::canonicalize(&external_dir).unwrap()));
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_preserves_symlink() {
        use std::os::unix::fs::symlink;

        let dir = tempdir().unwrap();
        let target = dir.path().join("lib/config.toml");
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, "version = 1\n").unwrap();

        let link = dir.path().join("xdg/config.toml");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(&target, &link).unwrap();

        write_file_atomic_preserving_symlink(&link, b"version = 1\n# updated\n").unwrap();
        assert!(fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            fs::read_to_string(&target).unwrap(),
            "version = 1\n# updated\n"
        );
    }

    #[test]
    fn backward_compatible_ui_config_and_sanitize() {
        let legacy_toml = r#"
version = 1

[ui]
theme = "light"
font_size = 42.0
sidebar_width = 50.0
font_family = "   "
"#;
        let mut cfg: AppConfig = toml::from_str(legacy_toml).unwrap();
        assert_eq!(cfg.ui.theme, ThemeMode::Light);
        assert_eq!(cfg.ui.theme_preset, ThemePreset::Gitvein);
        assert_eq!(cfg.ui.locale, Locale::ZhCn);
        assert_eq!(cfg.ui.ui_scale, DEFAULT_UI_SCALE);
        assert_eq!(cfg.ui.density, UiDensity::Comfortable);
        assert_eq!(cfg.ui.ui_font_family, None);
        assert_eq!(cfg.ui.workspace_panel_pos, WorkspacePanelPos::Right);

        cfg.ui.ui_scale = 2.75;
        cfg.discovery.max_depth = 0;
        cfg.discovery.max_dirs = 10;
        cfg.git.watch_debounce_ms = 5;
        cfg.sanitize();

        assert_eq!(cfg.ui.ui_scale, MAX_UI_SCALE);
        assert_eq!(cfg.ui.font_size, 24.0);
        assert_eq!(cfg.ui.sidebar_width, 180.0);
        assert_eq!(cfg.ui.font_family, None);
        assert_eq!(cfg.discovery.max_depth, 1);
        assert_eq!(cfg.discovery.max_dirs, 100);
        assert_eq!(cfg.git.watch_debounce_ms, 50);

        cfg.ui.ui_scale = f32::NAN;
        cfg.sanitize();
        assert_eq!(cfg.ui.ui_scale, DEFAULT_UI_SCALE);

        cfg.ui.ui_scale = 0.4;
        cfg.sanitize();
        assert_eq!(cfg.ui.ui_scale, MIN_UI_SCALE);

        let mut existing = HashSet::new();
        let id1 = WorkspaceConfig::unique_id("My Repo!", &existing);
        assert_eq!(id1, "my-repo");
        existing.insert(id1);
        let id2 = WorkspaceConfig::unique_id("My Repo!", &existing);
        assert_eq!(id2, "my-repo-2");
        let id3 = WorkspaceConfig::unique_id("中文工作区", &existing);
        assert_eq!(id3, "workspace");

        cfg.workspaces.push(WorkspaceConfig {
            id: "ws1".into(),
            name: "WS1".into(),
            short_label: None,
            roots: vec!["/tmp".into()],
            code_workspace: None,
            max_depth: None,
            exclude_dirs: Vec::new(),
            ephemeral: false,
        });
        cfg.ui.theme_preset = ThemePreset::TokyoNight;
        cfg.reset_preferences_keep_workspaces();
        assert_eq!(cfg.ui.theme_preset, ThemePreset::Gitvein);
        assert_eq!(cfg.workspaces.len(), 1);
    }

    #[test]
    fn save_config_strips_ephemeral_workspaces() {
        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("config.toml");

        let mut cfg = AppConfig::default();
        cfg.workspaces.push(WorkspaceConfig {
            id: "cli-temp".into(),
            name: "CLI Temp".into(),
            short_label: None,
            roots: vec!["/tmp/cli-temp".into()],
            code_workspace: None,
            max_depth: None,
            exclude_dirs: Vec::new(),
            ephemeral: true,
        });
        cfg.workspaces.push(WorkspaceConfig {
            id: "saved-ws".into(),
            name: "Saved WS".into(),
            short_label: None,
            roots: vec!["/tmp/saved-ws".into()],
            code_workspace: None,
            max_depth: None,
            exclude_dirs: Vec::new(),
            ephemeral: false,
        });

        cfg.sanitize();
        assert_eq!(cfg.workspaces.len(), 2);

        save_config(&cfg_path, &cfg).unwrap();
        let raw = fs::read_to_string(&cfg_path).unwrap();
        assert!(!raw.contains("cli-temp"));
        assert!(!raw.contains("ephemeral"));
        assert!(raw.contains("saved-ws"));

        let reloaded = load_config(&cfg_path).unwrap();
        assert_eq!(reloaded.workspaces.len(), 1);
        assert_eq!(reloaded.workspaces[0].id, "saved-ws");
        assert!(!reloaded.workspaces[0].ephemeral);
    }

    #[test]
    fn workspace_panel_pos_parses_and_roundtrips() {
        let top: AppConfig = toml::from_str(
            r#"
version = 1
[ui]
workspace_panel_pos = "top"
"#,
        )
        .unwrap();
        assert_eq!(top.ui.workspace_panel_pos, WorkspacePanelPos::Top);

        let right: AppConfig = toml::from_str(
            r#"
version = 1
[ui]
workspace_panel_pos = "right"
"#,
        )
        .unwrap();
        assert_eq!(right.ui.workspace_panel_pos, WorkspacePanelPos::Right);

        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("ws-panel.toml");
        let mut cfg = top;
        cfg.ui.workspace_panel_pos = WorkspacePanelPos::Top;
        save_config(&cfg_path, &cfg).unwrap();
        let raw = fs::read_to_string(&cfg_path).unwrap();
        assert!(raw.contains("workspace_panel_pos = \"top\""));
        let reloaded = load_config(&cfg_path).unwrap();
        assert_eq!(reloaded.ui.workspace_panel_pos, WorkspacePanelPos::Top);
    }

    #[test]
    fn locale_defaults_to_zh_cn_and_roundtrips() {
        assert_eq!(Locale::ALL, [Locale::ZhCn, Locale::EnUs]);
        assert_eq!(Locale::ZhCn.display_name(), "简体中文");
        assert_eq!(Locale::EnUs.display_name(), "English");

        let legacy = "version = 1\n[ui]\ntheme = \"dark\"\n";
        let parsed: AppConfig = toml::from_str(legacy).unwrap();
        assert_eq!(parsed.ui.locale, Locale::ZhCn);

        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("locale-config.toml");
        let mut cfg = parsed;
        cfg.ui.locale = Locale::EnUs;
        save_config(&cfg_path, &cfg).unwrap();
        let raw = fs::read_to_string(&cfg_path).unwrap();
        assert!(raw.contains("locale = \"en_us\""));

        let reloaded = load_config(&cfg_path).unwrap();
        assert_eq!(reloaded.ui.locale, Locale::EnUs);
    }

    #[test]
    fn ui_density_display_names_are_locale_aware() {
        assert_eq!(UiDensity::Compact.display_name(), "Compact");
        assert_eq!(UiDensity::Comfortable.display_name(), "Comfortable");
        assert_eq!(UiDensity::Spacious.display_name(), "Spacious");

        assert_eq!(
            UiDensity::Compact.display_name_for_locale(Locale::ZhCn),
            "紧凑"
        );
        assert_eq!(
            UiDensity::Comfortable.display_name_for_locale(Locale::ZhCn),
            "默认"
        );
        assert_eq!(
            UiDensity::Spacious.display_name_for_locale(Locale::ZhCn),
            "宽松"
        );
        assert_eq!(
            UiDensity::Compact.display_name_for_locale(Locale::EnUs),
            "Compact"
        );
        assert_eq!(
            UiDensity::Comfortable.display_name_for_locale(Locale::EnUs),
            "Comfortable"
        );
        assert_eq!(
            UiDensity::Spacious.display_name_for_locale(Locale::EnUs),
            "Spacious"
        );
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_preserves_unix_permissions_and_dangling_symlinks() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let dir = tempdir().unwrap();

        // 1. Executable script (0o755) keeps its mode bit
        let script = dir.path().join("deploy.sh");
        fs::write(&script, "#!/bin/sh\necho old\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        write_file_atomic_preserving_symlink(&script, b"#!/bin/sh\necho new\n").unwrap();
        assert_eq!(
            fs::metadata(&script).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert_eq!(
            fs::read_to_string(&script).unwrap(),
            "#!/bin/sh\necho new\n"
        );

        // 2. Private file (0o600) keeps 0o600 mode bit
        let secret = dir.path().join("secret.env");
        fs::write(&secret, "TOKEN=old\n").unwrap();
        fs::set_permissions(&secret, fs::Permissions::from_mode(0o600)).unwrap();
        write_file_atomic_preserving_symlink(&secret, b"TOKEN=new\n").unwrap();
        assert_eq!(
            fs::metadata(&secret).unwrap().permissions().mode() & 0o777,
            0o600
        );

        // 3. Symlink to executable preserves both symlink and target 0o755 permissions
        let script_link = dir.path().join("bin/deploy-link.sh");
        fs::create_dir_all(script_link.parent().unwrap()).unwrap();
        symlink(&script, &script_link).unwrap();
        write_file_atomic_preserving_symlink(&script_link, b"#!/bin/sh\necho v3\n").unwrap();
        assert!(fs::symlink_metadata(&script_link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            fs::metadata(&script).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert_eq!(fs::read_to_string(&script).unwrap(), "#!/bin/sh\necho v3\n");

        // 4. Relative dangling symlink (even with missing parent directory) is preserved
        let xdg_dir = dir.path().join("xdg");
        fs::create_dir_all(&xdg_dir).unwrap();
        let dangling_link = xdg_dir.join("config.toml");
        symlink("../dotfiles/nested/config.toml", &dangling_link).unwrap();
        let expected_target = dir.path().join("dotfiles/nested/config.toml");
        assert!(!expected_target.exists());

        write_file_atomic_preserving_symlink(&dangling_link, b"version = 1\n").unwrap();
        assert!(
            fs::symlink_metadata(&dangling_link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "dangling symlink must not be overwritten with a regular file"
        );
        assert_eq!(
            fs::read_link(&dangling_link).unwrap(),
            PathBuf::from("../dotfiles/nested/config.toml")
        );
        assert_eq!(
            fs::read_to_string(&expected_target).unwrap(),
            "version = 1\n"
        );

        // 5. Chained dangling symlink preserves all symlinks in the chain
        let chain_target = dir.path().join("chain/final.txt");
        let chain_mid = dir.path().join("chain_mid.txt");
        let chain_top = dir.path().join("chain_top.txt");
        symlink(&chain_target, &chain_mid).unwrap();
        symlink(&chain_mid, &chain_top).unwrap();
        write_file_atomic_preserving_symlink(&chain_top, b"chained payload").unwrap();
        assert!(fs::symlink_metadata(&chain_top)
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(fs::symlink_metadata(&chain_mid)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            fs::read_to_string(&chain_target).unwrap(),
            "chained payload"
        );

        // 6. Symlink cycle returns an error and leaves symlinks intact
        let loop_a = dir.path().join("loop_a");
        let loop_b = dir.path().join("loop_b");
        symlink(&loop_b, &loop_a).unwrap();
        symlink(&loop_a, &loop_b).unwrap();
        assert!(write_file_atomic_preserving_symlink(&loop_a, b"nope").is_err());
        assert!(fs::symlink_metadata(&loop_a)
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(fs::symlink_metadata(&loop_b)
            .unwrap()
            .file_type()
            .is_symlink());

        // 7. Dangling symlink traversing a symlinked directory followed by `..` follows
        //    POSIX resolution (`dir_link/..` resolves to the symlink target's parent, not lexically).
        let other_deep = dir.path().join("other/deep");
        fs::create_dir_all(&other_deep).unwrap();
        let entry_dir = dir.path().join("entry");
        fs::create_dir_all(&entry_dir).unwrap();
        symlink(&other_deep, entry_dir.join("dir_link")).unwrap();
        let dotdot_dangling = entry_dir.join("via_dir_link.txt");
        symlink("dir_link/../sibling_target.txt", &dotdot_dangling).unwrap();
        write_file_atomic_preserving_symlink(&dotdot_dangling, b"posix-exact").unwrap();
        assert!(fs::symlink_metadata(&dotdot_dangling)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            fs::read_to_string(dir.path().join("other/sibling_target.txt")).unwrap(),
            "posix-exact"
        );
        assert_eq!(fs::read_to_string(&dotdot_dangling).unwrap(), "posix-exact");

        // 8. Dangling parent directory symlink creates the symlink's target directory instead of failing.
        let dangling_parent = dir.path().join("missing_parent_link");
        let missing_real_dir = dir.path().join("real_missing_dir");
        symlink(&missing_real_dir, &dangling_parent).unwrap();
        write_file_atomic_preserving_symlink(&dangling_parent.join("app.conf"), b"ok=1").unwrap();
        assert!(fs::symlink_metadata(&dangling_parent)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            fs::read_to_string(missing_real_dir.join("app.conf")).unwrap(),
            "ok=1"
        );

        // 9. Dangling symlink targeting a read-only directory fails cleanly without clobbering the symlink.
        let ro_dir = dir.path().join("readonly_dir");
        fs::create_dir_all(&ro_dir).unwrap();
        fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o555)).unwrap();
        let ro_link = dir.path().join("ro_dangling.txt");
        symlink(ro_dir.join("blocked.txt"), &ro_link).unwrap();
        let ro_res = write_file_atomic_preserving_symlink(&ro_link, b"blocked");
        // Restore write permission before assertions so tempdir cleanup always succeeds.
        fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o755)).unwrap();
        // Skip permission assertion only when running as uid 0 (root bypasses DAC mode 0555).
        if ro_res.is_err() {
            assert!(fs::symlink_metadata(&ro_link)
                .unwrap()
                .file_type()
                .is_symlink());
            assert!(!ro_dir.join("blocked.txt").exists());
        }

        // 10. Long filename near NAME_MAX (245 bytes) writes cleanly without ENAMETOOLONG.
        let long_name = format!("{}.txt", "a".repeat(241));
        let long_file = dir.path().join(&long_name);
        write_file_atomic_preserving_symlink(&long_file, b"long-ok").unwrap();
        assert_eq!(fs::read_to_string(&long_file).unwrap(), "long-ok");
    }
}
