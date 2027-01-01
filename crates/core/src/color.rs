//! Màu sắc RGBA, chất liệu Translucent, trích màu từ hình nền và kiểm tra tương phản WCAG 2.1.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    /// `0.0` là trong suốt, `1.0` là đặc hoàn toàn.
    pub a: f32,
}

impl Color {
    pub const fn rgb(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xFF) as u8,
            g: ((hex >> 8) & 0xFF) as u8,
            b: (hex & 0xFF) as u8,
            a: 1.0,
        }
    }

    pub const fn alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }
}

pub const WHITE: Color = Color::rgb(0xFFFFFF);

/// Chế độ nền giao diện.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeMode {
    /// Kính mờ trong suốt (`HostBackdropBrush` + Gaussian Blur + lớp phủ tối).
    #[default]
    Translucent,
    /// Gần như không có nền: thấy rõ hình nền, chữ có bóng đổ để vẫn đọc được.
    Clear,
    /// Nền màu đặc tối, nhẹ tài nguyên nhất.
    Solid,
    /// Nền tối pha tông màu lấy từ hình nền màn hình chính.
    Wallpaper,
}

impl ThemeMode {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Translucent => "translucent",
            Self::Clear => "clear",
            Self::Solid => "solid",
            Self::Wallpaper => "wallpaper",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Translucent => "Trong mờ",
            Self::Clear => "Trong suốt",
            Self::Solid => "Màu đơn",
            Self::Wallpaper => "Theo hình nền",
        }
    }

    /// Chế độ cần kính mờ của Windows, ít nhất là cho menu và các bảng.
    pub const fn uses_glass(self) -> bool {
        matches!(self, Self::Translucent | Self::Clear)
    }

    /// Chế độ kế tiếp khi bấm mục "Nền" trong menu.
    pub const fn next(self) -> Self {
        match self {
            Self::Translucent => Self::Clear,
            Self::Clear => Self::Solid,
            Self::Solid => Self::Wallpaper,
            Self::Wallpaper => Self::Translucent,
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "translucent" | "transculation" | "glass" | "frosted" => Some(Self::Translucent),
            "clear" | "transparent" => Some(Self::Clear),
            "solid" => Some(Self::Solid),
            "wallpaper" => Some(Self::Wallpaper),
            _ => None,
        }
    }
}

/// Bảng màu đang hoạt động sau khi ghép theme và màu nhấn từ hình nền.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub background: Color,
    /// Nền của menu và mọi bảng: cùng màu với thanh để trông là một.
    pub panel: Color,
    pub border: Color,
    pub divider: Color,
    pub hover: Color,
    pub active_bg: Color,
    pub text: Color,
    pub muted: Color,
    pub accent: Color,
    pub close_hover: Color,
}

impl Default for Palette {
    fn default() -> Self {
        Self::for_mode(ThemeMode::Translucent, None, 0.56, false)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WallpaperTint {
    pub deep: Color,
    pub accent: Color,
}

/// Lớp phủ còn lại của chế độ trong suốt.
const CLEAR_OPACITY: f32 = 0.12;
/// Phần trong suốt của thanh được phủ thêm khi làm nền cho bảng.
const PANEL_EXTRA: f32 = 0.40;

impl Palette {
    pub fn for_mode(
        mode: ThemeMode,
        tint: Option<WallpaperTint>,
        glass_opacity: f32,
        glass_active: bool,
    ) -> Self {
        let opacity = glass_opacity.clamp(0.25, 0.95);
        let fallback_accent = Color::rgb(0x6CB6FF);
        let raw_accent = tint.map_or(fallback_accent, |t| t.accent);

        let background = match mode {
            ThemeMode::Translucent | ThemeMode::Clear => {
                // Không có kính mờ thì chữ của cửa sổ nằm dưới lọt qua nguyên nét, nên phải phủ gần kín.
                Color::rgb(0x0E1116).alpha(match (glass_active, mode) {
                    (false, _) => 0.95,
                    (true, ThemeMode::Clear) => CLEAR_OPACITY,
                    (true, _) => opacity,
                })
            }
            ThemeMode::Solid => Color::rgb(0x14161A),
            ThemeMode::Wallpaper => match tint {
                Some(t) => clamp_bg(t.deep),
                None => Color::rgb(0x12151C),
            },
        };

        // Thanh nằm ở mép màn hình, các bảng trải lên vùng hình nền thường sáng hơn: phủ dày thêm thì sắc độ mới
        // bằng nhau và chữ dễ đọc.
        let panel = background.alpha(background.a + (1.0 - background.a) * PANEL_EXTRA);

        let accent = clamp_accent(raw_accent, background.alpha(1.0));

        Self {
            background,
            panel,
            border: WHITE.alpha(0.12),
            divider: WHITE.alpha(0.10),
            hover: WHITE.alpha(0.09),
            active_bg: WHITE.alpha(0.13),
            text: Color::rgb(0xF5F7FA),
            // Không có nền tối đỡ phía sau thì chữ phụ cũng phải gần trắng mới đọc được.
            muted: Color::rgb(if matches!(mode, ThemeMode::Clear) { 0xDCE1EA } else { 0xAEB6C4 }),
            accent,
            close_hover: Color::rgb(0xC93C37),
        }
    }
}

fn srgb_to_linear(v: u8) -> f32 {
    let s = f32::from(v) / 255.0;
    if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
}

pub fn luminance(c: Color) -> f32 {
    0.2126 * srgb_to_linear(c.r) + 0.7152 * srgb_to_linear(c.g) + 0.0722 * srgb_to_linear(c.b)
}

pub fn contrast_ratio(a: Color, b: Color) -> f32 {
    let la = luminance(a);
    let lb = luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

pub fn clamp_bg(c: Color) -> Color {
    let opaque = c.alpha(1.0);
    if contrast_ratio(WHITE, opaque) >= 4.5 {
        return opaque;
    }
    let (h, s, l) = rgb_to_hsl(opaque.r, opaque.g, opaque.b);
    let (mut lo, mut hi) = (0.0_f32, l);
    for _ in 0..16 {
        let mid = (lo + hi) * 0.5;
        if contrast_ratio(WHITE, hsl_to_color(h, s, mid)) >= 4.5 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    hsl_to_color(h, s, lo)
}

pub fn clamp_accent(accent: Color, bg: Color) -> Color {
    let opaque = accent.alpha(1.0);
    if contrast_ratio(opaque, bg) >= 3.0 {
        return opaque;
    }
    let (h, s, l) = rgb_to_hsl(opaque.r, opaque.g, opaque.b);
    let (mut lo, mut hi) = (l, 0.94_f32);
    for _ in 0..16 {
        let mid = (lo + hi) * 0.5;
        if contrast_ratio(hsl_to_color(h, s, mid), bg) >= 3.0 {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    hsl_to_color(h, s, hi)
}

/// Trích màu nhấn và nền tối từ ảnh BGRA thu nhỏ (cùng thuật toán 18 bin hue 20° như Pilune).
pub fn tint_from_bgra(w: u32, h: u32, px: &[u8]) -> Option<WallpaperTint> {
    let expected = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    if w == 0 || h == 0 || px.len() < expected {
        return None;
    }
    const BINS: usize = 18;
    let sw = w.min(32);
    let sh = h.min(18);
    let mut bins = [(0.0f32, 0.0f32, 0.0f32, 0.0f32); BINS];
    let (mut opaque, mut chromatic) = (0u32, 0u32);

    for iy in 0..sh {
        let y = ((u64::from(iy) * u64::from(h) + u64::from(h) / 2) / u64::from(sh)).min(u64::from(h - 1)) as usize;
        for ix in 0..sw {
            let x = ((u64::from(ix) * u64::from(w) + u64::from(w) / 2) / u64::from(sw)).min(u64::from(w - 1)) as usize;
            let i = (y * w as usize + x) * 4;
            let (b, g, r, a) = (px[i], px[i + 1], px[i + 2], px[i + 3]);
            if a == 0 {
                continue;
            }
            opaque += 1;
            let chroma = r.max(g).max(b) - r.min(g).min(b);
            let (hue, sat, light) = rgb_to_hsl(r, g, b);
            if chroma < 10 || !(0.06..=0.94).contains(&light) {
                continue;
            }
            chromatic += 1;
            let bi = ((hue / (360.0 / BINS as f32)) as usize) % BINS;
            let rad = hue.to_radians();
            bins[bi].0 += 1.0;
            bins[bi].1 += rad.cos();
            bins[bi].2 += rad.sin();
            bins[bi].3 += sat;
        }
    }

    if opaque == 0 || chromatic * 20 < opaque {
        return None;
    }

    let mut best = 0;
    let mut best_score = -1.0f32;
    for i in 0..BINS {
        let prev = (i + BINS - 1) % BINS;
        let next = (i + 1) % BINS;
        let score = bins[i].0 + 0.5 * bins[prev].0 + 0.5 * bins[next].0;
        if score > best_score {
            best_score = score;
            best = i;
        }
    }
    let prev = (best + BINS - 1) % BINS;
    let next = (best + 1) % BINS;
    let weight = bins[best].0 + 0.5 * bins[prev].0 + 0.5 * bins[next].0;
    let sx = bins[best].1 + 0.5 * bins[prev].1 + 0.5 * bins[next].1;
    let sy = bins[best].2 + 0.5 * bins[prev].2 + 0.5 * bins[next].2;
    let s_sum = bins[best].3 + 0.5 * bins[prev].3 + 0.5 * bins[next].3;

    let hue = sy.atan2(sx).to_degrees().rem_euclid(360.0);
    let sat = ((s_sum / weight) * 1.45).clamp(0.48, 0.62);
    Some(WallpaperTint {
        deep: hsl_to_color(hue, 0.40, 0.08),
        accent: hsl_to_color(hue, sat, 0.68),
    })
}

fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let (r, g, b) = (f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0);
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    let d = mx - mn;
    let l = (mx + mn) * 0.5;
    if d == 0.0 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if (mx - r).abs() < f32::EPSILON {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (mx - g).abs() < f32::EPSILON {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    ((h * 60.0).rem_euclid(360.0), s, l)
}

fn hsl_to_color(h: f32, s: f32, l: f32) -> Color {
    let h = h.rem_euclid(360.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c * 0.5;
    let (r, g, b) = match h as u32 {
        0..60 => (c, x, 0.0),
        60..120 => (x, c, 0.0),
        120..180 => (0.0, c, x),
        180..240 => (0.0, x, c),
        240..300 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to_u8 = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    Color { r: to_u8(r), g: to_u8(g), b: to_u8(b), a: 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_wcag_contrast_and_extracts_wallpaper_hue() {
        let clamped = clamp_bg(Color::rgb(0xEEEEEE));
        assert!(contrast_ratio(WHITE, clamped) >= 4.5);

        let bg = Color::rgb(0x10131A);
        let ac = clamp_accent(Color::rgb(0x1A2030), bg);
        assert!(contrast_ratio(ac, bg) >= 3.0);

        // Ảnh xanh dương đậm BGRA.
        let px = [220u8, 120, 30, 255].repeat(16 * 16);
        let tint = tint_from_bgra(16, 16, &px).expect("phải lấy được màu");
        assert!(tint.accent.b > tint.accent.r);
    }

    #[test]
    fn translucent_mode_accepts_spelling_variants() {
        assert_eq!(ThemeMode::parse("translucent"), Some(ThemeMode::Translucent));
        assert_eq!(ThemeMode::parse("Transculation"), Some(ThemeMode::Translucent));
        assert_eq!(ThemeMode::parse("solid"), Some(ThemeMode::Solid));
    }

    #[test]
    fn modes_round_trip_and_panels_share_the_bar_colour() {
        let mut mode = ThemeMode::default();
        for _ in 0..4 {
            assert_eq!(ThemeMode::parse(mode.key()), Some(mode));
            for glass in [true, false] {
                let p = Palette::for_mode(mode, None, 0.56, glass);
                assert_eq!(p.panel.alpha(1.0), p.background.alpha(1.0));
                assert!(p.panel.a >= p.background.a && p.panel.a <= 1.0);
            }
            mode = mode.next();
        }
        assert_eq!(mode, ThemeMode::default());
        let bar = |mode| Palette::for_mode(mode, None, 0.56, true).background.a;
        assert!(bar(ThemeMode::Clear) < bar(ThemeMode::Translucent));
    }
}
