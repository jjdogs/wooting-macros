#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

use std::time;

use anyhow::{Context, Error, Result};
use log::*;
use tauri::menu::{MenuBuilder, MenuItem, MenuItemBuilder, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, WindowEvent, Wry};
use tauri_plugin_log::fern::colors::{Color, ColoredLevelConfig};
use tauri_plugin_log::{Target, TargetKind};

use wooting_macro_backend::config::*;
use wooting_macro_backend::*;

/// Maximum size of the log file before it gets rotated.
const MAX_LOG_FILE_SIZE: u128 = 16 * 1024;

#[tauri::command]
/// Gets the application config from the current state and sends to frontend.
/// The state gets it from the config file at bootup.
async fn get_config(state: tauri::State<'_, MacroBackend>) -> Result<ApplicationConfig, ()> {
    Ok(state.config.read().await.clone())
}

#[tauri::command]
/// Saves the application config sent by the frontend.
async fn set_config(
    app: AppHandle,
    state: tauri::State<'_, MacroBackend>,
    config: ApplicationConfig,
) -> Result<(), String> {
    let auto_start = config.auto_start;
    state
        .set_config(config)
        .await
        .map_err(|err| err.to_string())?;

    // Apply the autostart option right away instead of only at the next launch.
    init_autostart(&app.package_info().name, auto_start).map_err(|err| err.to_string())
}

#[tauri::command]
/// Gets the macro data from current state and sends to frontend.
/// The state gets it from the config file at bootup.
async fn get_macros(state: tauri::State<'_, MacroBackend>) -> Result<MacroData, ()> {
    Ok(state.data.read().await.clone())
}

#[tauri::command]
/// Sets the configuration from frontend and updates the state for everything on backend.
async fn set_macros(
    state: tauri::State<'_, MacroBackend>,
    frontend_data: MacroData,
) -> Result<(), String> {
    state
        .set_macros(frontend_data)
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
async fn is_debug() -> Result<bool, String> {
    Ok(wooting_macro_backend::is_debug())
}

#[tauri::command]
/// Application version and operating system information for the settings screen.
async fn app_info() -> Result<AppInfo, String> {
    Ok(wooting_macro_backend::app_info())
}

#[tauri::command]
/// Allows the frontend to disable the macro execution scanning completely.
async fn control_grabbing(
    state: tauri::State<'_, MacroBackend>,
    frontend_bool: bool,
) -> Result<(), ()> {
    state.set_is_listening(frontend_bool);
    Ok(())
}

/// Enables or disables the automatic startup of Wootomation at system start.
fn init_autostart(app_name: &str, set_autolaunch: bool) -> Result<(), Error> {
    let current_exe = std::env::current_exe().context("current EXE not found")?;
    let exe_path = current_exe
        .to_str()
        .context("the executable path is not valid UTF-8")?;

    let auto_start = auto_launch::AutoLaunchBuilder::new()
        .set_app_name(app_name)
        .set_app_path(exe_path)
        .set_use_launch_agent(true)
        .build()
        .context("App name is empty, or unsupported OS is used.")?;

    if set_autolaunch {
        auto_start.enable()?;
    } else if let Err(e) = auto_start.disable() {
        match e {
            auto_launch::Error::Io(err) if err.kind() == std::io::ErrorKind::NotFound => {
                trace!("Autostart is already removed, finished checking.");
            }
            _ => return Err(e.into()),
        }
    }
    Ok(())
}

/// Tray menu entry that toggles the window, kept in state so its label can be updated.
struct TrayToggleItem(MenuItem<Wry>);

/// Shows or hides the main window and keeps the tray label in sync.
fn set_window_visible(app: &AppHandle, visible: bool) {
    let Some(window) = app.get_webview_window("main") else {
        error!("Couldn't find the main window");
        return;
    };

    let result = if visible {
        window
            .unminimize()
            .and_then(|_| window.show())
            .and_then(|_| window.set_focus())
    } else {
        window.hide()
    };
    if let Err(err) = result {
        error!("Couldn't change window visibility: {}", err);
    }

    if let Some(item) = app.try_state::<TrayToggleItem>() {
        let label = if visible { "Hide" } else { "Show" };
        if let Err(err) = item.0.set_text(label) {
            error!("Couldn't update the tray menu: {}", err);
        }
    }
}

fn setup_tray(app: &tauri::App) -> tauri::Result<()> {
    let hide_show = MenuItemBuilder::with_id("hide_show", "Hide").build(app)?;
    let quit = MenuItemBuilder::with_id("quit", "Quit").build(app)?;
    let menu = MenuBuilder::new(app)
        .item(&hide_show)
        .item(&PredefinedMenuItem::separator(app)?)
        .item(&quit)
        .build()?;

    app.manage(TrayToggleItem(hide_show));

    let mut tray = TrayIconBuilder::with_id("main-tray")
        .tooltip("Wootomation")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "hide_show" => {
                let visible = app
                    .get_webview_window("main")
                    .and_then(|window| window.is_visible().ok())
                    .unwrap_or(false);
                set_window_visible(app, !visible);
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                set_window_visible(tray.app_handle(), true);
            }
        });

    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// Works around WebKitGTK rendering problems that leave the window blank or crash it on some
/// Linux setups (Wayland, NVIDIA). Values the user has set themselves are left alone.
#[cfg(target_os = "linux")]
fn apply_linux_webview_workarounds() {
    let set_default = |key: &str, value: &str| {
        if std::env::var_os(key).is_none() {
            std::env::set_var(key, value);
        }
    };
    set_default("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    set_default("WEBKIT_DISABLE_COMPOSITING_MODE", "1");
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        // NVIDIA drivers crash with "explicit sync is used, but no acquire point is set".
        set_default("__NV_DISABLE_EXPLICIT_SYNC", "1");
    }
}

fn main() -> Result<(), Error> {
    // Environment variables must be set before any other threads are started.
    #[cfg(target_os = "linux")]
    apply_linux_webview_workarounds();

    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(10)
        .enable_all()
        .build()
        .context("unable to start the async runtime")?
        .block_on(run())
}

/// Spawn the backend thread.
/// Note: this doesn't work on macOS since we cannot give the thread the proper permissions
/// (will crash on key grab/listen)
async fn run() -> Result<(), Error> {
    // Share our Tokio runtime with Tauri so commands and the backend run on the same runtime.
    tauri::async_runtime::set(tokio::runtime::Handle::current());

    let log_level = configured_log_level();

    MacroBackend::generate_directories().context("unable to generate config directories")?;

    let backend = MacroBackend::default();

    // Read the options from the config.
    let set_autolaunch: bool = backend.config.read().await.auto_start;
    let set_launch_minimized: bool = backend.config.read().await.minimize_at_launch;

    let log_dir = LogDirPath::file_name().context("error getting log folder name")?;

    tauri::Builder::default()
        // Must be the first plugin so a second launch focuses the running app instead.
        .plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
            info!("{}, {argv:?}, {cwd}", app.package_info().name);
            set_window_visible(app, true);
            if let Err(err) = app.emit("single-instance", ()) {
                error!(
                    "Couldn't notify the frontend about a second instance: {}",
                    err
                );
            }
        }))
        .plugin(
            tauri_plugin_log::Builder::new()
                .level(log_level)
                .format(|out, message, record| {
                    out.finish(format_args!(
                        "{:?} [{}] [{}] | {}",
                        time::SystemTime::now(),
                        record.target(),
                        record.level(),
                        message
                    ))
                })
                .with_colors(
                    ColoredLevelConfig::new()
                        .error(Color::Red)
                        .warn(Color::Yellow)
                        .info(Color::Green)
                        .debug(Color::Magenta)
                        .trace(Color::White),
                )
                .max_file_size(MAX_LOG_FILE_SIZE)
                .targets([
                    Target::new(TargetKind::Folder {
                        path: log_dir,
                        file_name: None,
                    }),
                    Target::new(TargetKind::Stdout),
                    Target::new(TargetKind::Webview),
                ])
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        // State management is initialized
        .manage(backend)
        // This is where commands shared with frontend are passed
        .invoke_handler(tauri::generate_handler![
            get_macros,
            set_macros,
            get_config,
            set_config,
            control_grabbing,
            is_debug,
            app_info
        ])
        .setup(move |app| {
            let app_name = app.package_info().name.clone();
            init_autostart(&app_name, set_autolaunch)
                .unwrap_or_else(|err| error!("error changing the autostart options: {}", err));

            // Start grabbing input only once logging is set up, so startup errors (such as
            // missing permissions for /dev/input on Linux) end up in the log.
            // The backend is run only on Windows and Linux, on macOS it won't work.
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                info!("Running the macro backend");
                if let Err(e) = handle.state::<MacroBackend>().init().await {
                    error!("Initialization error: {}", e);
                }
            });

            setup_tray(app)?;

            if set_launch_minimized {
                set_window_visible(app.handle(), false);
            }

            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let minimize_to_tray = window
                    .app_handle()
                    .state::<MacroBackend>()
                    .config
                    .try_read()
                    .map(|config| config.minimize_to_tray)
                    .unwrap_or(true);

                if minimize_to_tray {
                    api.prevent_close();
                    set_window_visible(window.app_handle(), false);
                }
            }
        })
        .run(tauri::generate_context!())
        .context("error while running tauri application")?;

    Ok(())
}
