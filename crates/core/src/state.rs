//! Trạng thái chính và luật cập nhật thuần: dữ liệu không đổi thì không yêu cầu vẽ lại.

use crate::clock::LocalTime;
use crate::color::{Palette, ThemeMode, WallpaperTint};
use crate::config::{Config, Edge};
use crate::data::{MenuAction, MenuItem, QuickStatus, StatusSnapshot, SystemMetrics, TrayIcon, WindowEntry};
use crate::groups::{AppArranger, AppGroup};
use crate::layout::HitTarget;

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
    tray: Vec<TrayIcon>,
    /// Bảng icon khay sau mũi tên đang mở.
    pub tray_open: bool,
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
    SetTray(Vec<TrayIcon>),
    SetTrayOpen(bool),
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
    pub sync_taskbar: bool,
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
            tray: Vec::new(),
            tray_open: false,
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
    pub fn tray_icons(&self, promoted: bool) -> Vec<TrayIcon> {
        self.tray.iter().filter(|t| t.promoted == promoted).cloned().collect()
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
                let apps = self.arranger.arrange(windows, self.config.group_windows);
                let changed = self.apps != apps;
                if changed {
                    self.apps = apps;
                }
                Update { repaint: changed, ..Default::default() }
            }
            Action::MoveApp { hwnd, to } => {
                let from = self.apps.iter().position(|g| g.contains(hwnd));
                let moved = from.is_some_and(|f| f != to) && to < self.apps.len();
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
            Action::SetTray(tray) => {
                let changed = self.tray != tray;
                self.tray = tray;
                Update { repaint: changed, ..Default::default() }
            }
            Action::SetTrayOpen(open) => {
                let changed = std::mem::replace(&mut self.tray_open, open) != open;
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
                let sync_taskbar = self.config.hide_windows_taskbar != cfg.hide_windows_taskbar;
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
                    sync_taskbar,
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
                MenuAction::ToggleMotion => {
                    self.config.smooth_motion = !self.config.smooth_motion;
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
                MenuAction::ToggleHideTaskbar => {
                    self.config.hide_windows_taskbar = !self.config.hide_windows_taskbar;
                    Update {
                        sync_taskbar: true,
                        sync_appbar: true,
                        save_config: true,
                        ..Default::default()
                    }
                }
                MenuAction::ToggleCustomStart => {
                    self.config.custom_start_menu = !self.config.custom_start_menu;
                    Update {
                        sync_taskbar: true,
                        save_config: true,
                        ..Default::default()
                    }
                }
                MenuAction::Exit => Update { exit: true, ..Default::default() },
                _ => Update::default(),
            },
        }
    }

    pub fn bar_menu(&self) -> Vec<MenuItem> {
        let c = &self.config;
        let item = |label: &str, checked, separator_before, action| MenuItem {
            label: label.into(),
            checked,
            danger: action == MenuAction::Exit,
            separator_before,
            action,
        };
        let move_to = if c.edge == Edge::Top { "Chuyển xuống mép dưới" } else { "Chuyển lên mép trên" };
        vec![
            item(&format!("Nền: {}", c.theme.label()), None, false, MenuAction::CycleTheme),
            item(move_to, None, false, MenuAction::ToggleEdge),
            item("Tách thành cụm nổi", Some(c.clustered), true, MenuAction::ToggleClustered),
            item("Viền mảnh", Some(c.show_border), false, MenuAction::ToggleBorder),
            item("Chuyển động êm", Some(c.smooth_motion), false, MenuAction::ToggleMotion),
            item("CPU / RAM", Some(c.show_sys_chip), true, MenuAction::ToggleSysChip),
            item("Giây trên đồng hồ", Some(c.show_seconds), false, MenuAction::ToggleSeconds),
            item("Gom cửa sổ cùng ứng dụng", Some(c.group_windows), false, MenuAction::ToggleGroupWindows),
            item("Ẩn taskbar Windows", Some(c.hide_windows_taskbar), true, MenuAction::ToggleHideTaskbar),
            item("Start Menu riêng", Some(c.custom_start_menu), false, MenuAction::ToggleCustomStart),
            item("Mở file cấu hình", None, true, MenuAction::OpenConfig),
            item("Tải lại cấu hình", None, false, MenuAction::ReloadConfig),
            item("Thoát và trả lại taskbar", None, true, MenuAction::Exit),
        ]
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

    /// Danh sách chọn cửa sổ cho một nhóm (bấm trái) hoặc cho các nhóm bị tràn (`+N`).
    pub fn window_menu(groups: &[AppGroup]) -> Vec<MenuItem> {
        groups.iter().flat_map(window_items).collect()
    }
}

fn window_items(group: &AppGroup) -> impl Iterator<Item = MenuItem> + '_ {
    group.windows.iter().map(|w| MenuItem {
        label: w.title.clone(),
        checked: Some(w.active),
        danger: false,
        separator_before: false,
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
}
