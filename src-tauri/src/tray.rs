//! 系统托盘 — 右键菜单：打开聊天、切换监控、退出。
//! 点击 "Open Chat" 通过 `open` crate 打开默认浏览器。

use tauri::{menu::{MenuBuilder, MenuItemBuilder}, tray::TrayIconBuilder, AppHandle, Manager};
use crate::state::APP_PORT;

/// 构建托盘图标和菜单
pub fn build(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let open_chat = MenuItemBuilder::with_id("open_chat", "  Open Chat in Browser").build(app)?;
    let toggle_monitor = MenuItemBuilder::with_id("toggle_monitor", "  Toggle Monitor").build(app)?;
    let quit = MenuItemBuilder::with_id("quit", "  Quit").build(app)?;
    let menu = MenuBuilder::new(app).item(&open_chat).item(&toggle_monitor).separator().item(&quit).build()?;

    // 使用自定义托盘图标
    let tray_icon = tauri::image::Image::from_bytes(include_bytes!("../icons/icon.png"))
        .expect("tray icon");

    let url = format!("http://127.0.0.1:{APP_PORT}");
    TrayIconBuilder::new().icon(tray_icon).menu(&menu).tooltip("webseek-tui")
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "open_chat" => { let _ = open::that(&url); }
            "toggle_monitor" => {
                // 切换监控窗口的可见性
                if let Some(w) = app.get_webview_window("monitor") {
                    if w.is_visible().unwrap_or(false) { let _ = w.hide(); } else { let _ = w.show(); let _ = w.set_focus(); }
                }
            }
            "quit" => app.exit(0),
            _ => {}
        }).build(app)?;
    Ok(())
}
