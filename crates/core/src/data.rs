//! Kiểu dữ liệu thuần dùng chung giữa `core`, `platform`, `ui` và `app`.

use std::sync::Arc;

/// Ảnh BGRA 32-bit nhân sẵn alpha.
#[derive(Clone, Debug)]
pub struct IconBitmap {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct Pic(pub Arc<IconBitmap>);

impl PartialEq for Pic {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WindowEntry {
    pub hwnd: isize,
    pub title: String,
    pub exe: String,
    pub icon: Option<Pic>,
    pub active: bool,
    pub minimized: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NetKind {
    #[default]
    Offline,
    Wifi,
    Ethernet,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatteryStatus {
    pub percent: u8,
    pub charging: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioStatus {
    pub level: u8,
    pub muted: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StatusSnapshot {
    pub net: NetKind,
    pub audio: AudioStatus,
    pub battery: Option<BatteryStatus>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    // Menu chuột phải vào ứng dụng
    AppToggleMinMax(isize),
    AppMaximize(isize),
    AppNewInstance(isize),
    AppClose(isize),
    // Menu chuột phải vào thanh (hoặc nút `≡`)
    ToggleEdge,
    CycleTheme,
    ToggleBorder,
    ToggleSeconds,
    ToggleHideTaskbar,
    ToggleCustomStart,
    OpenConfig,
    ReloadConfig,
    Exit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuItem {
    pub label: String,
    pub checked: Option<bool>,
    pub danger: bool,
    pub separator_before: bool,
    pub action: MenuAction,
}
