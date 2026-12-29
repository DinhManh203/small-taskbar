//! Đọc thông tin màn hình chính và bật chế độ DPI theo từng màn hình (Per-Monitor V2).

use std::mem::size_of;
use std::sync::Once;

use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};

static DPI_INIT: Once = Once::new();

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// Hệ số phóng DPI (`1.0` = 96 DPI / 100%, `1.25` = 125%, ...).
    pub scale: f32,
}

pub fn enable_dpi_aware() {
    DPI_INIT.call_once(|| {
        // SAFETY: Đặt nhận biết DPI Per-Monitor V2 một lần cho tiến trình.
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
    });
}

pub fn primary_monitor() -> MonitorRect {
    enable_dpi_aware();
    // SAFETY: Lấy handle màn hình chính và truy vấn toạ độ vật lý + DPI hiệu dụng.
    unsafe {
        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (mut x, mut y, mut w, mut h) = (0, 0, 1920, 1080);
        if GetMonitorInfoW(hmon, &mut info).as_bool() {
            x = info.rcMonitor.left;
            y = info.rcMonitor.top;
            w = info.rcMonitor.right - info.rcMonitor.left;
            h = info.rcMonitor.bottom - info.rcMonitor.top;
        }
        let (mut dx, mut dy) = (96u32, 96u32);
        let scale = if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() && dx > 0 {
            dx as f32 / 96.0
        } else {
            1.0
        };
        MonitorRect { x, y, w, h, scale }
    }
}
