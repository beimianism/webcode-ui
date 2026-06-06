//! Windows 11 Mica 毛玻璃效果。
//! 通过 DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE=38, DWMSBT_MAINWINDOW=2) 实现。
//! 非 Windows 平台为空操作。

use tauri::WebviewWindow;

/// 为窗口应用 Mica 毛玻璃背景
pub fn apply(window: &Option<WebviewWindow>) {
    #[cfg(target_os = "windows")]
    if let Some(w) = window {
        use windows::Win32::Graphics::Dwm::DwmSetWindowAttribute;
        use windows::Win32::Foundation::HWND;
        let hwnd = HWND(w.hwnd().unwrap().0 as *mut _);
        let v: i32 = 2; // DWMSBT_MAINWINDOW
        unsafe {
            let _ = DwmSetWindowAttribute(hwnd,
                windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(38), // DWMWA_SYSTEMBACKDROP_TYPE
                &v as *const _ as *const _, std::mem::size_of::<i32>() as u32);
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = window; // 非 Windows：忽略
}
