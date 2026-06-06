//! Tauri IPC 命令 — 供监控面板 webview 调用的薄桥接层。
//!
//! 命令列表：
//! - get_snapshot:   获取当前 MonitorSnapshot
//! - set_api_config: 更新 API 配置（端点、密钥、模型）

use tauri::State;
use crate::state::{MonitorSnapshot, SharedState};

/// 返回当前 token 统计快照
#[tauri::command]
pub async fn get_snapshot(state: State<'_, SharedState>) -> Result<MonitorSnapshot, String> {
    Ok(state.snapshot.lock().unwrap().clone())
}

/// 更新 API 配置
#[tauri::command]
pub async fn set_api_config(state: State<'_, SharedState>, endpoint: String, api_key: String, model: String) -> Result<(), String> {
    let mut c = state.config.lock().unwrap();
    if !endpoint.is_empty() { c.api_endpoint = endpoint; }
    if !api_key.is_empty() { c.api_key = api_key; }
    if !model.is_empty() { c.model = model; }
    Ok(())
}
