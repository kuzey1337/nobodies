#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod client;
mod commands;
mod engine;
mod loader;
mod login;
mod session;
mod store;
mod update;
mod vault;

use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};
use store::{Frame, Store};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    window::Color,
    AppHandle, LogicalSize, Manager, PhysicalPosition, RunEvent, WebviewUrl, WebviewWindowBuilder,
    WindowEvent,
};

pub const FOLDER: &str = "Hesaplar";
const TESTING: bool = cfg!(feature = "offscreen");
const SHIFT: i32 = if TESTING { -12000 } else { 0 };
const BROWSER_ARGS: &str =
    "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --enable-features=NetworkServiceInProcess2 --disable-gpu --in-process-gpu";

pub struct App {
    pub store: Store,
    pub dir: PathBuf,
    pub webview_dir: PathBuf,
    pub paths: Option<client::Paths>,
    pub live: Mutex<engine::Live>,
    pub stop: AtomicBool,
    pub stale: AtomicBool,
    pub tray: AtomicBool,
    pub hidden: AtomicBool,
    pub missed: Mutex<Option<engine::Notice>>,
    pub update: Mutex<update::Status>,
    pub web: ureq::Agent,
}

fn web_agent() -> ureq::Agent {
    let mut builder = ureq::AgentBuilder::new().timeout(Duration::from_secs(12));
    if let Ok(tls) = native_tls::TlsConnector::new() {
        builder = builder.tls_connector(Arc::new(tls));
    }
    builder.build()
}

fn folders(app: &AppHandle) -> (PathBuf, PathBuf) {
    if let Some(dir) = std::env::var_os("ACCOUNTS_DATA").map(PathBuf::from) {
        return (dir.clone(), dir.join("webview"));
    }
    let local = app
        .path()
        .local_data_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(FOLDER);
    (local.clone(), local.join("webview"))
}

fn browser_args() -> String {
    if !TESTING {
        return BROWSER_ARGS.into();
    }
    let args = std::env::var("ACCOUNTS_ARGS").unwrap_or_else(|_| BROWSER_ARGS.into());
    let port = std::env::var("ACCOUNTS_PORT").unwrap_or_else(|_| "9334".into());
    let args = args.replace("msWebOOUI", "msWebOOUI,CalculateNativeWinOcclusion");
    format!("{args} --remote-debugging-port={port}")
}

fn open_window(app: &AppHandle) -> tauri::Result<()> {
    let state = app.state::<App>();
    let (frame, [r, g, b]) = state.store.read(|d| (d.frame, d.settings.background()));
    let (w, h) = frame.map_or((480.0, 600.0), |f| (f.w, f.h));
    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("Accounts")
        .inner_size(w, h)
        .min_inner_size(300.0, 300.0)
        .decorations(false)
        .shadow(true)
        .visible(false)
        .maximizable(false)
        .center()
        .focused(SHIFT == 0)
        .background_color(Color(r, g, b, 255))
        .data_directory(state.webview_dir.clone())
        .additional_browser_args(&browser_args())
        .build()?;
    state.hidden.store(false, Ordering::Relaxed);
    if let Some(f) = frame.filter(|f| reachable(app, f)) {
        window.set_position(PhysicalPosition::new(f.x + SHIFT, f.y))?;
        window.set_size(LogicalSize::new(w, h))?;
    } else if SHIFT != 0 {
        window.set_position(PhysicalPosition::new(400 + SHIFT, 200))?;
    }
    Ok(())
}

fn show(app: &AppHandle) {
    let app = app.clone();
    thread::spawn(move || match app.get_webview_window("main") {
        Some(window) => {
            let _ = window.unminimize();
            if !TESTING {
                let _ = window.set_focus();
            }
        }
        None => {
            let _ = open_window(&app);
        }
    });
}

fn add_tray(app: &AppHandle) -> tauri::Result<()> {
    if TESTING && std::env::var_os("ACCOUNTS_TRAY").is_none() {
        return Ok(());
    }
    let menu = Menu::with_items(
        app,
        &[
            &MenuItem::with_id(app, "open", "Open", true, None::<&str>)?,
            &MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?,
        ],
    )?;
    let mut tray = TrayIconBuilder::with_id("main")
        .tooltip("Accounts")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show(app),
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
                show(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

fn reachable(app: &AppHandle, frame: &Frame) -> bool {
    app.available_monitors()
        .unwrap_or_default()
        .iter()
        .any(|m| {
            let area = m.work_area();
            let (left, top) = (area.position.x, area.position.y);
            let (right, bottom) = (left + area.size.width as i32, top + area.size.height as i32);
            let width = (frame.w * m.scale_factor()) as i32;
            (frame.x + width).min(right) - frame.x.max(left) > 100
                && frame.y >= top - 10
                && frame.y + 40 <= bottom
        })
}

fn on_event(window: &tauri::Window, event: &WindowEvent) {
    if !matches!(event, WindowEvent::Moved(_) | WindowEvent::Resized(_)) {
        return;
    }
    if !window.is_visible().unwrap_or(false) || window.is_minimized().unwrap_or(false) {
        return;
    }
    let (Ok(at), Ok(size), Ok(scale)) = (
        window.outer_position(),
        window.inner_size(),
        window.scale_factor(),
    ) else {
        return;
    };
    let size = size.to_logical::<f64>(scale);
    window.state::<App>().store.write(|d| {
        d.frame = Some(Frame {
            x: at.x - SHIFT,
            y: at.y,
            w: size.width,
            h: size.height,
        })
    });
}

fn main() {
    let updated = update::was_updated();
    let mut context = tauri::generate_context!();
    if let Some(dir) = std::env::var_os("ACCOUNTS_DATA") {
        let name: String = dir
            .to_string_lossy()
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect();
        context.config_mut().identifier = format!("app.lolaccounts.{name}");
    }
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .invoke_handler(tauri::generate_handler![
            commands::load,
            commands::ready,
            commands::add,
            commands::add_by_hand,
            commands::add_stranger,
            commands::edit,
            commands::remove,
            commands::open_account,
            commands::sign_in_again,
            commands::cancel,
            commands::set_offline,
            commands::save_settings,
            commands::arrange,
            commands::reveal,
            commands::logins,
            commands::export,
            commands::check_update,
            commands::install_update,
            commands::get_deceive,
            commands::refresh,
            commands::profile,
            commands::icon,
            commands::crest,
            commands::drag,
            commands::minimize,
            commands::close,
        ])
        .on_window_event(on_event)
        .setup(move |app| {
            let handle = app.handle().clone();
            let (dir, webview_dir) = folders(&handle);
            app.manage(App {
                store: Store::open(&dir),
                dir,
                webview_dir,
                paths: client::Paths::find(),
                live: Mutex::default(),
                stop: AtomicBool::new(false),
                stale: AtomicBool::new(false),
                tray: AtomicBool::new(false),
                hidden: AtomicBool::new(false),
                missed: Mutex::default(),
                update: Mutex::default(),
                web: web_agent(),
            });
            if updated {
                engine::tell(&handle, false, format!("Updated to {}", update::CURRENT));
            }
            thread::spawn(update::tidy);
            let checker = handle.clone();
            thread::spawn(move || update::keep_checking(checker));
            let tray = add_tray(&handle).is_ok();
            app.state::<App>().tray.store(tray, Ordering::Relaxed);
            let ids: Vec<_> = app
                .state::<App>()
                .store
                .read(|d| d.accounts.iter().map(|a| a.id.clone()).collect());
            engine::drop_blank(&handle, &ids);
            thread::spawn(move || {
                let _ = open_window(&handle);
                engine::watch(handle);
            });
            Ok(())
        })
        .build(context)
        .expect("could not start Accounts");

    app.run(|app, event| {
        if let RunEvent::ExitRequested { code: None, api, .. } = event {
            if app.state::<App>().hidden.load(Ordering::Relaxed) {
                api.prevent_exit();
            }
        }
    });
}
