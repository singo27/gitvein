//! GitVein desktop application entrypoint.

use gpui::{
    AppContext as _, Bounds, KeyBinding, Menu, MenuItem, TitlebarOptions, WindowBounds,
    WindowDecorations, WindowOptions, actions, point, px, size,
};
use gpui_component::Root;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;
use gitvein_config::{
    WorkspaceConfig, load_or_init_config, load_session_state, resolve_config_path,
    resolve_state_path,
};
use gitvein_ui::WorkbenchWindow;

actions!(gitvein_app, [Quit]);

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let config_path = resolve_config_path();
    let state_path = resolve_state_path();

    let mut config = match load_or_init_config(&config_path) {
        Ok(cfg) => cfg,
        Err(err) => {
            warn!("failed to load config at {}: {err}; falling back to default", config_path.display());
            gitvein_config::AppConfig::default()
        }
    };

    let mut session_state = match load_session_state(&state_path) {
        Ok(st) => st,
        Err(err) => {
            warn!("failed to load state.json at {}: {err}; starting fresh", state_path.display());
            gitvein_config::AppSessionState::default()
        }
    };

    // Optional CLI argument: `gitvein <dir-or-.code-workspace>` opens that path immediately
    if let Some(arg) = std::env::args().nth(1).filter(|a| !a.starts_with("-psn_")) {
        let p = gitvein_config::expand_tilde(&arg);
        let abs = std::fs::canonicalize(&p).unwrap_or(p);
        let is_code_ws = abs
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e == "code-workspace");

        let matched_existing = config.workspaces.iter().find_map(|ws| {
            if is_code_ws {
                ws.code_workspace.as_deref().and_then(|cw| {
                    let cwp = gitvein_config::expand_tilde(cw);
                    let canon = std::fs::canonicalize(&cwp).unwrap_or(cwp);
                    (canon == abs).then(|| ws.id.clone())
                })
            } else {
                ws.roots.iter().find_map(|r| {
                    let rp = gitvein_config::expand_tilde(r);
                    let canon = std::fs::canonicalize(&rp).unwrap_or(rp);
                    (canon == abs).then(|| ws.id.clone())
                })
            }
        });

        let target_ws_id = if let Some(existing_id) = matched_existing {
            existing_id
        } else {
            let name = abs
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Workspace".to_string());
            let mut id = format!("cli-{}", name.to_lowercase().replace(' ', "-"));
            if config.workspaces.iter().any(|w| w.id == id) {
                let path_hash = gitvein_workspace::RepoId::from_canonical_path(&abs);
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
                        vec![abs.to_string_lossy().into_owned()]
                    },
                    code_workspace: if is_code_ws {
                        Some(abs.to_string_lossy().into_owned())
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

        // Ensure CLI argument takes precedence over the last saved active workspace in state.json
        session_state.active_workspace_id = Some(target_ws_id);
    }

    info!(
        config = %config_path.display(),
        state = %state_path.display(),
        workspaces = config.workspaces.len(),
        "starting GitVein"
    );

    let app = gpui_platform::application();
    app.run(move |cx| {
        gpui_component::init(cx);
        gitvein_ui::init(cx);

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
                traffic_light_position: cfg!(target_os = "macos")
                    .then(|| point(px(12.0), px(9.0))),
            }),
            window_decorations: Some(WindowDecorations::Client),
            app_id: Some("gitvein".to_string()),
            ..Default::default()
        };

        let cfg_path = config_path.clone();
        let st_path = state_path.clone();
        let cfg = config.clone();
        let st = session_state.clone();

        cx.spawn(async move |cx| {
            let handle = cx.open_window(options, |window, cx| {
                let workbench =
                    cx.new(|cx| WorkbenchWindow::new(cfg_path, st_path, cfg, st, window, cx));
                let wb_for_close = workbench.clone();
                window.on_window_should_close(cx, move |window, cx| {
                    gitvein_ui::workbench::save_on_close(&wb_for_close, window, cx);
                    true
                });
                cx.new(|cx| Root::new(workbench, window, cx))
            })
            .await;
            if let Err(err) = handle {
                tracing::error!("failed to open main window: {err}");
            }
        })
        .detach();
    });
}
