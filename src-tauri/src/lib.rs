//! webseek-tui — 薄编排层。
//! 此模块仅负责组装各个子模块：系统托盘、HTTP 服务、Mica 效果、Tauri IPC。
//!
//! 所有实际逻辑分布在以下七个模块中：
//! - state:   应用配置、定价模型、监控快照、共享状态
//! - tools:   五个 Agent 工具（读写文件、列目录、执行命令、搜索代码）
//! - llm:     LLM 客户端 trait 与 DeepSeek 实现
//! - server:  axum HTTP 服务器与 Agent 循环
//! - tray:    系统托盘菜单
//! - mica:    Windows 11 Mica 毛玻璃效果
//! - commands: Tauri IPC 桥接

mod error;
mod skills;
mod agent;
mod commands;
mod llm;
mod mica;
mod server;
mod state;
mod tools;
mod tray;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use tauri::Manager;
use tracing_subscriber::{fmt, EnvFilter};
use crate::server::HttpState;
use crate::state::{SharedState, APP_PORT};

/// 应用入口。初始化日志、构建共享状态、启动 Tauri。
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // 初始化 tracing 日志
    fmt().with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with_target(false).init();

    // 创建全局共享状态
    let shared = SharedState::new();
    // HTTP 服务与 Tauri 共享同一份 config 和 snapshot
    let http = Arc::new(HttpState::new(
        shared.config.clone(),
        shared.snapshot.clone(),
        shared.monitor_toggle_requested.clone(),
    ));

    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init()).plugin(tauri_plugin_dialog::init())
        .manage(shared)
        .setup(move |app| {
            // 构建系统托盘
            tray::build(app.handle())?;
            // 在独立线程中启动 HTTP 服务器
            let h = server::spawn_server(http);
            {
                let state = app.handle().state::<SharedState>();
                *state.server_handle.lock().unwrap() = Some(h);
            }
            tracing::info!("webseek-tui v0.0.1 — http://127.0.0.1:{APP_PORT}");
            // 为监控窗口应用 Mica 毛玻璃
            mica::apply(&app.get_webview_window("monitor"));

            // 自动打开浏览器
            let url = format!("http://127.0.0.1:{APP_PORT}");
            let _ = open::that(&url);

            // 后台轮询：Web 界面请求切换监控面板
            let app_handle = app.handle().clone();
            let toggle_flag = app_handle.state::<SharedState>().monitor_toggle_requested.clone();
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    if toggle_flag.swap(false, Ordering::SeqCst) {
                        if let Some(w) = app_handle.get_webview_window("monitor") {
                            if w.is_visible().unwrap_or(false) {
                                let _ = w.hide();
                            } else {
                                let _ = w.show();
                                let _ = w.set_focus();
                            }
                        }
                    }
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![commands::get_snapshot, commands::set_api_config])
        .run(tauri::generate_context!())
        .expect("启动失败");
}