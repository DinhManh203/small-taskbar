//! Hai bảng bật lên ở góc phải, theo bố cục Windows 11 nhưng gọn hơn:
//! điều khiển nhanh (ô Wi-Fi/Bluetooth/..., độ sáng, âm lượng) và lịch tháng.

use std::cell::{Cell, RefCell};
use std::mem::size_of;
use std::rc::Rc;
use std::time::{Duration, Instant};

use taskbar_core::clock::LocalTime;
use taskbar_core::color::{Color, Palette};
use taskbar_core::data::{QuickStatus, RadioKind, RadioStatus, StatusSnapshot};
use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionDrawingSurface, CompositionGeometricClip, CompositionRoundedRectangleGeometry,
    CompositionStretch, CompositionSurfaceBrush, Compositor, ContainerVisual, SpriteVisual,
};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ELLIPSE, D2D1_ROUNDED_RECT, ID2D1Brush, ID2D1RenderTarget,
};
use windows::Win32::Graphics::Gdi::{CreateRectRgn, CreateRoundRectRgn, DeleteObject, HBRUSH, SetWindowRgn};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW, GetWindowRect,
    HWND_TOPMOST, IDC_ARROW, IDC_HAND, LoadCursorW, RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOZORDER,
    SetCursor, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, WA_INACTIVE,
    WM_ACTIVATE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_NCDESTROY, WM_SETCURSOR, WNDCLASSEXW, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{Interface, PCWSTR, w};

use crate::glass::{self, GlassBrush};
use crate::{glyph, icons};
use crate::painter::WarpPainter;
use crate::spring;
use crate::text::TextEngine;

const CC_CLASS: PCWSTR = w!("TaskbarUiControlCenter");
const WM_MOUSELEAVE: u32 = 0x02A3;

const CC_W: f32 = 304.0;
const PAD: f32 = 20.0;
const INNER_W: f32 = CC_W - PAD * 2.0;

const COLS: usize = 3;
const TILE_W: f32 = (INNER_W - TILE_GAP * 2.0) / COLS as f32;
const TILE_H: f32 = 36.0;
const TILE_GAP: f32 = 10.0;
const TILE_PITCH: f32 = 68.0;
const SLIDERS_Y: f32 = PAD + TILE_PITCH * 2.0 + 8.0;
const SLIDER_H: f32 = 34.0;
const FOOTER_H: f32 = 40.0;
const FOOTER_BTN: f32 = 30.0;

const CAL_HEAD_H: f32 = 72.0;
const CAL_DAYS_H: f32 = 26.0;
const CAL_ROW_H: f32 = 32.0;

/// Bảng đang hiện trong cửa sổ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Quick,
    Calendar,
}

struct Tile {
    icon: &'static str,
    label: &'static str,
    /// Ô bật/tắt bộ thu phát; các ô còn lại mở trang cài đặt tương ứng.
    radio: Option<RadioKind>,
    /// Trang cài đặt sau mũi tên `>`; rỗng nếu ô không có mũi tên.
    page: &'static str,
}

const fn tile(icon: &'static str, label: &'static str, radio: Option<RadioKind>, page: &'static str) -> Tile {
    Tile { icon, label, radio, page }
}

const TILES: [Tile; 6] = [
    tile(glyph::WIFI, "Wi-Fi", Some(RadioKind::Wifi), "ms-settings:network-wifi"),
    tile(glyph::BLUETOOTH, "Bluetooth", Some(RadioKind::Bluetooth), "ms-settings:bluetooth"),
    tile(glyph::AIRPLANE, "Chế độ máy bay", None, "ms-settings:network-airplanemode"),
    tile(glyph::ACCESSIBILITY, "Trợ năng", None, "ms-settings:easeofaccess"),
    tile(glyph::BATTERY, "Nguồn và pin", None, "ms-settings:powersleep"),
    tile(glyph::CAPTIONS, "Phụ đề trực tiếp", None, ""),
];

#[derive(Clone, Copy, Debug)]
pub struct ControlStyle {
    pub palette: Palette,
    pub show_border: bool,
    pub smooth_motion: bool,
    pub radius: f32,
    pub glass_on: bool,
    pub blur_sigma: f32,
    pub scale: f32,
    pub now: LocalTime,
    pub status: StatusSnapshot,
    pub quick: QuickStatus,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ControlAction {
    ToggleMute,
    SetVolume(f32),
    SetBrightness(u8),
    SetRadio(RadioKind, bool),
    ToggleLiveCaptions,
    /// Mở một trang `ms-settings:`.
    OpenSettings(&'static str),
    OpenBarMenu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slider {
    Brightness,
    Volume,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CcHit {
    Tile(usize),
    /// Nửa phải có mũi tên `>` của ô bật/tắt.
    TilePage(usize),
    Slider(Slider),
    Mute,
    SoundPage,
    BarMenu,
    Settings,
    None,
}

struct CcInner {
    hwnd: HWND,
    compositor: Compositor,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    clip_geom: CompositionRoundedRectangleGeometry,
    clip: CompositionGeometricClip,
    glass_visual: SpriteVisual,
    content_visual: SpriteVisual,
    brush: CompositionSurfaceBrush,
    surface: RefCell<Option<CompositionDrawingSurface>>,
    glass_brush: RefCell<Option<GlassBrush>>,
    painter: Rc<WarpPainter>,
    text: Rc<TextEngine>,
    style: Cell<Option<ControlStyle>>,
    visible: Cell<bool>,
    above: Cell<bool>,
    phys_h: Cell<i32>,
    panel: Cell<Panel>,
    dragging: Cell<Option<Slider>>,
    hovered: Cell<CcHit>,
    tracking: Cell<bool>,
    last_dismissed: Cell<Option<Instant>>,
    on_action: Rc<dyn Fn(ControlAction)>,
}

pub struct ControlWindow {
    hwnd: HWND,
    inner: Rc<CcInner>,
}

impl ControlWindow {
    pub fn new(
        comp: &Compositor,
        painter: Rc<WarpPainter>,
        text: Rc<TextEngine>,
        on_action: impl Fn(ControlAction) + 'static,
    ) -> windows::core::Result<Self> {
        let hinst = ensure_class();
        // SAFETY: Lớp `CC_CLASS` đã đăng ký tĩnh.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                CC_CLASS,
                w!("TaskbarUI Control Center"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(hinst),
                None,
            )?
        };
        let interop: ICompositorDesktopInterop = comp.cast()?;
        // SAFETY: `hwnd` thuộc cùng luồng STA với `Compositor`.
        let target = unsafe { interop.CreateDesktopWindowTarget(hwnd, true)? };
        let root = comp.CreateContainerVisual()?;
        let clip_geom = comp.CreateRoundedRectangleGeometry()?;
        let clip = comp.CreateGeometricClipWithGeometry(&clip_geom)?;
        root.SetClip(&clip)?;
        target.SetRoot(&root)?;
        let glass_visual = comp.CreateSpriteVisual()?;
        let content_visual = comp.CreateSpriteVisual()?;
        let brush = comp.CreateSurfaceBrush()?;
        brush.SetStretch(CompositionStretch::Fill)?;
        content_visual.SetBrush(&brush)?;
        let kids = root.Children()?;
        kids.InsertAtTop(&glass_visual)?;
        kids.InsertAtTop(&content_visual)?;

        let inner = Rc::new(CcInner {
            hwnd,
            compositor: comp.clone(),
            _target: target,
            root,
            clip_geom,
            clip,
            glass_visual,
            content_visual,
            brush,
            surface: RefCell::new(None),
            glass_brush: RefCell::new(None),
            painter,
            text,
            style: Cell::new(None),
            visible: Cell::new(false),
            above: Cell::new(false),
            phys_h: Cell::new(0),
            panel: Cell::new(Panel::Quick),
            dragging: Cell::new(None),
            hovered: Cell::new(CcHit::None),
            tracking: Cell::new(false),
            last_dismissed: Cell::new(None),
            on_action: Rc::new(on_action),
        });
        let raw = Rc::into_raw(Rc::clone(&inner));
        // SAFETY: Thu hồi đúng một lần trong `WM_NCDESTROY`.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize) };
        Ok(Self { hwnd, inner })
    }

    pub fn is_visible(&self) -> bool {
        self.inner.visible.get()
    }

    pub fn hide(&self) {
        self.inner.hide(false);
    }

    pub fn refresh(&self, style: ControlStyle) {
        if !self.inner.visible.get() {
            return;
        }
        self.inner.style.set(Some(style));
        let scale = style.scale.max(0.5);
        let phys_w = (CC_W * scale).round().max(1.0) as i32;
        let phys_h = (self.inner.panel_height(&style) * scale).round().max(1.0) as i32;
        let resized = self.inner.phys_h.get() != phys_h;
        if resized {
            self.inner.keep_bottom_edge(phys_w, phys_h, &style);
        }
        self.inner.sync_glass(phys_w, phys_h, &style, resized);
        self.inner.paint();
    }

    /// Mở `panel`; đang mở đúng bảng đó thì đóng, đang mở bảng kia thì chuyển sang.
    pub fn toggle(
        &self,
        panel: Panel,
        anchor_right: i32,
        anchor_y: i32,
        above: bool,
        mon: (i32, i32, i32, i32),
        style: ControlStyle,
    ) {
        let same = self.inner.panel.replace(panel) == panel;
        if self.inner.visible.get() {
            self.inner.hide(false);
            if same {
                return;
            }
        }
        if same
            && self
            .inner
            .last_dismissed
            .get()
            .is_some_and(|t| t.elapsed() < Duration::from_millis(180))
        {
            return;
        }
        let scale = style.scale.max(0.5);
        let phys_w = (CC_W * scale).round().max(1.0) as i32;
        let phys_h = (self.inner.panel_height(&style) * scale).round().max(1.0) as i32;
        let x = (anchor_right - phys_w).clamp(mon.0 + 4, (mon.0 + mon.2 - phys_w - 4).max(mon.0 + 4));
        let y = if above {
            (anchor_y - phys_h - 6).max(mon.1 + 4)
        } else {
            (anchor_y + 6).min(mon.1 + mon.3 - phys_h - 4)
        };
        self.inner.style.set(Some(style));
        self.inner.above.set(above);
        self.inner.hovered.set(CcHit::None);
        self.inner.dragging.set(None);
        self.inner.sync_glass(phys_w, phys_h, &style, true);
        self.inner.paint();

        // SAFETY: Đặt vị trí, bo góc và mở bảng.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                phys_w,
                phys_h,
                windows::Win32::UI::WindowsAndMessaging::SET_WINDOW_POS_FLAGS(0),
            );
            apply_round_region(self.hwnd, phys_w, phys_h, (style.radius * scale).round() as i32);
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = SetForegroundWindow(self.hwnd);
        }
        self.inner.visible.set(true);

        if spring::animations_enabled() {
            let slide_y = if above { 10.0 * scale } else { -10.0 * scale };
            let _ = self.inner.root.SetOffset(Vector3 {
                x: 0.0,
                y: slide_y,
                z: 0.0,
            });
            if let Ok(anim) = self.inner.compositor.CreateSpringVector3Animation() {
                let _ = anim.SetPeriod(windows::Foundation::TimeSpan {
                    duration: ((0.22_f64 / std::f64::consts::TAU) * 10_000_000.0).round() as i64,
                });
                let _ = anim.SetDampingRatio(if style.smooth_motion { 1.0 } else { 0.80 });
                let target: windows::Foundation::IReference<Vector3> = Vector3::zero().into();
                let _ = anim.SetFinalValue(&target);
                let _ = self.inner.root.StartAnimation(windows::core::h!("Offset"), &anim);
            }
        } else {
            let _ = self.inner.root.SetOffset(Vector3::zero());
        }
    }
}

impl Drop for ControlWindow {
    fn drop(&mut self) {
        self.inner.close_visuals();
        // SAFETY: Huỷ cửa sổ Control Center khi ứng dụng thoát.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

impl CcInner {
    fn hide(&self, from_deactivate: bool) {
        if !self.visible.replace(false) {
            return;
        }
        if from_deactivate {
            self.last_dismissed.set(Some(Instant::now()));
        }
        self.dragging.set(None);
        // SAFETY: Ẩn cửa sổ Flyout.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    fn sync_glass(&self, phys_w: i32, phys_h: i32, style: &ControlStyle, recreate_surface: bool) {
        self.phys_h.set(phys_h);
        let sz = Vector2 {
            x: phys_w.max(1) as f32,
            y: phys_h.max(1) as f32,
        };
        let _ = self.root.SetSize(sz);
        let _ = self.clip_geom.SetSize(sz);
        let _ = self.clip_geom.SetCornerRadius(Vector2 {
            x: (style.radius * style.scale).max(0.0),
            y: (style.radius * style.scale).max(0.0),
        });
        let _ = self.glass_visual.SetSize(sz);
        let _ = self.content_visual.SetSize(sz);

        let applied = style.glass_on && glass::set_window_backdrop(self.hwnd, true);
        if applied {
            let need_new = self
                .glass_brush
                .borrow()
                .as_ref()
                .is_none_or(|g| (g.sigma - style.blur_sigma).abs() > 0.25);
            if need_new
                && let Ok(gb) = GlassBrush::create(&self.compositor, style.blur_sigma)
            {
                let _ = self.glass_visual.SetBrush(&gb.brush);
                if let Some(old) = self.glass_brush.borrow_mut().replace(gb) {
                    old.close();
                }
            }
        } else {
            let _ = glass::set_window_backdrop(self.hwnd, false);
            let _ = self
                .glass_visual
                .SetBrush(None::<&windows::UI::Composition::CompositionBrush>);
            if let Some(old) = self.glass_brush.borrow_mut().take() {
                old.close();
            }
        }

        if (recreate_surface || self.surface.borrow().is_none())
            && let Ok(new_s) = self.painter.create_surface(phys_w, phys_h)
        {
            let _ = self.brush.SetSurface(&new_s);
            if let Some(old) = self.surface.borrow_mut().replace(new_s) {
                let _ = old.Close();
            }
        }
    }

    fn close_visuals(&self) {
        let _ = self
            .brush
            .SetSurface(None::<&windows::UI::Composition::ICompositionSurface>);
        if let Some(s) = self.surface.borrow_mut().take() {
            let _ = s.Close();
        }
        let _ = self
            .glass_visual
            .SetBrush(None::<&windows::UI::Composition::CompositionBrush>);
        if let Some(g) = self.glass_brush.borrow_mut().take() {
            g.close();
        }
        let _ = self.root.SetClip(None::<&windows::UI::Composition::CompositionClip>);
        let _ = self.clip.Close();
        let _ = self.clip_geom.Close();
        let _ = self.brush.Close();
        let _ = self.content_visual.Close();
        let _ = self.glass_visual.Close();
        let _ = self.root.Close();
    }

    fn panel_height(&self, style: &ControlStyle) -> f32 {
        match self.panel.get() {
            Panel::Quick => footer_y(style) + FOOTER_H,
            Panel::Calendar => {
                let days = LocalTime::days_in_month(style.now.year, style.now.month) as usize;
                let weeks = (style.now.first_weekday_mon() as usize + days).div_ceil(7);
                CAL_HEAD_H + CAL_DAYS_H + weeks as f32 * CAL_ROW_H + 14.0
            }
        }
    }

    /// Bảng đổi chiều cao khi đang mở (hàng độ sáng xuất hiện): giữ nguyên mép sát thanh taskbar.
    fn keep_bottom_edge(&self, phys_w: i32, phys_h: i32, style: &ControlStyle) {
        let mut r = RECT::default();
        // SAFETY: Đổi kích thước chính cửa sổ này, không đổi focus.
        unsafe {
            if GetWindowRect(self.hwnd, &mut r).is_err() {
                return;
            }
            let y = if self.above.get() { r.bottom - phys_h } else { r.top };
            let _ = SetWindowPos(self.hwnd, None, r.left, y, phys_w, phys_h, SWP_NOACTIVATE | SWP_NOZORDER);
        }
        apply_round_region(self.hwnd, phys_w, phys_h, (style.radius * style.scale).round() as i32);
    }

    fn hit(&self, x_px: i32, y_px: i32) -> CcHit {
        let Some(style) = self.style.get() else {
            return CcHit::None;
        };
        if self.panel.get() == Panel::Calendar {
            return CcHit::None;
        }
        let scale = style.scale.max(0.1);
        let (x, y) = (x_px as f32 / scale, y_px as f32 / scale);
        for (i, t) in TILES.iter().enumerate() {
            let r = tile_rect(i);
            if in_rect(r, x, y) {
                let page_half = t.radio.is_some() && x >= (r.left + r.right) * 0.5;
                return if page_half { CcHit::TilePage(i) } else { CcHit::Tile(i) };
            }
        }
        for (slider, row_y) in slider_rows(&style) {
            if y < row_y || y >= row_y + SLIDER_H {
                continue;
            }
            let track = slider_track();
            if x >= track.0 - 6.0 && x < track.0 + track.1 + 6.0 {
                return CcHit::Slider(slider);
            }
            if slider == Slider::Volume && x < track.0 {
                return CcHit::Mute;
            }
            if slider == Slider::Volume {
                return CcHit::SoundPage;
            }
        }
        let [menu, settings] = footer_buttons(&style);
        if in_rect(menu, x, y) {
            CcHit::BarMenu
        } else if in_rect(settings, x, y) {
            CcHit::Settings
        } else {
            CcHit::None
        }
    }

    fn drag_to(&self, slider: Slider, x_px: i32) {
        let scale = self.style.get().map_or(1.0, |s| s.scale.max(0.1));
        let (left, width) = slider_track();
        let ratio = ((x_px as f32 / scale - left) / width).clamp(0.0, 1.0);
        (self.on_action)(match slider {
            Slider::Volume => ControlAction::SetVolume(ratio),
            Slider::Brightness => ControlAction::SetBrightness((ratio * 100.0).round() as u8),
        });
    }

    fn click(&self, hit: CcHit) {
        let radio_on = |kind| {
            let quick = self.style.get().map(|s| s.quick).unwrap_or_default();
            radio_status(quick, kind)
        };
        let action = match hit {
            CcHit::Tile(i) => match TILES[i].radio.map(|k| (k, radio_on(k))) {
                Some((kind, RadioStatus::On)) => ControlAction::SetRadio(kind, false),
                Some((kind, RadioStatus::Off)) => ControlAction::SetRadio(kind, true),
                _ if TILES[i].page.is_empty() => ControlAction::ToggleLiveCaptions,
                _ => ControlAction::OpenSettings(TILES[i].page),
            },
            CcHit::TilePage(i) => ControlAction::OpenSettings(TILES[i].page),
            CcHit::Mute => ControlAction::ToggleMute,
            CcHit::SoundPage => ControlAction::OpenSettings("ms-settings:sound"),
            CcHit::BarMenu => ControlAction::OpenBarMenu,
            CcHit::Settings => ControlAction::OpenSettings("ms-settings:"),
            CcHit::Slider(_) | CcHit::None => return,
        };
        // Lệnh mở thứ khác thì đóng bảng; bật/tắt tại chỗ thì giữ nguyên.
        if !matches!(action, ControlAction::ToggleMute | ControlAction::SetRadio(..)) {
            self.hide(false);
        }
        (self.on_action)(action);
    }

    fn paint(&self) {
        let Some(surface) = self.surface.borrow().clone() else {
            return;
        };
        let Some(style) = self.style.get() else {
            return;
        };
        let scale = style.scale.max(0.1);
        let height = self.panel_height(&style);
        let _ = self.painter.repaint(&surface, scale, |rt| {
            let Some(b) = Brushes::new(rt, &style.palette) else {
                return;
            };
            let px = 1.0 / scale;
            // SAFETY: Mọi brush và rect hợp lệ trong phiên `BeginDraw`.
            unsafe {
                rt.FillRoundedRectangle(&rrect(0.0, 0.0, CC_W, height, style.radius), &b.bg);
            }
            match self.panel.get() {
                Panel::Quick => self.paint_quick(rt, &style, &b, px),
                Panel::Calendar => self.paint_calendar(rt, &style, &b),
            }
            if style.show_border {
                let edge = rrect(px * 0.5, px * 0.5, CC_W - px, height - px, style.radius);
                // SAFETY: Như trên.
                unsafe { rt.DrawRoundedRectangle(&edge, &b.border, px, None) };
            }
        });
    }

    fn paint_quick(&self, rt: &ID2D1RenderTarget, style: &ControlStyle, b: &Brushes, px: f32) {
        let hov = self.hovered.get();
        let rad = style.radius * 0.5;
        let t = &self.text;
        for (i, item) in TILES.iter().enumerate() {
            let r = tile_rect(i);
            let on = item.radio.is_some_and(|k| radio_status(style.quick, k) == RadioStatus::On);
            let shape = rrect(r.left, r.top, TILE_W, TILE_H, rad);
            let fg = if on { &b.dark } else { &b.text };
            // SAFETY: Mọi brush và rect hợp lệ trong phiên `BeginDraw`.
            unsafe {
                rt.FillRoundedRectangle(&shape, if on { &b.accent } else { &b.card });
                if matches!(hov, CcHit::Tile(h) | CcHit::TilePage(h) if h == i) {
                    rt.FillRoundedRectangle(&shape, &b.hover);
                }
                if !on {
                    let edge = rrect(r.left + px * 0.5, r.top + px * 0.5, TILE_W - px, TILE_H - px, rad);
                    rt.DrawRoundedRectangle(&edge, &b.border, px, None);
                }
            }
            let mid = TILE_W * 0.5;
            if item.radio.is_some() {
                let split = D2D_RECT_F { left: r.left + mid, top: r.top, right: r.left + mid + px, bottom: r.bottom };
                // SAFETY: Vạch chia hai nửa ô.
                unsafe { rt.FillRectangle(&split, if on { &b.dark_line } else { &b.border }) };
                t.draw(rt, item.icon, &t.icon_fmt, (r.left, r.top, mid, TILE_H), fg);
                t.draw(rt, glyph::CHEVRON, &t.icon_small_fmt, (r.left + mid, r.top, mid, TILE_H), fg);
            } else if item.page.is_empty() {
                t.draw(rt, item.icon, &t.icon_fmt, (r.left, r.top, TILE_W, TILE_H), fg);
            } else {
                t.draw(rt, item.icon, &t.icon_fmt, (r.left + mid - 26.0, r.top, 32.0, TILE_H), fg);
                t.draw(rt, glyph::CHEVRON, &t.icon_small_fmt, (r.left + mid + 6.0, r.top, 16.0, TILE_H), fg);
            }
            let label = (r.left - 4.0, r.bottom + 5.0, TILE_W + 8.0, 18.0);
            t.draw(rt, item.label, &t.tile_fmt, label, &b.text);
        }

        self.divider(rt, SLIDERS_Y - 8.0, b, px);
        let audio = style.status.audio;
        for (slider, y) in slider_rows(style) {
            let (icon, ratio) = match slider {
                Slider::Brightness => (glyph::BRIGHTNESS, f32::from(style.quick.brightness.unwrap_or(0)) / 100.0),
                Slider::Volume => (glyph::volume(audio), f32::from(audio.level) / 100.0),
            };
            let dimmed = slider == Slider::Volume && audio.muted;
            let (left, width) = slider_track();
            let cy = y + SLIDER_H * 0.5;
            if slider == Slider::Volume {
                for (hit, x) in [(CcHit::Mute, PAD - 6.0), (CcHit::SoundPage, CC_W - PAD - 22.0)] {
                    if hov == hit {
                        // SAFETY: Nền hover của nút trong hàng âm lượng.
                        unsafe { rt.FillRoundedRectangle(&rrect(x, cy - 14.0, 28.0, 28.0, rad), &b.hover) };
                    }
                }
                t.draw(rt, glyph::CHEVRON, &t.icon_small_fmt, (CC_W - PAD - 22.0, y, 28.0, SLIDER_H), &b.text);
            }
            t.draw(rt, icon, &t.icon_fmt, (PAD - 6.0, y, 28.0, SLIDER_H), &b.text);
            let hot = hov == CcHit::Slider(slider) || self.dragging.get() == Some(slider);
            let knob = Vector2 { x: left + width * ratio, y: cy };
            let dot = |r: f32| D2D1_ELLIPSE { point: knob, radiusX: r, radiusY: r };
            let fill = if dimmed { &b.muted } else { &b.accent };
            // SAFETY: Rãnh, phần đã kéo và núm tròn hai lớp kiểu Windows 11.
            unsafe {
                rt.FillRoundedRectangle(&rrect(left, cy - 2.0, width, 4.0, 2.0), &b.track);
                rt.FillRoundedRectangle(&rrect(left, cy - 2.0, (width * ratio).max(4.0), 4.0, 2.0), fill);
                rt.FillEllipse(&dot(8.0), &b.knob);
                rt.FillEllipse(&dot(if hot { 5.5 } else { 4.5 }), fill);
            }
        }

        let fy = footer_y(style);
        let foot = D2D_RECT_F { left: 0.0, top: fy, right: CC_W, bottom: fy + FOOTER_H };
        // SAFETY: Dải chân sẫm hơn nền; góc dưới đã được cắt bởi vùng bo của cửa sổ.
        unsafe { rt.FillRectangle(&foot, &b.footer) };
        self.divider(rt, fy, b, px);
        if let Some(bat) = style.status.battery {
            let accent = b.accent_color;
            icons::draw_battery(rt, PAD + 8.0, fy + FOOTER_H * 0.5, 14.5, bat, accent, &b.text);
            let label = format!("{}%", bat.percent);
            t.draw(rt, &label, &t.status_fmt, (PAD + 21.0, fy, 60.0, FOOTER_H), &b.text);
        }
        let buttons = [(CcHit::BarMenu, glyph::MENU), (CcHit::Settings, glyph::SETTINGS)];
        for (r, (hit, icon)) in footer_buttons(style).into_iter().zip(buttons) {
            if hov == hit {
                // SAFETY: Nền hover của nút ở chân bảng.
                unsafe { rt.FillRoundedRectangle(&rrect(r.left, r.top, FOOTER_BTN, FOOTER_BTN, rad), &b.hover) };
            }
            t.draw(rt, icon, &t.icon_fmt, (r.left, r.top, FOOTER_BTN, FOOTER_BTN), &b.text);
        }
    }

    fn divider(&self, rt: &ID2D1RenderTarget, y: f32, b: &Brushes, px: f32) {
        let line = D2D_RECT_F { left: 0.0, top: y, right: CC_W, bottom: y + px };
        // SAFETY: Vạch chia ngang trong phiên `BeginDraw`.
        unsafe { rt.FillRectangle(&line, &b.border) };
    }

    fn paint_calendar(&self, rt: &ID2D1RenderTarget, style: &ControlStyle, b: &Brushes) {
        let t = &self.text;
        let now = style.now;
        t.draw(rt, &now.format_time(true), &t.big_clock_fmt, (PAD, 12.0, INNER_W, 32.0), &b.text);
        t.draw(rt, &now.format_full_date(), &t.status_fmt, (PAD, 44.0, INNER_W, 18.0), &b.muted);

        let cell_w = INNER_W / 7.0;
        for (i, name) in ["T2", "T3", "T4", "T5", "T6", "T7", "CN"].iter().enumerate() {
            let cell = (PAD + i as f32 * cell_w, CAL_HEAD_H, cell_w, CAL_DAYS_H);
            t.draw(rt, name, &t.small_fmt, cell, &b.muted);
        }
        let first = now.first_weekday_mon() as usize;
        for day in 1..=LocalTime::days_in_month(now.year, now.month) {
            let slot = first + day as usize - 1;
            let x = PAD + (slot % 7) as f32 * cell_w;
            let y = CAL_HEAD_H + CAL_DAYS_H + (slot / 7) as f32 * CAL_ROW_H;
            let today = day == now.day;
            if today {
                let point = Vector2 { x: x + cell_w * 0.5, y: y + CAL_ROW_H * 0.5 };
                // SAFETY: Chấm tròn đánh dấu hôm nay.
                unsafe { rt.FillEllipse(&D2D1_ELLIPSE { point, radiusX: 14.0, radiusY: 14.0 }, &b.accent) };
            }
            let fg = if today { &b.dark } else { &b.text };
            t.draw(rt, &day.to_string(), &t.tile_fmt, (x, y, cell_w, CAL_ROW_H), fg);
        }
    }
}

struct Brushes {
    bg: ID2D1Brush,
    card: ID2D1Brush,
    footer: ID2D1Brush,
    hover: ID2D1Brush,
    border: ID2D1Brush,
    track: ID2D1Brush,
    knob: ID2D1Brush,
    accent: ID2D1Brush,
    accent_color: D2D1_COLOR_F,
    text: ID2D1Brush,
    muted: ID2D1Brush,
    dark: ID2D1Brush,
    dark_line: ID2D1Brush,
}

impl Brushes {
    fn new(rt: &ID2D1RenderTarget, pal: &Palette) -> Option<Self> {
        let white = |a| solid(rt, Color::rgb(0xFFFFFF).alpha(a));
        let black = |a| solid(rt, Color::rgb(0x000000).alpha(a));
        Some(Self {
            bg: solid(rt, pal.popup_bg)?,
            card: white(0.065)?,
            footer: black(0.18)?,
            hover: solid(rt, pal.hover)?,
            border: solid(rt, pal.border)?,
            track: white(0.42)?,
            knob: solid(rt, Color::rgb(0x454545))?,
            accent: solid(rt, pal.accent)?,
            accent_color: d2d_color(pal.accent),
            text: solid(rt, pal.text)?,
            muted: solid(rt, pal.muted)?,
            dark: black(0.9)?,
            dark_line: black(0.16)?,
        })
    }
}

fn radio_status(quick: QuickStatus, kind: RadioKind) -> RadioStatus {
    match kind {
        RadioKind::Wifi => quick.wifi,
        RadioKind::Bluetooth => quick.bluetooth,
    }
}

fn tile_rect(i: usize) -> D2D_RECT_F {
    let left = PAD + (i % COLS) as f32 * (TILE_W + TILE_GAP);
    let top = PAD + (i / COLS) as f32 * TILE_PITCH;
    D2D_RECT_F { left, top, right: left + TILE_W, bottom: top + TILE_H }
}

/// Các hàng thanh trượt cùng toạ độ `y`; máy không chỉnh được độ sáng thì bỏ hàng đó.
fn slider_rows(style: &ControlStyle) -> impl Iterator<Item = (Slider, f32)> + use<> {
    let bright = style.quick.brightness.map(|_| Slider::Brightness);
    let rows = bright.into_iter().chain([Slider::Volume]);
    rows.enumerate().map(|(i, s)| (s, SLIDERS_Y + i as f32 * SLIDER_H))
}

/// Mép trái và bề rộng của rãnh trượt.
fn slider_track() -> (f32, f32) {
    (PAD + 36.0, INNER_W - 36.0 - 32.0)
}

fn footer_y(style: &ControlStyle) -> f32 {
    SLIDERS_Y + slider_rows(style).count() as f32 * SLIDER_H + 8.0
}

fn footer_buttons(style: &ControlStyle) -> [D2D_RECT_F; 2] {
    let top = footer_y(style) + (FOOTER_H - FOOTER_BTN) * 0.5;
    [2.0, 1.0].map(|n: f32| {
        let left = CC_W - PAD + 8.0 - n * (FOOTER_BTN + 2.0);
        D2D_RECT_F { left, top, right: left + FOOTER_BTN, bottom: top + FOOTER_BTN }
    })
}

fn in_rect(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn d2d_color(c: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: f32::from(c.r) / 255.0,
        g: f32::from(c.g) / 255.0,
        b: f32::from(c.b) / 255.0,
        a: c.a.clamp(0.0, 1.0),
    }
}

fn solid(rt: &ID2D1RenderTarget, c: Color) -> Option<ID2D1Brush> {
    // SAFETY: `rt` đang trong `BeginDraw`.
    unsafe { rt.CreateSolidColorBrush(&d2d_color(c), None).ok().map(Into::into) }
}

fn rrect(x: f32, y: f32, w: f32, h: f32, rad: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        },
        radiusX: rad,
        radiusY: rad,
    }
}

fn apply_round_region(hwnd: HWND, phys_w: i32, phys_h: i32, radius_px: i32) {
    // SAFETY: Khi `SetWindowRgn` thành công, Windows nắm quyền sở hữu `rgn`.
    unsafe {
        let rgn = if radius_px > 0 {
            CreateRoundRectRgn(0, 0, phys_w + 1, phys_h + 1, radius_px * 2, radius_px * 2)
        } else {
            CreateRectRgn(0, 0, phys_w.max(1), phys_h.max(1))
        };
        if !rgn.is_invalid() && SetWindowRgn(hwnd, Some(rgn), false) == 0 {
            let _ = DeleteObject(rgn.into());
        }
    }
}

fn ensure_class() -> HINSTANCE {
    // SAFETY: Đăng ký lớp cửa sổ Control Center tĩnh.
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            hCursor: cursor,
            hbrBackground: HBRUSH::default(),
            lpszClassName: CC_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);
        hinst
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: `GWLP_USERDATA` chỉ gán từ `Rc::into_raw` của `CcInner`.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const CcInner;
    if ptr.is_null() {
        // SAFETY: Chưa gắn state.
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    if msg == WM_NCDESTROY {
        // SAFETY: Thu hồi đúng một lần khi huỷ cửa sổ Control Center.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Rc::from_raw(ptr));
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
    }
    // SAFETY: Giữ refcount sống trong lời gọi hiện tại.
    let st = unsafe {
        Rc::increment_strong_count(ptr);
        Rc::from_raw(ptr)
    };

    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_ACTIVATE if (wp.0 & 0xFFFF) == WA_INACTIVE as usize => {
            st.hide(true);
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => {
            st.hide(false);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if !st.tracking.get() {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: `tme` hợp lệ.
                if unsafe { TrackMouseEvent(&mut tme) }.is_ok() {
                    st.tracking.set(true);
                }
            }
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            if let Some(slider) = st.dragging.get() {
                st.drag_to(slider, x);
                return LRESULT(0);
            }
            let h = st.hit(x, y);
            if st.hovered.replace(h) != h {
                st.paint();
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            st.tracking.set(false);
            if st.hovered.replace(CcHit::None) != CcHit::None {
                st.paint();
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let id = if st.hovered.get() != CcHit::None {
                IDC_HAND
            } else {
                IDC_ARROW
            };
            // SAFETY: Đặt con trỏ chuẩn.
            unsafe {
                if let Ok(c) = LoadCursorW(None, id) {
                    let _ = SetCursor(Some(c));
                }
            }
            LRESULT(1)
        }
        WM_LBUTTONDOWN => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            if let CcHit::Slider(slider) = st.hit(x, y) {
                st.dragging.set(Some(slider));
                // SAFETY: Bắt chuột khi người dùng kéo thanh trượt.
                unsafe {
                    let _ = SetCapture(hwnd);
                }
                st.drag_to(slider, x);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if st.dragging.take().is_some() {
                // SAFETY: Thả chuột sau khi kéo thanh trượt.
                unsafe {
                    let _ = ReleaseCapture();
                }
                return LRESULT(0);
            }
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            st.click(st.hit(x, y));
            LRESULT(0)
        }
        // SAFETY: Chuyển tiếp mặc định.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}
