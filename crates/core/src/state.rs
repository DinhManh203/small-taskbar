//! Trạng thái chính và luật cập nhật thuần: dữ liệu không đổi thì không yêu cầu vẽ lại.

use crate::snap::SnapTracker;
use crate::clock::LocalTime;
use crate::color::{Palette, ThemeMode, WallpaperTint};
use crate::config::{Config, Edge};
use crate::data::{MenuAction, MenuItem, QuickStatus, StatusSnapshot, SystemMetrics, TrayIcon, WindowEntry};
use crate::gadgets::Gadget;
use crate::groups::{AppArranger, AppGroup};
use crate::layout::HitTarget;
use crate::start::PowerKind;

#[derive(Clone, Debug, PartialEq)]
pub struct AppState {
    pub config: Config,
    pub now: LocalTime,
    pub time_text: String,
    pub date_text: String,
    pub apps: Vec<AppGroup>,
    pub arranger: AppArranger,
    pub status: StatusSnapshot,
    pub metrics: SystemMetrics,
    pub quick: QuickStatus,
    /// Các nhóm cửa sổ đang chia màn hình.
    pub snaps: SnapTracker,
    /// Pin thiết bị không dây từ BatteryHub.
    pub gadgets: Vec<Gadget>,
    /// Số thông báo chưa xem, hiện trên chuông.
    pub unread: usize,
    tray: Vec<TrayIcon>,
    /// Bảng icon khay sau mũi tên đang mở.
    pub tray_open: bool,
    /// Mép trái và phải (điểm ảnh màn hình) của ô Search gốc đang nằm ở chỗ dock.
    pub search_box: Option<(i32, i32)>,
    pub wallpaper_tint: Option<WallpaperTint>,
    pub glass_active: bool,
    pub fullscreen: bool,
    pub hover: Option<HitTarget>,
    pub palette: Palette,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Tick(LocalTime),
    SetApps(Vec<WindowEntry>),
    /// Kéo nút chứa cửa sổ `hwnd` về vị trí thứ `to` trên dock.
    MoveApp { hwnd: isize, to: usize },
    SetStatus(StatusSnapshot),
    SetMetrics(SystemMetrics),
    SetQuick(QuickStatus),
    SetGadgets(Vec<Gadget>),
    SetUnread(usize),
    SetTray(Vec<TrayIcon>),
    SetTrayOpen(bool),
    SetSearchBox(Option<(i32, i32)>),
    SetWallpaperTint(Option<WallpaperTint>),
    SetGlassAvailable(bool),
    SetFullscreen(bool),
    Hover(Option<HitTarget>),
    ApplyConfig(Config),
    MenuCommand(MenuAction),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Update {
    pub repaint: bool,
    pub relayout: bool,
    pub sync_appbar: bool,
    /// Bật/tắt lại khay hệ thống, phím tắt và phím Windows theo cấu hình.
    pub sync_shell: bool,
    pub sync_glass: bool,
    pub save_config: bool,
    pub exit: bool,
}

impl AppState {
    pub fn new(config: Config, now: LocalTime, glass_available: bool) -> Self {
        let glass_active = config.theme == ThemeMode::Translucent && glass_available;
        let palette = Palette::for_mode(config.theme, None, config.glass_opacity, glass_active);
        Self {
            now,
            time_text: now.format_time(config.show_seconds),
            date_text: now.format_date(),
            config,
            apps: Vec::new(),
            arranger: AppArranger::default(),
            status: StatusSnapshot::default(),
            metrics: SystemMetrics::default(),
            quick: QuickStatus::default(),
            snaps: SnapTracker::default(),
            gadgets: Vec::new(),
            unread: 0,
            tray: Vec::new(),
            tray_open: false,
            search_box: None,
            wallpaper_tint: None,
            glass_active,
            fullscreen: false,
            hover: None,
            palette,
        }
    }

    fn refresh_palette(&mut self, glass_available: bool) {
        self.glass_active =
            self.config.theme == ThemeMode::Translucent && glass_available && !self.fullscreen;
        let tint = if self.config.follow_wallpaper_accent || self.config.theme == ThemeMode::Wallpaper {
            self.wallpaper_tint
        } else {
            None
        };
        self.palette =
            Palette::for_mode(self.config.theme, tint, self.config.glass_opacity, self.glass_active);
    }

    /// Icon khay hiện thẳng trên thanh (`promoted`) hoặc nằm trong bảng sau mũi tên.
    /// Icon của thiết bị đã có thẻ pin bên trái thì bỏ qua để không hiện hai lần.
    pub fn tray_icons(&self, promoted: bool) -> Vec<TrayIcon> {
        let on_chip = |t: &TrayIcon| self.gadgets.iter().any(|g| t.title() == g.name);
        self.tray.iter().filter(|t| t.promoted == promoted && !on_chip(t)).cloned().collect()
    }

    /// Icon khay có dòng đầu chú thích là `title`, ví dụ icon của BatteryHub cho một thiết bị.
    pub fn tray_id_titled(&self, title: &str) -> Option<u32> {
        self.tray.iter().find(|t| t.title() == title).map(|t| t.id)
    }

    /// Xếp lại dock từ các cửa sổ đang có sau khi đổi `group_windows` hoặc kéo nút.
    fn regroup(&mut self) {
        let windows = self.apps.drain(..).flat_map(|g| g.windows).collect();
        self.apps = self.arranger.arrange(windows, self.config.group_windows);
    }

    pub fn on(&mut self, action: Action, glass_available: bool) -> Update {
        match action {
            Action::Tick(now) => {
                self.now = now;
                let next_time = now.format_time(self.config.show_seconds);
                let next_date = now.format_date();
                let changed = next_time != self.time_text || next_date != self.date_text;
                if changed {
                    self.time_text = next_time;
                    self.date_text = next_date;
                }
                Update { repaint: changed, ..Default::default() }
            }
            Action::SetApps(windows) => {
                let regrouped = self.snaps.update(&windows);
                let apps = self.arranger.arrange(windows, self.config.group_windows);
                let changed = self.apps != apps || regrouped;
                if changed {
                    self.apps = apps;
                }
                Update { repaint: changed, ..Default::default() }
            }
            Action::MoveApp { hwnd, to } => {
                let from = self.apps.iter().position(|g| g.contains(hwnd));
                let app = |i: usize| self.apps.get(i).map(|g| &g.main().app_id);
                // Ứng dụng có nhiều nút chỉ nhường chỗ khi nút kéo đã qua hết các nút đó, nếu không hai bên
                // đổi chỗ qua lại theo từng nhịp chuột.
                let passed = |f: usize| {
                    let beyond = if to > f { to + 1 } else { to.wrapping_sub(1) };
                    app(f) == app(to) || app(beyond) != app(to)
                };
                let moved = to < self.apps.len() && from.is_some_and(|f| f != to && passed(f));
                if let (Some(from), true) = (from, moved) {
                    self.arranger.move_group(&self.apps[from], &self.apps[to]);
                    self.regroup();
                }
                Update { repaint: moved, ..Default::default() }
            }
            Action::SetStatus(status) => {
                let changed = self.status != status;
                if changed {
                    self.status = status;
                }
                Update { repaint: changed, ..Default::default() }
            }
            Action::SetMetrics(metrics) => {
                let changed = self.metrics.cpu_pct != metrics.cpu_pct
                    || self.metrics.ram_pct != metrics.ram_pct
                    || (self.metrics.ram_used_gb - metrics.ram_used_gb).abs() >= 0.1;
                if changed {
                    self.metrics = metrics;
                }
                Update { repaint: changed, ..Default::default() }
            }
            Action::SetQuick(quick) => {
                let changed = self.quick != quick;
                self.quick = quick;
                Update { repaint: changed, ..Default::default() }
            }
            Action::SetGadgets(list) => {
                let changed = self.gadgets != list;
                self.gadgets = list;
                Update { repaint: changed, ..Default::default() }
            }
            Action::SetUnread(count) => {
                let changed = std::mem::replace(&mut self.unread, count) != count;
                Update { repaint: changed, ..Default::default() }
            }
            Action::SetTray(tray) => {
                let changed = self.tray != tray;
                self.tray = tray;
                Update { repaint: changed, ..Default::default() }
            }
            Action::SetTrayOpen(open) => {
                let changed = std::mem::replace(&mut self.tray_open, open) != open;
                Update { repaint: changed, ..Default::default() }
            }
            Action::SetSearchBox(area) => {
                let changed = std::mem::replace(&mut self.search_box, area) != area;
                Update { repaint: changed, ..Default::default() }
            }
            Action::SetWallpaperTint(tint) => {
                let changed = self.wallpaper_tint != tint;
                if changed {
                    self.wallpaper_tint = tint;
                    self.refresh_palette(glass_available);
                }
                Update { repaint: changed, ..Default::default() }
            }
            Action::SetGlassAvailable(_) => {
                let prev = self.glass_active;
                let prev_pal = self.palette;
                self.refresh_palette(glass_available);
                Update {
                    repaint: self.palette != prev_pal || self.glass_active != prev,
                    sync_glass: self.glass_active != prev,
                    ..Default::default()
                }
            }
            Action::SetFullscreen(fs) => {
                if self.fullscreen == fs {
                    return Update::default();
                }
                self.fullscreen = fs;
                self.refresh_palette(glass_available);
                Update {
                    repaint: true,
                    sync_glass: true,
                    ..Default::default()
                }
            }
            Action::Hover(target) => {
                let changed = self.hover != target;
                self.hover = target;
                Update { repaint: changed, ..Default::default() }
            }
            Action::ApplyConfig(cfg) => {
                let sync_appbar = self.config.edge != cfg.edge
                    || self.config.reserve_space != cfg.reserve_space
                    || (self.config.height - cfg.height).abs() > 0.01
                    || (self.config.gap - cfg.gap).abs() > 0.01
                    || (self.config.apron - cfg.apron).abs() > 0.01;
                let shell = |c: &Config| {
                    (c.show_tray, c.enable_hotkeys, c.custom_start_menu, c.shell_buttons)
                };
                let sync_shell = shell(&self.config) != shell(&cfg);
                let relayout = sync_appbar
                    || self.config.full_width != cfg.full_width
                    || (self.config.width - cfg.width).abs() > 0.01
                    || (self.config.radius - cfg.radius).abs() > 0.01;
                self.config = cfg;
                self.regroup();
                self.refresh_palette(glass_available);
                Update {
                    repaint: true,
                    relayout,
                    sync_appbar,
                    sync_shell,
                    sync_glass: true,
                    ..Default::default()
                }
            }
            Action::MenuCommand(cmd) => match cmd {
                MenuAction::ToggleEdge => {
                    self.config.edge = match self.config.edge {
                        Edge::Top => Edge::Bottom,
                        Edge::Bottom => Edge::Top,
                    };
                    Update {
                        repaint: true,
                        relayout: true,
                        sync_appbar: true,
                        save_config: true,
                        ..Default::default()
                    }
                }
                MenuAction::ToggleClustered => {
                    self.config.clustered = !self.config.clustered;
                    Update {
                        repaint: true,
                        relayout: true,
                        save_config: true,
                        ..Default::default()
                    }
                }
                MenuAction::ToggleSysChip => {
                    self.config.show_sys_chip = !self.config.show_sys_chip;
                    Update {
                        repaint: true,
                        relayout: true,
                        save_config: true,
                        ..Default::default()
                    }
                }
                MenuAction::ToggleGroupWindows => {
                    self.config.group_windows = !self.config.group_windows;
                    self.regroup();
                    Update {
                        repaint: true,
                        save_config: true,
                        ..Default::default()
                    }
                }
                MenuAction::CycleTheme => {
                    self.config.theme = match self.config.theme {
                        ThemeMode::Translucent => ThemeMode::Solid,
                        ThemeMode::Solid => ThemeMode::Wallpaper,
                        ThemeMode::Wallpaper => ThemeMode::Translucent,
                    };
                    self.refresh_palette(glass_available);
                    Update {
                        repaint: true,
                        sync_glass: true,
                        save_config: true,
                        ..Default::default()
                    }
                }
                MenuAction::ToggleBorder => {
                    self.config.show_border = !self.config.show_border;
                    Update {
                        repaint: true,
                        save_config: true,
                        ..Default::default()
                    }
                }
                MenuAction::ToggleSeconds => {
                    self.config.show_seconds = !self.config.show_seconds;
                    Update {
                        repaint: true,
                        save_config: true,
                        ..Default::default()
                    }
                }
                MenuAction::ToggleShellButtons => {
                    self.config.shell_buttons = !self.config.shell_buttons;
                    Update { sync_shell: true, repaint: true, relayout: true, save_config: true, ..Default::default() }
                }
                MenuAction::Exit => Update { exit: true, ..Default::default() },
                _ => Update::default(),
            },
        }
    }

    /// Menu của thanh. `autostart` đọc thẳng từ Windows vì người dùng có thể đổi trong Task Manager.
    pub fn bar_menu(&self, autostart: bool) -> Vec<MenuItem> {
        let c = &self.config;
        let item = |label: &str, checked, separator_before, action| MenuItem {
            label: label.into(),
            checked,
            danger: action == MenuAction::Exit,
            separator_before,
            key: None,
            action,
        };
        let move_to = if c.edge == Edge::Top { "Chuyển xuống mép dưới" } else { "Chuyển lên mép trên" };
        vec![
            item("Khởi động cùng Windows", Some(autostart), false, MenuAction::ToggleAutostart),
            item("Nút Tìm kiếm, Thông báo", Some(c.shell_buttons), false, MenuAction::ToggleShellButtons),
            item("Gom cửa sổ cùng ứng dụng", Some(c.group_windows), true, MenuAction::ToggleGroupWindows),
            item("CPU / RAM", Some(c.show_sys_chip), false, MenuAction::ToggleSysChip),
            item("Giây trên đồng hồ", Some(c.show_seconds), false, MenuAction::ToggleSeconds),
            item(&format!("Nền: {}", c.theme.label()), None, true, MenuAction::CycleTheme),
            item(move_to, None, false, MenuAction::ToggleEdge),
            item("Tách thành cụm nổi", Some(c.clustered), false, MenuAction::ToggleClustered),
            item("Viền mảnh", Some(c.show_border), false, MenuAction::ToggleBorder),
            item("Mở file cấu hình", None, true, MenuAction::OpenConfig),
            item("Tải lại cấu hình", None, false, MenuAction::ReloadConfig),
            item("Thoát và trả lại taskbar", None, true, MenuAction::Exit),
        ]
    }

    /// Menu chuột phải của cụm mạng, âm lượng, pin.
    pub fn quick_menu() -> Vec<MenuItem> {
        links(&[
            ("Quick Settings của Windows", "ms-actioncenter:controlcenter/&showFooter=true"),
            ("Cài đặt mạng", "ms-settings:network-status"),
            ("Cài đặt âm thanh", "ms-settings:sound"),
            ("Cài đặt nguồn và pin", "ms-settings:powersleep"),
        ])
    }

    /// Menu chuột phải của đồng hồ và nút thông báo.
    pub fn clock_menu() -> Vec<MenuItem> {
        links(&[
            ("Trung tâm thông báo của Windows", "ms-actioncenter:"),
            ("Chỉnh ngày và giờ", "ms-settings:dateandtime"),
            ("Cài đặt thông báo", "ms-settings:notifications"),
        ])
    }

    /// Menu chuột phải của một nút trên dock. Nhóm nhiều cửa sổ chỉ có các lệnh nói rõ áp vào đâu.
    pub fn app_menu(&self, group: &AppGroup) -> Vec<MenuItem> {
        let main = group.main();
        let count = group.windows.len();
        let item = |label: &str, danger, separator_before, action| MenuItem {
            label: label.into(),
            checked: None,
            danger,
            separator_before,
            key: None,
            action,
        };
        let new_window = MenuAction::AppNewInstance(main.hwnd);
        let close = MenuAction::AppClose(main.hwnd);
        if count == 1 {
            let toggle = if main.minimized { "Khôi phục" } else { "Thu nhỏ" };
            return vec![
                item(toggle, false, false, MenuAction::AppToggleMinMax(main.hwnd)),
                item("Phóng to", false, false, MenuAction::AppMaximize(main.hwnd)),
                item("Mở cửa sổ mới", false, false, new_window),
                item("Đóng cửa sổ", true, true, close),
            ];
        }
        let mut items: Vec<MenuItem> = window_items(group).collect();
        items.extend([
            item("Mở cửa sổ mới", false, true, new_window),
            item("Đóng cửa sổ dùng gần nhất", true, true, close),
            item(&format!("Đóng tất cả {count} cửa sổ"), true, false, MenuAction::AppCloseGroup(main.hwnd)),
        ]);
        items
    }

    /// Menu Win+X, cũng là menu chuột phải của nút Start: cùng thứ tự và phím chữ với menu của Windows.
    pub fn quick_links(&self) -> Vec<MenuItem> {
        use MenuAction::{Launch, OpenUri, PowerMenu, Search, ShowDesktop, Terminal};
        let mut items = keyed(&[
            ("Ứng dụng đã cài", 'P', false, OpenUri("ms-settings:appsfeatures")),
            ("Mobility Center", 'B', false, Launch("mblctr.exe")),
            ("Nguồn và pin", 'O', false, OpenUri("ms-settings:powersleep")),
            ("Event Viewer", 'V', false, Launch("eventvwr.msc")),
            ("Thông tin hệ thống", 'Y', false, OpenUri("ms-settings:about")),
            ("Device Manager", 'M', false, Launch("devmgmt.msc")),
            ("Kết nối mạng", 'W', false, OpenUri("ms-settings:network-status")),
            ("Disk Management", 'K', false, Launch("diskmgmt.msc")),
            ("Computer Management", 'G', false, Launch("compmgmt.msc")),
            ("Terminal", 'I', false, Terminal { admin: false }),
            ("Terminal (quản trị)", 'A', false, Terminal { admin: true }),
            ("Task Manager", 'T', true, Launch("taskmgr.exe")),
            ("Cài đặt", 'N', false, OpenUri("ms-settings:")),
            ("File Explorer", 'E', false, Launch("explorer.exe")),
            ("Tìm kiếm", 'S', false, Search),
            ("Run", 'R', false, Launch(RUN_DIALOG)),
            ("Tắt máy hoặc đăng xuất...", 'U', true, PowerMenu),
            ("Màn hình nền", 'D', false, ShowDesktop),
        ]);
        // Mobility Center chỉ chạy được trên máy xách tay.
        if self.status.battery.is_none() {
            items.retain(|m| m.action != Launch("mblctr.exe"));
        }
        items
    }

    pub fn power_menu() -> Vec<MenuItem> {
        use MenuAction::{Power, SignOut};
        keyed(&[
            ("Đăng xuất", 'I', false, SignOut),
            ("Ngủ", 'S', false, Power(PowerKind::Sleep)),
            ("Tắt máy", 'U', false, Power(PowerKind::Shutdown)),
            ("Khởi động lại", 'R', false, Power(PowerKind::Restart)),
        ])
    }

    /// Danh sách chọn cửa sổ cho một nhóm (bấm trái) hoặc cho các nhóm bị tràn (`+N`).
    pub fn window_menu(groups: &[AppGroup]) -> Vec<MenuItem> {
        groups.iter().flat_map(window_items).collect()
    }
}

/// Hộp thoại Run là một mục của Shell, không phải một chương trình.
const RUN_DIALOG: &str = "shell:::{2559a1f3-21d7-11d4-bdaf-00c04f60b9f0}";

/// Các mục có phím chữ chọn nhanh: nhãn, phím, có vạch ngăn phía trên, lệnh.
fn keyed(list: &[(&str, char, bool, MenuAction)]) -> Vec<MenuItem> {
    let item = |&(label, key, separator_before, action): &(&str, char, bool, MenuAction)| MenuItem {
        label: label.into(),
        checked: None,
        danger: false,
        separator_before,
        key: Some(key),
        action,
    };
    list.iter().map(item).collect()
}

/// Mục đầu mở bảng gốc của Windows, các mục sau mở trang cài đặt.
fn links(list: &[(&str, &'static str)]) -> Vec<MenuItem> {
    let item = |(i, &(label, uri)): (usize, &(&str, &'static str))| MenuItem {
        label: label.into(),
        checked: None,
        danger: false,
        separator_before: i == 1,
        key: None,
        action: MenuAction::OpenUri(uri),
    };
    list.iter().enumerate().map(item).collect()
}

fn window_items(group: &AppGroup) -> impl Iterator<Item = MenuItem> + '_ {
    group.windows.iter().map(|w| MenuItem {
        label: w.title.clone(),
        checked: Some(w.active),
        danger: false,
        separator_before: false,
        key: None,
        action: MenuAction::AppActivate(w.hwnd),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(second: u8, ms: u16) -> LocalTime {
        LocalTime {
            year: 2026,
            month: 12,
            day: 29,
            weekday: 2,
            hour: 9,
            minute: 30,
            second,
            millisecond: ms,
        }
    }

    #[test]
    fn unchanged_tick_does_not_request_repaint() {
        let mut st = AppState::new(Config::default(), sample(10, 0), true);
        assert!(st.glass_active);
        assert!(!st.on(Action::Tick(sample(10, 500)), true).repaint);
        assert!(st.on(Action::Tick(sample(11, 0)), true).repaint);
        assert!(!st.on(Action::Hover(None), true).repaint);
        assert!(st.on(Action::Hover(Some(HitTarget::Start)), true).repaint);
        assert!(st.on(Action::MenuCommand(MenuAction::Exit), true).exit);
    }

    #[test]
    fn app_menus_follow_group_size() {
        let win = |hwnd, app: &str| WindowEntry {
            hwnd,
            title: format!("w{hwnd}"),
            app_id: app.into(),
            icon: None,
            active: hwnd == 1,
            minimized: false,
            snap: None,
        };
        let mut st = AppState::new(Config::default(), sample(10, 0), true);
        let list = vec![win(1, "a"), win(2, "a"), win(3, "b")];
        assert!(st.on(Action::SetApps(list.clone()), true).repaint);
        assert!(!st.on(Action::SetApps(list), true).repaint);
        assert_eq!(st.apps.len(), 2);
        let multi = st.apps.iter().find(|g| g.contains(1)).unwrap();
        let single = st.apps.iter().find(|g| g.contains(3)).unwrap();
        assert!(st.app_menu(multi).iter().any(|m| m.action == MenuAction::AppCloseGroup(1)));
        assert_eq!(st.app_menu(single).len(), 4);
        assert!(!st.app_menu(single)[0].separator_before);
        assert_eq!(AppState::window_menu(&st.apps).len(), 3);

        assert!(st.on(Action::MenuCommand(MenuAction::ToggleGroupWindows), true).save_config);
        assert_eq!(st.apps.len(), 3);
    }

    #[test]
    fn dragging_across_an_app_with_many_buttons_settles() {
        let win = |hwnd, app: &str| WindowEntry {
            hwnd,
            title: String::new(),
            app_id: app.into(),
            icon: None,
            active: false,
            minimized: false,
            snap: None,
        };
        let mut st = AppState::new(Config { group_windows: false, ..Config::default() }, sample(10, 0), true);
        let _ = st.on(Action::SetApps(vec![win(4, "b"), win(3, "a"), win(2, "a"), win(1, "a")]), true);
        let order = |st: &AppState| st.apps.iter().map(|g| g.main().hwnd).collect::<Vec<_>>();
        assert_eq!(order(&st), [1, 2, 3, 4]);
        // Giữa chừng thì đứng yên, qua hết các nút của ứng dụng kia mới đổi chỗ.
        assert!(!st.on(Action::MoveApp { hwnd: 4, to: 1 }, true).repaint);
        assert!(st.on(Action::MoveApp { hwnd: 4, to: 0 }, true).repaint);
        assert_eq!(order(&st), [4, 1, 2, 3]);
        assert!(!st.on(Action::MoveApp { hwnd: 4, to: 1 }, true).repaint);
        assert!(st.on(Action::MoveApp { hwnd: 4, to: 3 }, true).repaint);
        assert_eq!(order(&st), [1, 2, 3, 4]);
        // Trong cùng một ứng dụng thì đổi chỗ từng nút.
        assert!(st.on(Action::MoveApp { hwnd: 1, to: 1 }, true).repaint);
        assert_eq!(order(&st), [2, 1, 3, 4]);
    }

    #[test]
    fn shell_settings_resync_from_file() {
        let mut st = AppState::new(Config::default(), sample(10, 0), true);
        assert_eq!(st.bar_menu(true)[0].checked, Some(true));
        assert_eq!(st.bar_menu(false)[0].checked, Some(false));
        let no_tray = Config { show_tray: false, ..Config::default() };
        assert!(st.on(Action::ApplyConfig(no_tray), true).sync_shell);
        assert!(st.on(Action::ApplyConfig(Config::default()), true).sync_shell);
        assert!(!st.on(Action::ApplyConfig(Config::default()), true).sync_shell);
        let toggled = st.on(Action::MenuCommand(MenuAction::ToggleShellButtons), true);
        assert!(toggled.sync_shell && toggled.save_config && !st.config.shell_buttons);
    }

    #[test]
    fn theme_cycle_and_fullscreen_update_glass() {
        let mut st = AppState::new(Config::default(), sample(10, 0), true);
        assert!(st.on(Action::SetFullscreen(true), true).sync_glass);
        assert!(!st.glass_active);
        assert!(st.on(Action::SetFullscreen(false), true).sync_glass);
        assert!(st.glass_active);
        st.on(Action::MenuCommand(MenuAction::CycleTheme), true);
        assert_eq!(st.config.theme, ThemeMode::Solid);
        assert!(!st.glass_active);
    }

    #[test]
    fn device_with_a_battery_chip_leaves_the_tray() {
        let icon = |id, tip: &str| TrayIcon { id, tip: tip.into(), icon: None, promoted: false };
        let mut st = AppState::new(Config::default(), sample(10, 0), true);
        st.on(Action::SetTray(vec![icon(1, "Chuột X\n82%, Last reading: just now"), icon(2, "Zalo")]), true);
        let shown = |st: &AppState| st.tray_icons(false).iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(shown(&st), [1, 2]);

        st.on(Action::SetGadgets(vec![Gadget { name: "Chuột X".into(), percent: 82, ..Default::default() }]), true);
        assert_eq!(shown(&st), [2]);
        assert_eq!(st.tray_id_titled("Chuột X"), Some(1));

        st.on(Action::SetGadgets(Vec::new()), true);
        assert_eq!(shown(&st), [1, 2]);
    }

    #[test]
    fn quick_links_have_distinct_keys() {
        let mut st = AppState::new(Config::default(), sample(10, 0), true);
        st.status.battery = None;
        let has = |items: &[MenuItem], a| items.iter().any(|m| m.action == a);
        assert!(!has(&st.quick_links(), MenuAction::Launch("mblctr.exe")));
        st.status.battery = Some(crate::data::BatteryStatus { percent: 50, charging: false, plugged: false });
        assert!(has(&st.quick_links(), MenuAction::Launch("mblctr.exe")));
        for items in [st.quick_links(), AppState::power_menu()] {
            let mut keys: Vec<char> = items.iter().filter_map(|m| m.key).collect();
            assert_eq!(keys.len(), items.len());
            assert!(keys.iter().all(char::is_ascii_uppercase));
            keys.sort_unstable();
            keys.dedup();
            assert_eq!(keys.len(), items.len());
        }
    }
}
