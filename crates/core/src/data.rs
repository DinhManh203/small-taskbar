//! Kiểu dữ liệu thuần dùng chung giữa `core`, `platform`, `ui` và `app`.

use std::sync::Arc;

use crate::start::PowerKind;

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

/// Nút chuột bấm lên một icon khay hệ thống.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayMouse {
    Left,
    Right,
    Middle,
}

impl TrayIcon {
    /// Dòng đầu của chú thích.
    pub fn title(&self) -> &str {
        self.tip.lines().next().unwrap_or_default().trim()
    }

    /// Tên trên một dòng cho tooltip.
    pub fn label(&self) -> String {
        let lines = self.tip.lines().map(str::trim).filter(|l| !l.is_empty());
        lines.collect::<Vec<_>>().join(" · ")
    }
}

/// Icon khay hệ thống của một ứng dụng chạy nền.
#[derive(Clone, Debug, PartialEq)]
pub struct TrayIcon {
    pub id: u32,
    pub tip: String,
    pub icon: Option<Pic>,
    /// Người dùng chọn luôn hiện trong Cài đặt Windows; còn lại nằm sau nút mũi tên.
    pub promoted: bool,
}

/// Ô của Snap Layouts mà cửa sổ đang chiếm (điểm ảnh màn hình).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SnapSpot {
    pub monitor: isize,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WindowEntry {
    pub hwnd: isize,
    pub title: String,
    /// Khoá nhận diện ứng dụng: AppUserModelID của cửa sổ, hoặc đường dẫn exe chữ thường.
    pub app_id: String,
    pub icon: Option<Pic>,
    pub active: bool,
    pub minimized: bool,
    pub snap: Option<SnapSpot>,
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
    /// Đang nạp; cắm điện mà pin đầy hoặc bị giới hạn mức sạc thì không nạp.
    pub charging: bool,
    pub plugged: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioStatus {
    pub level: u8,
    pub muted: bool,
}

/// Bộ thu phát (Wi-Fi/Bluetooth) của máy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RadioStatus {
    /// Máy không có, hoặc Windows không cho đọc.
    #[default]
    Missing,
    Off,
    On,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RadioKind {
    Wifi,
    Bluetooth,
}

/// Dữ liệu chỉ cần khi mở bảng điều khiển nhanh.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QuickStatus {
    pub wifi: RadioStatus,
    pub bluetooth: RadioStatus,
    /// Chế độ máy bay.
    pub airplane: RadioStatus,
    /// `None` khi màn hình không chỉnh sáng được bằng phần mềm (thường là màn hình rời).
    pub brightness: Option<u8>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SystemMetrics {
    pub cpu_pct: u8,
    pub ram_pct: u8,
    pub ram_used_gb: f32,
    pub ram_total_gb: f32,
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
    AppActivate(isize),
    /// Đưa lên cả nhóm cửa sổ đang chia màn hình với cửa sổ này.
    SnapActivate(isize),
    AppToggleMinMax(isize),
    AppMaximize(isize),
    AppNewInstance(isize),
    AppClose(isize),
    /// Đóng mọi cửa sổ cùng nhóm với cửa sổ này.
    AppCloseGroup(isize),
    // Menu chuột phải vào thanh (hoặc nút `≡` trong bảng điều khiển nhanh)
    /// Khởi động cùng Windows.
    ToggleAutostart,
    ToggleEdge,
    ToggleClustered,
    ToggleSysChip,
    ToggleGroupWindows,
    CycleTheme,
    ToggleBorder,
    ToggleSeconds,
    ToggleShellButtons,
    // Menu Win+X
    /// Mở một chương trình của Windows, ví dụ `diskmgmt.msc`.
    Launch(&'static str),
    Terminal { admin: bool },
    /// Hộp thoại Run.
    Run,
    Search,
    ShowDesktop,
    /// Mở tiếp menu tắt máy, đăng xuất.
    PowerMenu,
    Power(PowerKind),
    SignOut,
    /// Mở một địa chỉ của Windows, ví dụ `ms-settings:sound`.
    OpenUri(&'static str),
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
    /// Phím chữ chọn nhanh mục này, hiện mờ ở mép phải.
    pub key: Option<char>,
    pub action: MenuAction,
}
