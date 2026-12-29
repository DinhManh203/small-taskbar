//! Trạng thái chính và luật cập nhật thuần: dữ liệu không đổi thì không yêu cầu vẽ lại.

use crate::clock::LocalTime;
use crate::color::{Palette, ThemeMode, WallpaperTint};
use crate::config::{Config, Edge};
use crate::data::{MenuAction, MenuItem, StatusSnapshot, WindowEntry};
use crate::layout::HitTarget;

#[derive(Clone, Debug, PartialEq)]
pub struct AppState {
    pub config: Config,
    pub time_text: String,
    pub date_text: String,
    pub apps: Vec<WindowEntry>,
    pub status: StatusSnapshot,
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
    SetStatus(StatusSnapshot),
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
            time_text: now.format_time(config.show_seconds),
            date_text: now.format_date(),
            config,
            apps: Vec::new(),
            status: StatusSnapshot::default(),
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

    pub fn on(&mut self, action: Action, glass_available: bool) -> Update {
        match action {
            Action::Tick(now) => {
                let next_time = now.format_time(self.config.show_seconds);
                let next_date = now.format_date();
                let changed = next_time != self.time_text || next_date != self.date_text;
                if changed {
                    self.time_text = next_time;
                    self.date_text = next_date;
                }
                Update { repaint: changed, ..Default::default() }
            }
            Action::SetApps(apps) => {
                let changed = self.apps != apps;
                if changed {
                    self.apps = apps;
                }
                Update { repaint: changed, ..Default::default() }
            }
            Action::SetStatus(status) => {
                let changed = self.status != status;
                if changed {
                    self.status = status;
                }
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
        vec![
            MenuItem {
                label: if self.config.edge == Edge::Top {
                    "Chuyển xuống mép dưới".into()
                } else {
                    "Chuyển lên mép trên".into()
                },
                checked: None,
                danger: false,
                separator_before: false,
                action: MenuAction::ToggleEdge,
            },
            MenuItem {
                label: format!("Nền: {}", self.config.theme.label()),
                checked: None,
                danger: false,
                separator_before: false,
                action: MenuAction::CycleTheme,
            },
            MenuItem {
                label: "Viền mảnh 1 px".into(),
                checked: Some(self.config.show_border),
                danger: false,
                separator_before: false,
                action: MenuAction::ToggleBorder,
            },
            MenuItem {
                label: "Hiện giây đồng hồ".into(),
                checked: Some(self.config.show_seconds),
                danger: false,
                separator_before: false,
                action: MenuAction::ToggleSeconds,
            },
            MenuItem {
                label: "Ẩn taskbar Windows".into(),
                checked: Some(self.config.hide_windows_taskbar),
                danger: false,
                separator_before: true,
                action: MenuAction::ToggleHideTaskbar,
            },
            MenuItem {
                label: "Start Menu riêng (TaskbarUI)".into(),
                checked: Some(self.config.custom_start_menu),
                danger: false,
                separator_before: false,
                action: MenuAction::ToggleCustomStart,
            },
            MenuItem {
                label: "Mở config.toml".into(),
                checked: None,
                danger: false,
                separator_before: true,
                action: MenuAction::OpenConfig,
            },
            MenuItem {
                label: "Tải lại cấu hình".into(),
                checked: None,
                danger: false,
                separator_before: false,
                action: MenuAction::ReloadConfig,
            },
            MenuItem {
                label: "Thoát & trả lại taskbar".into(),
                checked: None,
                danger: true,
                separator_before: true,
                action: MenuAction::Exit,
            },
        ]
    }

    pub fn app_menu(&self, hwnd: isize, minimized: bool) -> Vec<MenuItem> {
        vec![
            MenuItem {
                label: if minimized { "Khôi phục" } else { "Thu nhỏ" }.into(),
                checked: None,
                danger: false,
                separator_before: false,
                action: MenuAction::AppToggleMinMax(hwnd),
            },
            MenuItem {
                label: "Phóng to".into(),
                checked: None,
                danger: false,
                separator_before: false,
                action: MenuAction::AppMaximize(hwnd),
            },
            MenuItem {
                label: "Mở cửa sổ mới".into(),
                checked: None,
                danger: false,
                separator_before: false,
                action: MenuAction::AppNewInstance(hwnd),
            },
            MenuItem {
                label: "Đóng cửa sổ".into(),
                checked: None,
                danger: true,
                separator_before: true,
                action: MenuAction::AppClose(hwnd),
            },
        ]
    }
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
