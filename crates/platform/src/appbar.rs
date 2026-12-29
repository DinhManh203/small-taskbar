//! Đăng ký AppBar chuẩn qua `SHAppBarMessage` để chừa vùng làm việc cho thanh nổi.

use std::mem::size_of;

use taskbar_core::config::Edge;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Shell::{
    ABE_BOTTOM, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, ABN_FULLSCREENAPP,
    ABN_POSCHANGED, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{RegisterWindowMessageW, WM_APP};
use windows::core::w;

use crate::display::MonitorRect;

/// Tin nhắn riêng Windows gọi ngược khi AppBar/taskbar/fullscreen thay đổi.
pub const WM_APP_APPBAR: u32 = WM_APP + 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Band {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Band {
    fn from_rect(r: RECT) -> Self {
        Self {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }
}

pub struct AppBar {
    hwnd: HWND,
    registered: bool,
    last_band: Option<Band>,
    edge: Option<Edge>,
    taskbar_created_msg: u32,
}

fn call_shell(msg: u32, data: &mut APPBARDATA) -> usize {
    data.cbSize = size_of::<APPBARDATA>() as u32;
    // SAFETY: `cbSize` khớp kích thước `APPBARDATA` và mọi trường bên trong hợp lệ suốt lời gọi.
    unsafe { SHAppBarMessage(msg, data) }
}

impl AppBar {
    pub fn new(hwnd: HWND) -> Self {
        // SAFETY: Đăng ký thông điệp `TaskbarCreated` để phát hiện Explorer khởi động lại.
        let taskbar_created_msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        Self {
            hwnd,
            registered: false,
            last_band: None,
            edge: None,
            taskbar_created_msg,
        }
    }

    pub fn taskbar_created_msg(&self) -> u32 {
        self.taskbar_created_msg
    }

    pub fn is_pos_changed(msg: u32, wparam: usize) -> bool {
        msg == WM_APP_APPBAR && wparam == ABN_POSCHANGED as usize
    }

    pub fn fullscreen_event(msg: u32, wparam: usize, lparam: isize) -> Option<bool> {
        (msg == WM_APP_APPBAR && wparam == ABN_FULLSCREENAPP as usize).then_some(lparam != 0)
    }

    pub fn last_band(&self) -> Option<Band> {
        self.last_band
    }

    fn base_data(&self) -> APPBARDATA {
        APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            uCallbackMessage: WM_APP_APPBAR,
            ..Default::default()
        }
    }

    pub fn register(&mut self) -> bool {
        if self.registered {
            return true;
        }
        let mut data = self.base_data();
        if call_shell(ABM_NEW, &mut data) != 0 {
            self.registered = true;
            return true;
        }
        false
    }

    pub fn reregister(&mut self, monitor: MonitorRect, edge: Edge, reserved_px: i32) -> Option<Band> {
        self.registered = false;
        self.last_band = None;
        self.edge = None;
        if !self.register() {
            let mut remove = self.base_data();
            call_shell(ABM_REMOVE, &mut remove);
            if !self.register() {
                return None;
            }
        }
        self.reserve(monitor, edge, reserved_px)
    }

    pub fn reserve(&mut self, monitor: MonitorRect, edge: Edge, reserved_px: i32) -> Option<Band> {
        // Explorer vẫn chừa mép cũ khi một AppBar đã đăng ký đổi mép, nên phải gỡ ra rồi đăng ký lại.
        if self.edge.is_some_and(|e| e != edge) {
            self.release();
        }
        if !self.register() {
            return None;
        }
        let thickness = reserved_px.max(1);
        let below = edge == Edge::Bottom;
        let mut data = APPBARDATA {
            uEdge: if below { ABE_BOTTOM } else { ABE_TOP },
            rc: RECT {
                left: monitor.x,
                top: if below {
                    monitor.y + monitor.h - thickness
                } else {
                    monitor.y
                },
                right: monitor.x + monitor.w,
                bottom: if below {
                    monitor.y + monitor.h
                } else {
                    monitor.y + thickness
                },
            },
            ..self.base_data()
        };

        call_shell(ABM_QUERYPOS, &mut data);
        if below {
            data.rc.top = data.rc.bottom - thickness;
        } else {
            data.rc.bottom = data.rc.top + thickness;
        }
        if call_shell(ABM_SETPOS, &mut data) == 0 {
            return None;
        }
        let band = Band::from_rect(data.rc);
        self.last_band = Some(band);
        self.edge = Some(edge);
        Some(band)
    }

    pub fn release(&mut self) {
        if !self.registered {
            return;
        }
        let mut data = self.base_data();
        call_shell(ABM_REMOVE, &mut data);
        self.registered = false;
        self.last_band = None;
        self.edge = None;
    }
}

impl Drop for AppBar {
    fn drop(&mut self) {
        self.release();
    }
}
