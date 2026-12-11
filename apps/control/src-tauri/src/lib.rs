//! The desktop shell. The page asks for data through these commands, and the
//! commands ask the local daemon over its Unix socket, so the page itself
//! never needs network access.

use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::Manager;
use wh_client::Client;
use wh_core::api::FleetView;

#[tauri::command]
async fn daemon(method: String, path: String, body: Option<serde_json::Value>) -> Result<serde_json::Value, String> {
    wh_desktop::daemon(method, path, body).await
}

/// The task board in a window of its own; a second request brings it forward.
#[tauri::command]
async fn open_tasks_window(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("tasks") {
        let _ = w.show();
        return w.set_focus().map_err(|e| e.to_string());
    }
    tauri::WebviewWindowBuilder::new(&app, "tasks", tauri::WebviewUrl::App("index.html#tasks-window".into()))
        .title("Wheelhouse Tasks")
        .inner_size(1280.0, 820.0)
        .min_inner_size(720.0, 480.0)
        .build()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// One line for the tray: machines up and sessions waiting on the human.
fn summary(view: &FleetView) -> String {
    if view.machines.is_empty() {
        return "Wheelhouse Control: not in a fleet yet".into();
    }
    let up = view.machines.iter().filter(|m| m.status != "offline").count();
    let waiting = view.sessions.iter().filter(|s| s.session.state == "waiting").count();
    let mut s = format!("Wheelhouse Control: {up} of {} machines up", view.machines.len());
    if waiting > 0 {
        s.push_str(&format!(", {waiting} waiting on you"));
    }
    s
}

fn show_main(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.set_focus();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let open = MenuItem::with_id(app, "open", "Open Wheelhouse Control", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &quit])?;
            let mut tray = TrayIconBuilder::with_id("status").tooltip("Wheelhouse Control").menu(&menu).on_menu_event(|app, event| match event.id.as_ref() {
                "open" => show_main(app),
                "quit" => app.exit(0),
                _ => {}
            });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;

            // Keep the tray tooltip current while the window is closed.
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    let text = match Client::local().fleet().await {
                        Ok(v) => summary(&v),
                        Err(_) => "Wheelhouse Control: daemon not running".to_string(),
                    };
                    if let Some(tray) = handle.tray_by_id("status") {
                        let _ = tray.set_tooltip(Some(&text));
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![daemon, open_tasks_window])
        .run(tauri::generate_context!())
        .expect("error while running Wheelhouse Control");
}
