#[tauri::command]
fn platform() -> &'static str {
    std::env::consts::OS
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![platform])
        .run(tauri::generate_context!())
        .expect("failed to start desktop app");
}
