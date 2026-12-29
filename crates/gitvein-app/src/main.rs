//! GitVein desktop application entrypoint.

mod ipc;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gitvein_config::{
    load_or_init_config, load_session_state, resolve_config_path, resolve_state_path, AppConfig,
    AppSessionState, WorkspaceConfig,
};
use gitvein_ui::WorkbenchWindow;
use gpui::{
    actions, point, px, size, AppContext as _, Bounds, KeyBinding, Menu, MenuItem, TitlebarOptions,
    WeakEntity, WindowBounds, WindowDecorations, WindowOptions,
};
use gpui_component::Root;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

actions!(gitvein_app, [Quit]);

/// Parsed CLI options for launching GitVein.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct CliArgs {
    /// Force launching a fresh window even if another GitVein instance is already running.
    pub new_window: bool,
    /// Positional target paths (workspace directories, `.code-workspace` files, or files).
    pub paths: Vec<PathBuf>,
}

/// Top-level CLI dispatch action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CliAction {
    Run(CliArgs),
    PrintHelp,
    PrintVersion,
}

/// CLI argument parsing error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CliParseError {
    UnknownFlag(String),
}

impl fmt::Display for CliParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownFlag(flag) => write!(f, "unknown option: {flag}"),
        }
    }
}

impl std::error::Error for CliParseError {}

/// Parses CLI arguments (excluding `argv[0]`).
pub(crate) fn parse_cli_args<I, S>(args: I) -> Result<CliAction, CliParseError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut parsed = CliArgs::default();
    let mut positional_only = false;

    for raw in args {
        let arg = raw.as_ref();
        if !positional_only {
            // macOS LaunchServices appends `-psn_*` when launched from Finder/Dock.
            if arg.starts_with("-psn_") {
                continue;
            }
            match arg {
                "-h" | "--help" => return Ok(CliAction::PrintHelp),
                "-V" | "--version" => return Ok(CliAction::PrintVersion),
                "-n" | "--new-window" => {
                    parsed.new_window = true;
                    continue;
                }
                "--" => {
                    positional_only = true;
                    continue;
                }
                _ if arg.starts_with('-') && arg.len() > 1 => {
                    return Err(CliParseError::UnknownFlag(arg.to_string()));
                }
                _ => {}
            }
        }

        if !arg.is_empty() {
            parsed.paths.push(PathBuf::from(arg));
        }
    }

    Ok(CliAction::Run(parsed))
}

fn help_text() -> String {
    format!(
        concat!(
            "GitVein {} — Fast, read-only multi-repo Git & workspace viewer\n",
            "\n",
            "USAGE:\n",
            "    gitvein [OPTIONS] [PATHS]...\n",
            "\n",
            "ARGS:\n",
            "    [PATHS]...    Workspace directory, .code-workspace file, or file path(s) to open\n",
            "\n",
            "OPTIONS:\n",
            "    -n, --new-window    Launch a fresh instance instead of reusing an existing window\n",
            "    -h, --help          Print help information\n",
            "    -V, --version       Print version information"
        ),
        env!("CARGO_PKG_VERSION")
    )
}

fn version_text() -> String {
    format!("gitvein {}", env!("CARGO_PKG_VERSION"))
}

/// Expands `~`, absolutizes relative paths against the current working directory,
/// and canonicalizes existing paths so forwarded IPC requests stay cwd-independent.
fn resolve_cli_paths(raw_paths: &[PathBuf]) -> Vec<PathBuf> {
    let cwd = std::env::current_dir().ok();
    raw_paths
        .iter()
        .map(|raw| {
            let expanded = gitvein_config::expand_tilde(&raw.to_string_lossy());
            let abs = if expanded.is_relative() {
                cwd.as_deref()
                    .map(|dir| dir.join(&expanded))
                    .unwrap_or(expanded)
            } else {
                expanded
            };
            std::fs::canonicalize(&abs).unwrap_or(abs)
        })
        .collect()
}

/// Maps cold-start CLI target path(s) onto an existing or ephemeral workspace so
/// the initial window opens directly in the requested workspace.
fn apply_cli_targets_to_startup(
    resolved_paths: &[PathBuf],
    config: &mut AppConfig,
    session_state: &mut AppSessionState,
) {
    let Some(first) = resolved_paths.first() else {
        return;
    };

    let is_code_ws = first
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("code-workspace"));

    let is_regular_file = !is_code_ws && first.is_file();
    let first_canon = std::fs::canonicalize(first).unwrap_or_else(|_| first.clone());

    let matched_existing = config.workspaces.iter().find_map(|ws| {
        if is_code_ws {
            ws.code_workspace.as_deref().and_then(|cw| {
                let cwp = gitvein_config::expand_tilde(cw);
                let canon = std::fs::canonicalize(&cwp).unwrap_or(cwp);
                (canon == first_canon).then(|| ws.id.clone())
            })
        } else {
            ws.roots.iter().find_map(|r| {
                let rp = gitvein_config::expand_tilde(r);
                let canon = std::fs::canonicalize(&rp).unwrap_or(rp);
                let matches = if is_regular_file {
                    first_canon.starts_with(&canon)
                } else {
                    canon == first_canon
                };
                matches.then(|| ws.id.clone())
            })
        }
    });

    let target_ws_id = if let Some(existing_id) = matched_existing {
        existing_id
    } else {
        let workspace_target: &Path = if is_regular_file {
            first.parent().unwrap_or(first.as_path())
        } else {
            first.as_path()
        };

        let name = workspace_target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Workspace".to_string());
        let mut id = format!("cli-{}", name.to_lowercase().replace(' ', "-"));
        if config.workspaces.iter().any(|w| w.id == id) {
            let path_hash = gitvein_workspace::RepoId::from_canonical_path(workspace_target);
            id = format!("{id}-{}", &path_hash.0[..path_hash.0.len().min(12)]);
        }

        config.workspaces.insert(
            0,
            WorkspaceConfig {
                id: id.clone(),
                name,
                short_label: None,
                roots: if is_code_ws {
                    Vec::new()
                } else {
                    vec![workspace_target.to_string_lossy().into_owned()]
                },
                code_workspace: if is_code_ws {
                    Some(workspace_target.to_string_lossy().into_owned())
                } else {
                    None
                },
                max_depth: None,
                exclude_dirs: Vec::new(),
                ephemeral: true,
            },
        );
        id
    };

    // Ensure CLI argument takes precedence over the last saved active workspace in state.json.
    session_state.active_workspace_id = Some(target_ws_id);
}

pub(crate) fn release_ipc_guard(slot: &Arc<Mutex<Option<ipc::IpcServerGuard>>>) {
    let guard = slot.lock().ok().and_then(|mut g| g.take());
    drop(guard);
}

/// Drops the shared `IpcServerGuard` immediately when the window/IPC task exits,
/// preventing the listener thread from lingering and replying `"primary instance is shutting down"`.
pub(crate) struct ReleaseIpcGuardOnDrop(pub(crate) Arc<Mutex<Option<ipc::IpcServerGuard>>>);

impl Drop for ReleaseIpcGuardOnDrop {
    fn drop(&mut self) {
        release_ipc_guard(&self.0);
    }
}

fn main() {
    let cli_args = match parse_cli_args(std::env::args().skip(1)) {
        Ok(CliAction::PrintHelp) => {
            println!("{}", help_text());
            return;
        }
        Ok(CliAction::PrintVersion) => {
            println!("{}", version_text());
            return;
        }
        Ok(CliAction::Run(args)) => args,
        Err(err) => {
            eprintln!("error: {err}\n\n{}", help_text());
            std::process::exit(2);
        }
    };

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let config_path = resolve_config_path();
    let state_path = resolve_state_path();
    let resolved_paths = resolve_cli_paths(&cli_args.paths);

    // Single-instance local IPC: unless `--new-window` / `-n` is set, try forwarding
    // target paths to an already-running primary instance before creating a new window.
    let (ipc_guard, ipc_rx) = if cli_args.new_window {
        info!("launching fresh GitVein window (--new-window)");
        (None, None)
    } else {
        let endpoint = ipc::IpcEndpoint::default_for_state_path(&state_path);
        let request = ipc::OpenRequest {
            paths: resolved_paths.clone(),
            focus: true,
        };
        match ipc::try_forward_or_start_server(&endpoint, &request, ipc::DEFAULT_IPC_TIMEOUT) {
            Ok(ipc::SingleInstanceOutcome::Forwarded) => {
                info!(
                    endpoint = %endpoint.path.display(),
                    paths = ?resolved_paths,
                    "forwarded CLI request to running GitVein instance; exiting"
                );
                return;
            }
            Ok(ipc::SingleInstanceOutcome::Primary { guard, rx }) => {
                info!(
                    endpoint = %endpoint.path.display(),
                    "bound local IPC server as primary GitVein instance"
                );
                (Some(guard), Some(rx))
            }
            Err(err) => {
                warn!(
                    endpoint = %endpoint.path.display(),
                    "local IPC unavailable ({err}); continuing without single-instance IPC"
                );
                (None, None)
            }
        }
    };

    let mut config = match load_or_init_config(&config_path) {
        Ok(cfg) => cfg,
        Err(err) => {
            warn!(
                "failed to load config at {}: {err}; falling back to default",
                config_path.display()
            );
            AppConfig::default()
        }
    };

    let mut session_state = match load_session_state(&state_path) {
        Ok(st) => st,
        Err(err) => {
            warn!(
                "failed to load state.json at {}: {err}; starting fresh",
                state_path.display()
            );
            AppSessionState::default()
        }
    };

    apply_cli_targets_to_startup(&resolved_paths, &mut config, &mut session_state);

    info!(
        config = %config_path.display(),
        state = %state_path.display(),
        workspaces = config.workspaces.len(),
        "starting GitVein"
    );

    let ipc_guard_slot = Arc::new(Mutex::new(ipc_guard));
    let ipc_guard_for_quit = Arc::clone(&ipc_guard_slot);
    let ipc_guard_for_window = Arc::clone(&ipc_guard_slot);
    let initial_targets = resolved_paths;

    let app = gpui_platform::application().with_assets(gpui_kit_assets::Assets);
    app.run(move |cx| {
        gpui_component::init(cx);
        gitvein_ui::init(cx);

        // Ensure the RAII IPC guard removes its socket/lockfile cleanly on GPUI shutdown.
        cx.on_app_quit(move |_cx| {
            release_ipc_guard(&ipc_guard_for_quit);
            async {}
        })
        .detach();

        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
        cx.set_menus(vec![
            Menu {
                name: "GitVein".into(),
                items: vec![
                    MenuItem::action("Settings…", gitvein_ui::OpenSettings),
                    MenuItem::separator(),
                    MenuItem::action("Quit GitVein", Quit),
                ],
                disabled: false,
            },
            Menu {
                name: "View".into(),
                items: vec![
                    MenuItem::action("Zoom In", gitvein_ui::ZoomIn),
                    MenuItem::action("Zoom Out", gitvein_ui::ZoomOut),
                    MenuItem::action("Actual Size", gitvein_ui::ResetZoom),
                ],
                disabled: false,
            },
        ]);
        cx.activate(true);

        let window_bounds = session_state
            .window_bounds
            .as_ref()
            .map(|b| {
                let bounds = Bounds::new(
                    point(px(b.x), px(b.y)),
                    size(px(b.width.max(720.0)), px(b.height.max(480.0))),
                );
                if b.maximized {
                    WindowBounds::Maximized(bounds)
                } else {
                    WindowBounds::Windowed(bounds)
                }
            })
            .unwrap_or_else(|| {
                WindowBounds::Windowed(Bounds::centered(None, size(px(1380.0), px(860.0)), cx))
            });

        let options = WindowOptions {
            window_bounds: Some(window_bounds),
            titlebar: Some(TitlebarOptions {
                title: Some("GitVein".into()),
                appears_transparent: true,
                traffic_light_position: cfg!(target_os = "macos").then(|| point(px(12.0), px(9.0))),
            }),
            window_decorations: Some(WindowDecorations::Client),
            app_id: Some("gitvein".to_string()),
            ..Default::default()
        };

        let cfg_path = config_path.clone();
        let st_path = state_path.clone();
        let cfg = config.clone();
        let st = session_state.clone();

        let ipc_guard_for_task = Arc::clone(&ipc_guard_for_window);
        let ipc_guard_for_close = Arc::clone(&ipc_guard_for_window);
        let ipc_guard_for_closed = Arc::clone(&ipc_guard_for_window);
        let ipc_guard_for_release = Arc::clone(&ipc_guard_for_window);

        cx.spawn(async move |cx| {
            let _ipc_release_guard = ReleaseIpcGuardOnDrop(ipc_guard_for_task);
            // Store a weak handle so the IPC receive loop never prevents `WorkbenchWindow`
            // from being released when the main window closes (including via `remove_window()`).
            let workbench_slot: Arc<Mutex<Option<WeakEntity<WorkbenchWindow>>>> =
                Arc::new(Mutex::new(None));
            let workbench_for_init = Arc::clone(&workbench_slot);
            let handle = cx
                .open_window(options, move |window, cx| {
                    let main_window_id = window.window_handle().window_id();
                    let workbench =
                        cx.new(|cx| WorkbenchWindow::new(cfg_path, st_path, cfg, st, window, cx));
                    if let Ok(mut slot) = workbench_for_init.lock() {
                        *slot = Some(workbench.downgrade());
                    }
                    let ipc_guard_closed = Arc::clone(&ipc_guard_for_closed);
                    cx.on_window_closed(move |_cx, closed_id| {
                        if closed_id == main_window_id {
                            release_ipc_guard(&ipc_guard_closed);
                        }
                    })
                    .detach();
                    let ipc_guard_rel = Arc::clone(&ipc_guard_for_release);
                    cx.observe_release(&workbench, move |_, _| {
                        release_ipc_guard(&ipc_guard_rel);
                    })
                    .detach();
                    let wb_for_close = workbench.downgrade();
                    let ipc_guard_close = Arc::clone(&ipc_guard_for_close);
                    window.on_window_should_close(cx, move |window, cx| {
                        let should_close = wb_for_close.upgrade().is_none_or(|wb| {
                            gitvein_ui::workbench::handle_window_should_close(&wb, window, cx)
                        });
                        if should_close {
                            release_ipc_guard(&ipc_guard_close);
                        }
                        should_close
                    });
                    cx.new(|cx| Root::new(workbench, window, cx))
                })
                .await;

            let window_handle = match handle {
                Ok(h) => h,
                Err(err) => {
                    tracing::error!("failed to open main window: {err}");
                    return;
                }
            };

            let Some(workbench_weak) = workbench_slot.lock().ok().and_then(|mut s| s.take()) else {
                return;
            };

            if initial_targets.iter().any(|p| p.is_file()) || initial_targets.len() > 1 {
                let _ = window_handle.update(cx, |_root, window, cx| {
                    if let Some(workbench) = workbench_weak.upgrade() {
                        workbench.update(cx, |wb, cx| {
                            wb.open_external_targets(initial_targets, window, cx);
                        });
                    }
                });
            }

            if let Some(rx) = ipc_rx {
                while let Ok(request) = rx.recv().await {
                    let Some(workbench) = workbench_weak.upgrade() else {
                        break;
                    };
                    let update_res = window_handle.update(cx, |_root, window, cx| {
                        if request.focus {
                            cx.activate(true);
                            window.activate_window();
                        }

                        if !request.paths.is_empty() {
                            let paths = request.paths.clone();
                            workbench.update(cx, |wb, cx| {
                                wb.open_external_targets(paths, window, cx);
                            });
                        }
                    });

                    if let Err(err) = update_res {
                        if request.focus {
                            cx.update(|cx| cx.activate(true));
                        }
                        warn!(
                            paths = ?request.paths,
                            "could not deliver IPC open request to main window: {err}"
                        );
                        break;
                    }
                }
            }
        })
        .detach();
    });

    // Fallback drop if `app.run` returns normally on platforms without `on_app_quit`.
    release_ipc_guard(&ipc_guard_slot);
}

#[cfg(test)]
mod tests {
    use gpui::AssetSource as _;
    use gpui_component::{IconName, IconNamed as _};

    #[test]
    fn bundled_assets_resolve_all_component_icons_used_by_gitvein() {
        let icons = [
            // Editor SearchPanel (Find / Replace)
            IconName::CaseSensitive,
            IconName::WholeWord,
            IconName::Replace,
            IconName::ChevronLeft,
            IconName::ChevronRight,
            IconName::Close,
            // Clearable Inputs, Dock TabBar / TabPanel, PopupMenu, Clipboard
            IconName::ChevronDown,
            IconName::Check,
            IconName::Maximize,
            IconName::Minimize,
            IconName::Ellipsis,
            IconName::Copy,
            IconName::ExternalLink,
        ];

        for icon in icons {
            let path = icon.path();
            let bytes = gpui_kit_assets::Assets
                .load(path.as_ref())
                .unwrap_or_else(|err| panic!("failed to load bundled icon `{path}`: {err}"))
                .unwrap_or_else(|| panic!("bundled icon `{path}` returned None"));
            assert!(
                !bytes.is_empty(),
                "bundled icon `{path}` must contain SVG bytes"
            );
            assert!(
                bytes.windows(4).any(|w| w == b"<svg"),
                "bundled icon `{path}` must be valid SVG markup"
            );
        }
    }
}
