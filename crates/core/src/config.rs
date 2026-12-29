//! Cấu hình thanh nổi, bộ đọc/ghi `config.toml` tối giản (không phụ thuộc crate ngoài)
//! và hàm tính vùng chừa chỗ (AppBar) thuần Rust.

use crate::color::ThemeMode;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Edge {
    #[default]
    Top,
    Bottom,
}

impl Edge {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "top" => Some(Self::Top),
            "bottom" => Some(Self::Bottom),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub edge: Edge,
    /// Trải rộng toàn màn hình (`mon_w - 2 * gap`). `false` dùng `width` cố định.
    pub full_width: bool,
    /// Chiều rộng logic (DIP) khi `full_width = false`.
    pub width: f32,
    /// Chiều cao logic (DIP) ở tỉ lệ 100%.
    pub height: f32,
    /// Khoảng cách nổi so với mép màn hình (DIP).
    pub gap: f32,
    /// Khoảng thoáng giữa thanh và cửa sổ phóng to (DIP).
    pub apron: f32,
    /// Bán kính bo góc (DIP). Mặc định theo yêu cầu: `4.0 px`.
    pub radius: f32,
    /// Hiện viền ngoài 1 px vật lý. Mặc định `false` (không viền).
    pub show_border: bool,
    /// Đăng ký AppBar để chừa vùng làm việc cho thanh.
    pub reserve_space: bool,
    /// Ẩn taskbar Windows an toàn (kèm `guard.json` + tiến trình canh chừng + `--restore`).
    pub hide_windows_taskbar: bool,
    /// Hiển thị giây trên đồng hồ.
    pub show_seconds: bool,
    /// Dáng cụm nổi kiểu Pilune (3 đảo 4 px tách nhau) thay vì một dải liền.
    pub clustered: bool,
    /// Hiện cụm nhỏ đo CPU / RAM ở góc trái thanh.
    pub show_sys_chip: bool,
    /// Gom các cửa sổ cùng ứng dụng vào một nút trên dock.
    pub group_windows: bool,
    /// Hiện tên cạnh icon ứng dụng trên thanh khi đủ chỗ.
    pub app_labels: bool,
    /// Hiện icon ứng dụng chạy nền (khay hệ thống) ở góc phải khi taskbar Windows đang ẩn.
    pub show_tray: bool,
    /// Chế độ nền giao diện. Mặc định `Translucent` (kính mờ trong suốt).
    pub theme: ThemeMode,
    /// Độ mờ Gaussian Blur (DIP) cho nền Translucent (`1.0..=48.0`).
    pub glass_blur: f32,
    /// Độ đục lớp phủ tối lên kính mờ (`0.25..=0.95`).
    pub glass_opacity: f32,
    /// Tự lấy màu nhấn theo hình nền màn hình chính.
    pub follow_wallpaper_accent: bool,
    /// Phím tắt toàn cục `Win+1..9` khi taskbar Windows đang ẩn.
    pub enable_hotkeys: bool,
    /// Dùng Start Menu riêng của TaskbarUI (bo góc 4 px, không viền, Translucent).
    pub custom_start_menu: bool,
    /// Start Menu hiện mọi ứng dụng trên máy; tắt thì chỉ hiện ứng dụng có sẵn của Windows.
    pub start_all_apps: bool,
    /// Kiểu chuyển động êm (không nảy quá đích) thay vì lò xo nảy nhẹ.
    pub smooth_motion: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            edge: Edge::Top,
            full_width: true,
            width: 960.0,
            height: 40.0,
            gap: 6.0,
            apron: 4.0,
            radius: 4.0,
            show_border: false,
            reserve_space: true,
            hide_windows_taskbar: true,
            show_seconds: true,
            clustered: true,
            show_sys_chip: true,
            group_windows: true,
            app_labels: false,
            show_tray: true,
            theme: ThemeMode::Translucent,
            glass_blur: 20.0,
            glass_opacity: 0.56,
            follow_wallpaper_accent: true,
            enable_hotkeys: true,
            custom_start_menu: true,
            start_all_apps: false,
            smooth_motion: false,
        }
    }
}

impl Config {
    pub fn reserved_height(&self) -> f32 {
        self.height + self.gap + self.apron
    }

    pub fn reserved_height_px(&self, scale: f32) -> i32 {
        let s = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
        (self.reserved_height() * s).round().max(1.0) as i32
    }

    pub fn bar_y_in_band(&self, band_top: i32, band_bottom: i32, scale: f32) -> i32 {
        let s = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
        let gap_px = (self.gap * s).round() as i32;
        let phys_h = (self.height * s).round().max(1.0) as i32;
        match self.edge {
            Edge::Top => band_top + gap_px,
            Edge::Bottom => band_bottom - phys_h - gap_px,
        }
    }

    pub fn effective_width(&self, mon_logical_w: f32) -> f32 {
        if self.full_width {
            (mon_logical_w - self.gap * 2.0).max(320.0)
        } else {
            self.width.clamp(320.0, (mon_logical_w - self.gap * 2.0).max(320.0))
        }
    }

    /// Đọc file cấu hình TOML đơn giản (`[section]`, `key = value`, `# comment`).
    /// Giá trị lỗi sẽ giữ mặc định thay vì làm ứng dụng thoát.
    pub fn parse_toml(input: &str) -> Self {
        let mut cfg = Self::default();
        let mut section = String::new();
        for raw_line in input.lines() {
            let line = raw_line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = rest.trim().to_ascii_lowercase();
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().trim_matches('"').trim_matches('\'');
            match (section.as_str(), key.as_str()) {
                ("bar", "edge") => {
                    if let Some(e) = Edge::parse(val) {
                        cfg.edge = e;
                    }
                }
                ("bar", "full_width") => parse_bool(val, &mut cfg.full_width),
                ("bar", "width") => parse_f32(val, 320.0, 4000.0, &mut cfg.width),
                ("bar", "height") => parse_f32(val, 28.0, 72.0, &mut cfg.height),
                ("bar", "gap") => parse_f32(val, 0.0, 32.0, &mut cfg.gap),
                ("bar", "apron") => parse_f32(val, 0.0, 24.0, &mut cfg.apron),
                ("bar", "radius") => parse_f32(val, 0.0, 24.0, &mut cfg.radius),
                ("bar", "show_border") => parse_bool(val, &mut cfg.show_border),
                ("bar", "reserve_space") => parse_bool(val, &mut cfg.reserve_space),
                ("bar", "hide_windows_taskbar") => parse_bool(val, &mut cfg.hide_windows_taskbar),
                ("bar", "show_seconds") => parse_bool(val, &mut cfg.show_seconds),
                ("bar", "clustered") => parse_bool(val, &mut cfg.clustered),
                ("bar", "show_sys_chip") => parse_bool(val, &mut cfg.show_sys_chip),
                ("bar", "group_windows") => parse_bool(val, &mut cfg.group_windows),
                ("bar", "app_labels") => parse_bool(val, &mut cfg.app_labels),
                ("bar", "show_tray") => parse_bool(val, &mut cfg.show_tray),
                ("behavior", "start_all_apps") => parse_bool(val, &mut cfg.start_all_apps),
                ("theme", "mode") | ("appearance", "theme") => {
                    if let Some(t) = ThemeMode::parse(val) {
                        cfg.theme = t;
                    }
                }
                ("theme", "glass_blur") => parse_f32(val, 1.0, 48.0, &mut cfg.glass_blur),
                ("theme", "glass_opacity") => parse_f32(val, 0.25, 0.95, &mut cfg.glass_opacity),
                ("theme", "follow_wallpaper_accent") => {
                    parse_bool(val, &mut cfg.follow_wallpaper_accent)
                }
                ("behavior", "enable_hotkeys") => parse_bool(val, &mut cfg.enable_hotkeys),
                ("behavior", "custom_start_menu") => parse_bool(val, &mut cfg.custom_start_menu),
                ("behavior", "smooth_motion") => parse_bool(val, &mut cfg.smooth_motion),
                _ => {}
            }
        }
        cfg
    }

    pub fn to_toml(&self) -> String {
        format!(
            "# Cấu hình TaskbarUI — chỉnh sửa xong bấm chuột phải vào thanh -> Tải lại cấu hình.\n\
             [bar]\n\
             edge = \"{}\"\n\
             full_width = {}\n\
             width = {:.0}\n\
             height = {:.0}\n\
             gap = {:.0}\n\
             apron = {:.0}\n\
             radius = {:.0}\n\
             show_border = {}\n\
             reserve_space = {}\n\
             hide_windows_taskbar = {}\n\
             show_seconds = {}\n\
             clustered = {}\n\
             show_sys_chip = {}\n\
             group_windows = {}\n\
             app_labels = {}\n\
             show_tray = {}\n\
             \n\
             [theme]\n\
             # translucent | solid | wallpaper\n\
             mode = \"{}\"\n\
             glass_blur = {:.1}\n\
             glass_opacity = {:.2}\n\
             follow_wallpaper_accent = {}\n\
             \n\
             [behavior]\n\
             enable_hotkeys = {}\n\
             custom_start_menu = {}\n\
             start_all_apps = {}\n\
             smooth_motion = {}\n",
            self.edge.key(),
            self.full_width,
            self.width,
            self.height,
            self.gap,
            self.apron,
            self.radius,
            self.show_border,
            self.reserve_space,
            self.hide_windows_taskbar,
            self.show_seconds,
            self.clustered,
            self.show_sys_chip,
            self.group_windows,
            self.app_labels,
            self.show_tray,
            self.theme.key(),
            self.glass_blur,
            self.glass_opacity,
            self.follow_wallpaper_accent,
            self.enable_hotkeys,
            self.custom_start_menu,
            self.start_all_apps,
            self.smooth_motion,
        )
    }
}

fn parse_bool(s: &str, out: &mut bool) {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" => *out = true,
        "false" => *out = false,
        _ => {}
    }
}

fn parse_f32(s: &str, min: f32, max: f32, out: &mut f32) {
    if let Ok(v) = s.trim().parse::<f32>()
        && v.is_finite()
    {
        *out = v.clamp(min, max);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_reserved_band_and_bar_y_for_top_and_bottom() {
        let top = Config::default();
        assert_eq!(top.radius, 4.0);
        assert!(!top.show_border);
        assert_eq!(top.theme, ThemeMode::Translucent);
        assert_eq!(top.reserved_height(), 50.0);
        assert_eq!(top.reserved_height_px(1.0), 50);
        assert_eq!(top.reserved_height_px(1.25), 63);
        assert_eq!(top.bar_y_in_band(0, 50, 1.0), 6);
        assert_eq!(top.bar_y_in_band(0, 63, 1.25), 8);

        let bottom = Config {
            edge: Edge::Bottom,
            ..Config::default()
        };
        assert_eq!(bottom.bar_y_in_band(982, 1032, 1.0), 986);
    }

    #[test]
    fn toml_round_trip_preserves_values_and_clamps_bad_input() {
        let orig = Config {
            edge: Edge::Bottom,
            full_width: false,
            width: 1100.0,
            height: 44.0,
            gap: 8.0,
            radius: 4.0,
            show_border: false,
            group_windows: false,
            app_labels: true,
            show_tray: false,
            start_all_apps: true,
            theme: ThemeMode::Translucent,
            glass_blur: 24.0,
            glass_opacity: 0.62,
            ..Config::default()
        };
        let parsed = Config::parse_toml(&orig.to_toml());
        assert_eq!(parsed, orig);

        let bad = "[bar]\nradius = 999\ngap = -5\n[theme]\nmode = \"transculation\"\n";
        let clamped = Config::parse_toml(bad);
        assert_eq!(clamped.radius, 24.0);
        assert_eq!(clamped.gap, 0.0);
        assert_eq!(clamped.theme, ThemeMode::Translucent);
    }
}
