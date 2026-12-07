//! HUE Download+ desktop shell: starts the download manager and its local
//! API, then hosts the React UI, the system tray, the drop basket, the
//! clipboard monitor and the browser bridge registration.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::time::Duration;

use hue_manager::{api, native_host, Event, Manager};
use serde_json::json;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager as _, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_notification::NotificationExt;

struct ApiInfo {
    base: String,
    token: String,
}

#[tauri::command]
fn api_info(info: tauri::State<'_, ApiInfo>) -> serde_json::Value {
    json!({ "base": info.base, "token": info.token })
}

#[tauri::command]
async fn toggle_basket(app: AppHandle) -> Result<(), String> {
    show_basket(&app)
}

fn show_basket(app: &AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("basket") {
        let visible = w.is_visible().unwrap_or(false);
        let r = if visible { w.hide() } else { w.show() };
        return r.map_err(|e| e.to_string());
    }
    let builder = WebviewWindowBuilder::new(app, "basket", WebviewUrl::App("index.html#basket".into()))
        .title("HUE Download+")
        .inner_size(92.0, 92.0)
        .resizable(false)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .shadow(false);
    #[cfg(not(target_os = "macos"))]
    let builder = builder.transparent(true);
    builder.build().map(|_| ()).map_err(|e| e.to_string())
}

/// A small always-on-top window (confirm / progress), shown again if it exists.
fn small_window(app: &AppHandle, label: &str, route: &str, title: &str, h: f64) -> Result<(), String> {
    if let Some(w) = app.get_webview_window(label) {
        let _ = w.unminimize();
        let _ = w.show();
        return w.set_focus().map_err(|e| e.to_string());
    }
    WebviewWindowBuilder::new(app, label, WebviewUrl::App(format!("index.html#{route}").into()))
        .title(title)
        .inner_size(560.0, h)
        .resizable(false)
        .maximizable(false)
        .minimizable(true)
        .always_on_top(true)
        .center()
        .focused(true)
        .build()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// IDM-style progress window for one download.
/// Async on purpose: building a window inside a synchronous command
/// deadlocks the webview on Windows (the window stays white).
#[tauri::command]
async fn open_progress(app: AppHandle, id: i64) -> Result<(), String> {
    small_window(&app, &format!("progress-{id}"), &format!("progress/{id}"), "HUE Download+", 470.0)
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn is_link(text: &str) -> bool {
    let t = text.trim();
    !t.contains(char::is_whitespace)
        && ["http://", "https://", "ftp://", "magnet:?"].iter().any(|p| t.starts_with(p))
}

/// Watches the clipboard; a copied download link opens the Add dialog.
fn clipboard_monitor(app: AppHandle, mgr: Manager) {
    std::thread::spawn(move || {
        let Ok(mut clip) = arboard::Clipboard::new() else { return };
        let mut last = clip.get_text().unwrap_or_default();
        loop {
            std::thread::sleep(Duration::from_millis(800));
            let Ok(text) = clip.get_text() else { continue };
            if text == last {
                continue;
            }
            last = text.clone();
            let s = mgr.settings();
            let url = text.trim();
            if s.clipboard_monitor && is_link(url) && (url.starts_with("magnet:") || s.captures(url)) {
                show_main(&app);
                let _ = app.emit("clipboard-url", url.to_string());
            }
        }
    });
}

/// Forwards manager events to the UI and shows system notifications.
fn forward_events(app: AppHandle, mgr: Manager) {
    let mut rx = mgr.subscribe();
    tauri::async_runtime::spawn(async move {
        loop {
            let ev = match rx.recv().await {
                Ok(ev) => ev,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            };
            let _ = app.emit("hue-event", &ev);
            let ar = mgr.settings().language == "ar";
            let note = match &ev {
                Event::Completed { name, .. } => Some((if ar { "اكتمل التحميل" } else { "Download complete" }, name.clone())),
                Event::Failed { name, error, .. } => {
                    Some((if ar { "فشل التحميل" } else { "Download failed" }, format!("{name}\n{error}")))
                }
                Event::ShutdownScheduled { seconds } => {
                    show_main(&app);
                    Some((
                        if ar { "إيقاف تشغيل الجهاز" } else { "Shutting down" },
                        if ar { format!("الجهاز هيقفل بعد {seconds} ثانية") } else { format!("The computer shuts down in {seconds} s") },
                    ))
                }
                Event::Confirm { pending } => {
                    let label = format!("confirm-{pending}");
                    let route = format!("confirm/{pending}");
                    if let Err(e) = small_window(&app, &label, &route, "HUE Download+", 430.0) {
                        eprintln!("confirm window failed: {e}");
                    }
                    None
                }
                Event::Picks => {
                    show_main(&app);
                    None
                }
                _ => None,
            };
            if let Some((title, body)) = note {
                let focused = app
                    .get_webview_window("main")
                    .and_then(|w| w.is_focused().ok())
                    .unwrap_or(false);
                if !focused {
                    let _ = app.notification().builder().title(title).body(body).show();
                }
            }
        }
    });
}

fn build_tray(app: &AppHandle, ar: bool) -> tauri::Result<()> {
    let l = |a: &'static str, e: &'static str| if ar { a } else { e };
    let open = MenuItem::with_id(app, "open", l("فتح HUE Download+", "Open HUE Download+"), true, None::<&str>)?;
    let add = MenuItem::with_id(app, "add", l("إضافة رابط…", "Add link…"), true, None::<&str>)?;
    let basket = MenuItem::with_id(app, "basket", l("سلة الإفلات", "Drop basket"), true, None::<&str>)?;
    let resume = MenuItem::with_id(app, "resume_all", l("استئناف الكل", "Resume all"), true, None::<&str>)?;
    let pause = MenuItem::with_id(app, "pause_all", l("إيقاف الكل مؤقتًا", "Pause all"), true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", l("الإعدادات", "Settings"), true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", l("خروج", "Quit"), true, None::<&str>)?;
    let sep = || PredefinedMenuItem::separator(app);
    let menu = Menu::with_items(app, &[&open, &add, &basket, &sep()?, &resume, &pause, &sep()?, &settings, &quit])?;

    let mut tray = TrayIconBuilder::with_id("main")
        .tooltip("HUE Download+")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let mgr = app.state::<Manager>();
            match event.id().as_ref() {
                "open" => show_main(app),
                "add" | "settings" => {
                    show_main(app);
                    let _ = app.emit("menu", event.id().as_ref());
                }
                "basket" => {
                    let _ = show_basket(app);
                }
                "resume_all" => mgr.resume_all(),
                "pause_all" => mgr.pause_all(),
                "quit" => {
                    mgr.pause_all();
                    app.exit(0);
                }
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // Started by a browser as its native messaging host: answer and exit
    // without opening any window.
    if hue_manager::bridge::is_bridge_launch(&args) {
        hue_manager::bridge::run_stdio(&hue_manager::default_data_dir());
        return;
    }
    let minimized = std::env::args().any(|a| a == "--minimized");

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            // A second launch (desktop icon, browser bridge, `hue-download-plus <url>`)
            // brings the running window forward instead.
            if !args.iter().any(|a| a == "--minimized") {
                show_main(app);
            }
            if let Some(url) = args.iter().skip(1).find(|a| is_link(a)) {
                show_main(app);
                let _ = app.emit("clipboard-url", url.clone());
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .invoke_handler(tauri::generate_handler![api_info, toggle_basket, open_progress])
        .setup(move |app| {
            let data_dir = hue_manager::default_data_dir();
            let (mgr, addr) = tauri::async_runtime::block_on(async {
                let mgr = Manager::start(data_dir.clone())?;
                let (addr, _server) = api::serve_local(mgr.clone()).await?;
                anyhow::Ok((mgr, addr))
            })?;
            let exe = std::env::current_exe().ok();
            mgr.write_api_info(addr.port(), exe.as_deref())?;
            tauri::async_runtime::spawn(api::remote_watcher(mgr.clone()));

            // Browser bridge: register on every start so a moved install keeps working.
            if let Some(host) = native_host::host_exe() {
                if let Err(e) = native_host::register(&host, &data_dir) {
                    eprintln!("browser bridge registration failed: {e}");
                }
            }

            let settings = mgr.settings();
            app.manage(ApiInfo { base: format!("http://{addr}"), token: mgr.0.token.clone() });
            app.manage(mgr.clone());

            let handle = app.handle().clone();
            build_tray(&handle, settings.language == "ar")?;
            forward_events(handle.clone(), mgr.clone());
            clipboard_monitor(handle.clone(), mgr);

            if !(minimized || settings.start_minimized) {
                show_main(&handle);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the main window keeps downloads running in the tray.
            if window.label() == "main" {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running HUE Download+");
}
