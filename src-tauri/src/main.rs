//! 应用入口 — Windows 子系统属性，调用 lib.rs 的 run()。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
fn main() { webseek_tui::run() }
