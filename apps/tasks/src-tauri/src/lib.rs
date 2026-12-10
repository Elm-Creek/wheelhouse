//! The desktop shell for Wheelhouse Tasks. The page asks for everything
//! through one command, which talks to the local daemon.

#[tauri::command]
async fn daemon(method: String, path: String, body: Option<serde_json::Value>) -> Result<serde_json::Value, String> {
    wh_desktop::daemon(method, path, body).await
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![daemon])
        .run(tauri::generate_context!())
        .expect("error while running Wheelhouse Tasks");
}
