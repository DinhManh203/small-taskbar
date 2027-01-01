//! Các bảng bật lên ở góc phải, theo bố cục Windows 11 nhưng gọn hơn: điều khiển nhanh
//! (ô Wi-Fi/Bluetooth/..., độ sáng, âm lượng), thông báo, lịch tháng và lưới icon ứng dụng chạy nền.

mod notices;
mod page;

use std::cell::{Cell, RefCell};
use std::mem::size_of;
use std::rc::Rc;
use std::time::{Duration, Instant};

use taskbar_core::clock::LocalTime;
use taskbar_core::color::{Color, Palette};
use taskbar_core::data::{QuickStatus, RadioKind, RadioStatus, StatusSnapshot, TrayIcon, TrayMouse};
use taskbar_core::layout::TRAY_ICON;
use taskbar_core::notices::{NoticeCommand, NoticeList};
use taskbar_core::pages::{PageCommand, PageData, QuickPage};
use windows::Foundation::Numerics::Vector2;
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
use windows::Win32::Graphics::Gdi::HBRUSH;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW, GetWindowRect,
    HWND_TOPMOST, IDC_ARROW, IDC_HAND, LoadCursorW, RegisterClassExW, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOZORDER,
    KillTimer, PostMessageW, SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, WA_INACTIVE,
    WM_ACTIVATE, WM_CHAR, WM_CLOSE, WM_ERASEBKGND, WM_MOUSEWHEEL, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEMOVE,
    WM_APP, WM_NCDESTROY, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WNDCLASSEXW, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{Interface, PCWSTR, w};

use crate::glass::{self, GlassBrush};
use crate::{glyph, icons};
use crate::motion::{self, Glow, Intro, Lap, TIMER_FADE_OUT, Touch, WM_APP_FRAME, placed};
use crate::painter::{WarpPainter, draw_pic};
use crate::popup::Tooltip;
use crate::text::TextEngine;

const CC_CLASS: PCWSTR = w!("TaskbarUiControlCenter");
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Tự gửi khi bảng vừa ẩn, để báo ra ngoài sau khi mọi lời gọi đang dở đã xong.
const WM_APP_CLOSED: u32 = WM_APP + 1;
const TIMER_TIP: usize = 1;
const TIP_DELAY_MS: u32 = 420;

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

const TRAY_COLS: usize = 5;
const TRAY_CELL: f32 = 40.0;
const TRAY_PAD: f32 = 4.0;

/// Bảng đang hiện trong cửa sổ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Quick,
    Notices,
    Calendar,
    /// Icon ứng dụng chạy nền không ghim trên thanh.
    Tray,
}

struct Tile {
    icon: &'static str,
    label: &'static str,
    kind: TileKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TileKind {
    /// Nửa trái bật/tắt bộ thu phát, nửa phải mở trang con.
    Radio(RadioKind, QuickPage),
    Airplane,
    /// Cả ô mở trang con.
    Page(QuickPage),
    Captions,
}

const fn tile(icon: &'static str, label: &'static str, kind: TileKind) -> Tile {
    Tile { icon, label, kind }
}

const TILES: [Tile; 6] = [
    tile(glyph::WIFI, "Wi-Fi", TileKind::Radio(RadioKind::Wifi, QuickPage::Wifi)),
    tile(glyph::BLUETOOTH, "Bluetooth", TileKind::Radio(RadioKind::Bluetooth, QuickPage::Bluetooth)),
    tile(glyph::AIRPLANE, "Chế độ máy bay", TileKind::Airplane),
    tile(glyph::ACCESSIBILITY, "Trợ năng", TileKind::Page(QuickPage::Access)),
    tile(glyph::BATTERY, "Nguồn và pin", TileKind::Page(QuickPage::Power)),
    tile(glyph::CAPTIONS, "Phụ đề trực tiếp", TileKind::Captions),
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
    pub show_seconds: bool,
    pub status: StatusSnapshot,
    pub quick: QuickStatus,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ControlAction {
    ToggleMute,
    SetVolume(f32),
    SetBrightness(u8),
    SetRadio(RadioKind, bool),
    SetAirplane(bool),
    /// Đọc hoặc làm một việc trên trang con đang mở.
    Page(QuickPage, PageCommand),
    ToggleLiveCaptions,
    Notice(NoticeCommand),
    /// Mở một trang `ms-settings:`.
    OpenSettings(&'static str),
    OpenBarMenu,
    /// Bấm icon khay `id`; `rect` là khung của icon trên màn hình.
    Tray { id: u32, button: TrayMouse, rect: (i32, i32, i32, i32) },
    /// Bảng vừa đóng.
    Closed,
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
    Tray(usize),
    /// Các nút của trang con.
    Back,
    PageRadio,
    MoreSettings,
    Row(usize),
    RowButton(usize),
    Level(usize),
    Eye,
    /// Bảng thông báo: `usize` là vị trí trong danh sách.
    NoticeSettings,
    NoticeClear,
    /// Bỏ mọi thông báo của một ứng dụng.
    NoticeApp(usize),
    NoticeOpen(usize),
    NoticeClose(usize),
    NoticeMore(usize),
    MonthUp,
    MonthDown,
    Today,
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
    phys_size: Cell<(i32, i32)>,
    mon: Cell<(i32, i32, i32, i32)>,
    tray: RefCell<Vec<TrayIcon>>,
    tooltip: Option<Tooltip>,
    panel: Cell<Panel>,
    page: page::PageView,
    notices: notices::NoticeView,
    dragging: Cell<Option<Slider>>,
    hovered: Cell<CcHit>,
    glow: Glow<CcHit>,
    /// Ô và công tắc đang bật: màu và núm chuyển dần khi đổi trạng thái.
    lit: Glow<CcHit>,
    /// Vị trí đang thấy của hai núm trượt (độ sáng, âm lượng), 0–1.
    knobs: Cell<[f32; 2]>,
    /// Vừa mở bảng hoặc đổi trang: các công tắc hiện đúng trạng thái ngay.
    fresh: Cell<bool>,
    intro: Intro,
    lap: Lap,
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
                w!("SmallTaskbar Control Center"),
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

        let tooltip = Tooltip::new(comp, Rc::clone(&painter), Rc::clone(&text)).ok();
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
            phys_size: Cell::new((0, 0)),
            mon: Cell::default(),
            tray: RefCell::default(),
            tooltip,
            panel: Cell::new(Panel::Quick),
            page: page::PageView::default(),
            notices: notices::NoticeView::default(),
            dragging: Cell::new(None),
            hovered: Cell::new(CcHit::None),
            glow: Glow::default(),
            lit: Glow::default(),
            knobs: Cell::default(),
            fresh: Cell::new(true),
            intro: Intro::default(),
            lap: Lap::default(),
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

    pub fn is_open(&self, panel: Panel) -> bool {
        self.is_visible() && self.inner.panel.get() == panel
    }

    pub fn hide(&self) {
        self.inner.hide(false);
    }

    /// Đặt icon cho bảng khay; bảng đang mở mà hết icon thì tự đóng.
    pub fn set_tray(&self, icons: Vec<TrayIcon>) {
        let empty = icons.is_empty();
        *self.inner.tray.borrow_mut() = icons;
        if empty && self.is_open(Panel::Tray) {
            self.hide();
        }
    }

    pub fn refresh(&self, style: ControlStyle) {
        if !self.inner.visible.get() {
            return;
        }
        self.inner.style.set(Some(style));
        self.inner.fit(&style);
        self.inner.paint();
    }

    pub fn set_notices(&self, list: NoticeList) {
        self.inner.set_notices(list);
        if self.is_open(Panel::Notices) {
            self.inner.refit();
        }
    }

    pub fn set_page_data(&self, data: PageData) {
        self.inner.set_page_data(data);
    }

    /// Mở `panel`; đang mở đúng bảng đó thì đóng, đang mở bảng kia thì chuyển sang. `anchor_x` là mép
    /// phải của bảng, riêng bảng khay là tâm.
    pub fn toggle(
        &self,
        panel: Panel,
        anchor_x: i32,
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
        self.inner.style.set(Some(style));
        self.inner.mon.set(mon);
        self.inner.forget_notices();
        let (phys_w, phys_h) = self.inner.panel_px(&style);
        let left = if panel == Panel::Tray { anchor_x - phys_w / 2 } else { anchor_x - phys_w };
        let x = left.clamp(mon.0 + 4, (mon.0 + mon.2 - phys_w - 4).max(mon.0 + 4));
        let y = if above {
            (anchor_y - phys_h - 6).max(mon.1 + 4)
        } else {
            (anchor_y + 6).min(mon.1 + mon.3 - phys_h - 4)
        };
        self.inner.above.set(above);
        self.inner.hovered.set(CcHit::None);
        self.inner.glow.clear();
        self.inner.lap.finish(self.hwnd, false);
        self.inner.dragging.set(None);
        self.inner.forget_page();
        self.inner.fresh.set(true);
        self.inner.intro.begin(above);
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
            let slide = if above { 10.0 * scale } else { -10.0 * scale };
            motion::reveal(self.hwnd, &self.inner.compositor, &self.inner.root, slide, style.smooth_motion);
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = SetForegroundWindow(self.hwnd);
        }
        self.inner.visible.set(true);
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
        self.hide_tip();
        // Trang vẫn vẽ tới khi mờ hẳn; chỉ dừng đọc lại.
        // SAFETY: Bộ hẹn thuộc chính cửa sổ này.
        unsafe {
            let _ = KillTimer(Some(self.hwnd), page::TIMER_PAGE);
        }
        motion::fade_out(self.hwnd, &self.compositor, &self.root);
        // SAFETY: Tự hẹn báo đã đóng.
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_APP_CLOSED, WPARAM(0), LPARAM(0));
        }
    }

    /// Chỉnh kích thước cửa sổ theo nội dung đang hiện.
    fn fit(&self, style: &ControlStyle) {
        let (phys_w, phys_h) = self.panel_px(style);
        let resized = self.phys_size.get() != (phys_w, phys_h);
        if resized {
            self.keep_bottom_edge(phys_w, phys_h);
        }
        self.sync_glass(phys_w, phys_h, style, resized);
    }

    fn sync_glass(&self, phys_w: i32, phys_h: i32, style: &ControlStyle, recreate_surface: bool) {
        self.phys_size.set((phys_w, phys_h));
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
                && let Ok(gb) = GlassBrush::for_panel(&self.compositor, style.blur_sigma)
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

    fn panel_px(&self, style: &ControlStyle) -> (i32, i32) {
        let px = |v: f32| (v * style.scale.max(0.5)).round().max(1.0) as i32;
        (px(self.panel_width()), px(self.panel_height(style)))
    }

    fn panel_width(&self) -> f32 {
        match self.panel.get() {
            Panel::Quick | Panel::Notices | Panel::Calendar => CC_W,
            Panel::Tray => self.tray.borrow().len().clamp(1, TRAY_COLS) as f32 * TRAY_CELL + TRAY_PAD * 2.0,
        }
    }

    fn hide_tip(&self) {
        // SAFETY: Huỷ hẹn giờ tooltip của chính cửa sổ này.
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_TIP);
        }
        if let Some(tip) = &self.tooltip {
            tip.hide();
        }
    }

    /// Khung ô icon khay thứ `i` trên màn hình.
    fn tray_screen_rect(&self, i: usize) -> Option<(i32, i32, i32, i32)> {
        let mut win = RECT::default();
        // SAFETY: Đọc vị trí của chính cửa sổ này.
        unsafe { GetWindowRect(self.hwnd, &mut win) }.ok()?;
        let r = tray_cell(i);
        let scale = self.style.get()?.scale;
        let px = |v: f32| (v * scale).round() as i32;
        Some((win.left + px(r.left), win.top + px(r.top), win.left + px(r.right), win.top + px(r.bottom)))
    }

    fn show_tip(&self) {
        let (CcHit::Tray(i), Some(tip), Some(style)) = (self.hovered.get(), &self.tooltip, self.style.get()) else {
            return;
        };
        let label = self.tray.borrow().get(i).map(TrayIcon::label);
        if let (Some(label), Some((l, t, r, _))) = (label, self.tray_screen_rect(i)) {
            tip.show(
                &label,
                (l + r) / 2,
                t,
                true,
                self.mon.get(),
                style.scale,
                style.palette,
                style.radius * 0.5,
                style.glass_on,
                style.blur_sigma,
            );
        }
    }

    fn click_tray(&self, i: usize, button: TrayMouse) {
        self.hide_tip();
        let id = self.tray.borrow().get(i).map(|t| t.id);
        if let (Some(id), Some(rect)) = (id, self.tray_screen_rect(i)) {
            (self.on_action)(ControlAction::Tray { id, button, rect });
        }
    }

    fn panel_height(&self, style: &ControlStyle) -> f32 {
        match self.panel.get() {
            Panel::Tray => {
                self.tray.borrow().len().div_ceil(TRAY_COLS).max(1) as f32 * TRAY_CELL + TRAY_PAD * 2.0
            }
            Panel::Quick => self.page.current().map_or(footer_y(style) + FOOTER_H, page::height),
            Panel::Notices => self.notices_height(),
            Panel::Calendar => notices::CAL_H,
        }
    }

    /// Bảng đổi chiều cao khi đang mở (hàng độ sáng xuất hiện): giữ nguyên mép sát thanh taskbar.
    fn keep_bottom_edge(&self, phys_w: i32, phys_h: i32) {
        let mut r = RECT::default();
        // SAFETY: Đổi kích thước chính cửa sổ này, không đổi focus.
        unsafe {
            if GetWindowRect(self.hwnd, &mut r).is_err() {
                return;
            }
            let y = if self.above.get() { r.bottom - phys_h } else { r.top };
            let _ = SetWindowPos(self.hwnd, None, r.left, y, phys_w, phys_h, SWP_NOACTIVATE | SWP_NOZORDER);
        }
    }

    fn hit(&self, x_px: i32, y_px: i32) -> CcHit {
        let Some(style) = self.style.get() else {
            return CcHit::None;
        };
        let scale = style.scale.max(0.1);
        let (x, y) = (x_px as f32 / scale, y_px as f32 / scale);
        match self.panel.get() {
            Panel::Quick => {
                if let Some(page) = self.page.current() {
                    return self.hit_page(page, &style, x, y);
                }
            }
            Panel::Notices => return self.hit_notices(x, y),
            Panel::Calendar => return self.hit_calendar(x, y),
            Panel::Tray => {
                let found = (0..self.tray.borrow().len()).find(|&i| in_rect(tray_cell(i), x, y));
                return found.map_or(CcHit::None, CcHit::Tray);
            }
        }
        for (i, t) in TILES.iter().enumerate() {
            let r = tile_rect(i);
            if in_rect(r, x, y) {
                let page_half = matches!(t.kind, TileKind::Radio(..)) && x >= (r.left + r.right) * 0.5;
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

    fn to_dip(&self, px: i32) -> f32 {
        px as f32 / self.style.get().map_or(1.0, |s| s.scale.max(0.1))
    }

    fn drag_to(&self, slider: Slider, x_px: i32) {
        let (left, width) = slider_track();
        let ratio = ((self.to_dip(x_px) - left) / width).clamp(0.0, 1.0);
        (self.on_action)(match slider {
            Slider::Volume => ControlAction::SetVolume(ratio),
            Slider::Brightness => ControlAction::SetBrightness((ratio * 100.0).round() as u8),
        });
    }

    fn click(&self, hit: CcHit) {
        if self.click_notices(hit) {
            return;
        }
        let radio_on = |kind| {
            let quick = self.style.get().map(|s| s.quick).unwrap_or_default();
            radio_status(quick, kind)
        };
        let action = match hit {
            CcHit::Tile(i) => match TILES[i].kind {
                TileKind::Radio(kind, page) => match radio_on(kind) {
                    RadioStatus::On => ControlAction::SetRadio(kind, false),
                    RadioStatus::Off => ControlAction::SetRadio(kind, true),
                    RadioStatus::Missing => return self.show_page(Some(page)),
                },
                TileKind::Airplane => match self.style.get().map(|s| s.quick.airplane) {
                    Some(RadioStatus::On) => ControlAction::SetAirplane(false),
                    Some(RadioStatus::Off) => ControlAction::SetAirplane(true),
                    _ => ControlAction::OpenSettings("ms-settings:network-airplanemode"),
                },
                TileKind::Page(page) => return self.show_page(Some(page)),
                TileKind::Captions => ControlAction::ToggleLiveCaptions,
            },
            CcHit::TilePage(i) => match TILES[i].kind {
                TileKind::Radio(_, page) => return self.show_page(Some(page)),
                _ => return,
            },
            CcHit::Mute => ControlAction::ToggleMute,
            CcHit::SoundPage => return self.show_page(Some(QuickPage::Sound)),
            CcHit::BarMenu => ControlAction::OpenBarMenu,
            CcHit::Settings => ControlAction::OpenSettings("ms-settings:"),
            CcHit::Tray(i) => return self.click_tray(i, TrayMouse::Left),
            CcHit::Slider(_) | CcHit::None => return,
            _ => {
                if let Some(page) = self.page.current() {
                    self.click_page(page, hit);
                }
                return;
            }
        };
        // Lệnh mở thứ khác thì đóng bảng; bật/tắt tại chỗ thì giữ nguyên.
        if !matches!(action, ControlAction::ToggleMute | ControlAction::SetRadio(..) | ControlAction::SetAirplane(_)) {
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
        let (width, height) = (self.panel_width(), self.panel_height(&style));
        let dragged = self.dragging.get();
        let hot = match (dragged, self.hovered.get()) {
            _ if self.dragged_level().is_some() => self.dragged_level().map(CcHit::Level),
            (Some(slider), _) => Some(CcHit::Slider(slider)),
            (None, CcHit::None) => None,
            // Hai nửa của một ô sáng cùng nhau.
            (None, CcHit::TilePage(i)) => Some(CcHit::Tile(i)),
            (None, hit) => Some(hit),
        };
        let dt = self.lap.next();
        // Trỏ vào nút X thì cả thẻ vẫn sáng.
        let card = match hot {
            Some(CcHit::NoticeClose(i)) => Some(CcHit::NoticeOpen(i)),
            _ => None,
        };
        let hot: Vec<CcHit> = hot.into_iter().chain(card).collect();
        let moving = self.glow.step(&hot, dt) | self.step_page(dt) | self.step_notices(dt) | self.step_switches(&style, dt) | self.intro.moving();
        let _ = self.painter.repaint(&surface, scale, |rt| {
            let Some(b) = Brushes::new(rt, &style.palette) else {
                return;
            };
            let px = 1.0 / scale;
            // SAFETY: Mọi brush và rect hợp lệ trong phiên `BeginDraw`.
            unsafe {
                rt.FillRoundedRectangle(&rrect(0.0, 0.0, width, height, style.radius), &b.bg);
            }
            match self.panel.get() {
                Panel::Quick => match self.page.current() {
                    Some(page) => self.paint_page(rt, page, &style, &b, px),
                    None => self.paint_quick(rt, &style, &b, px),
                },
                Panel::Notices => self.paint_notices(rt, &style, &b),
                Panel::Calendar => self.paint_calendar(rt, &style, &b),
                Panel::Tray => self.paint_tray(rt, &style, &b),
            }
            if style.show_border {
                let edge = rrect(px * 0.5, px * 0.5, width - px, height - px, style.radius);
                // SAFETY: Như trên.
                unsafe { rt.DrawRoundedRectangle(&edge, &b.border, px, None) };
            }
        });
        self.lap.finish(self.hwnd, moving);
    }

    /// Tiến màu của ô, công tắc và vị trí của núm trượt; `true` nếu còn đang đổi.
    fn step_switches(&self, style: &ControlStyle, dt: f32) -> bool {
        let on: Vec<CcHit> = match (self.panel.get(), self.page.current()) {
            (Panel::Quick, Some(page)) => self.page_switches(page, style),
            (Panel::Quick, None) => (0..TILES.len()).filter(|&i| tile_on(i, style)).map(CcHit::Tile).collect(),
            _ => Vec::new(),
        };
        let goal = [f32::from(style.quick.brightness.unwrap_or(0)), f32::from(style.status.audio.level)].map(|v| v / 100.0);
        if self.fresh.replace(false) {
            self.lit.snap(&on);
            self.knobs.set(goal);
            return false;
        }
        let k = motion::progress(dt, motion::TAU_HOVER);
        let mut at = self.knobs.get();
        let mut moving = false;
        for (x, goal) in at.iter_mut().zip(goal) {
            let left = goal - *x;
            let near = left.abs() < 0.002;
            *x += if near { left } else { left * k };
            moving |= !near;
        }
        self.knobs.set(at);
        self.lit.step(&on, dt) | moving
    }

    /// Nút dưới con trỏ lún xuống cho tới khi nhả chuột.
    fn press(&self, hit: CcHit) {
        let key = match hit {
            CcHit::None => return,
            CcHit::TilePage(i) => CcHit::Tile(i),
            other => other,
        };
        self.glow.press(key);
        motion::request_frame(self.hwnd);
    }

    fn release(&self) {
        if self.glow.release() {
            motion::request_frame(self.hwnd);
        }
    }

    /// Vẽ nội dung của nút `hit` nằm trong ô `(x, y, w, h)`, co lại theo mức nhấn.
    fn touched(&self, rt: &ID2D1RenderTarget, hit: CcHit, (x, y, w, h): (f32, f32, f32, f32), draw: impl FnOnce()) {
        let touch = self.glow.touch(hit);
        let turn = if matches!(hit, CcHit::Settings | CcHit::NoticeSettings) { touch.spin() } else { 0.0 };
        // Biểu tượng nhỏ hơn ô chứa nó, nên nút nhỏ lún theo cỡ biểu tượng.
        let size = if w > 40.0 { w } else { 18.0 };
        placed(rt, (x + w * 0.5, y + h * 0.5), (touch.scale(size), turn, 0.0), draw);
    }

    /// Nền sáng của nút `hit`, đậm nhạt theo tiến độ hiệu ứng.
    fn paint_glow(&self, rt: &ID2D1RenderTarget, b: &Brushes, hit: CcHit, shape: &D2D1_ROUNDED_RECT) {
        let level = self.glow.of(hit);
        if level > 0.0 {
            // SAFETY: Đổi độ đậm của brush rồi tô trong phiên `BeginDraw`.
            unsafe {
                b.hover.SetOpacity(level);
                rt.FillRoundedRectangle(shape, &b.hover);
            }
        }
    }

    fn paint_quick(&self, rt: &ID2D1RenderTarget, style: &ControlStyle, b: &Brushes, px: f32) {
        let rad = style.radius * 0.5;
        let t = &self.text;
        for (i, item) in TILES.iter().enumerate() {
            let r = tile_rect(i);
            let lit = self.lit.of(CcHit::Tile(i));
            let on = lit > 0.5;
            let shape = rrect(r.left, r.top, TILE_W, TILE_H, rad);
            let fg = if on { &b.dark } else { &b.text };
            let shift = self.intro.shift((i / COLS) as f32 * 1.5);
            placed(rt, (0.0, 0.0), (1.0, 0.0, shift), || {
                self.touched(rt, CcHit::Tile(i), (r.left, r.top, TILE_W, TILE_H), || {
                    // SAFETY: Mọi brush và rect hợp lệ trong phiên `BeginDraw`.
                    unsafe {
                        rt.FillRoundedRectangle(&shape, &b.card);
                        b.accent.SetOpacity(lit);
                        rt.FillRoundedRectangle(&shape, &b.accent);
                        b.accent.SetOpacity(1.0);
                        self.paint_glow(rt, b, CcHit::Tile(i), &shape);
                        if !on {
                            let edge = rrect(r.left + px * 0.5, r.top + px * 0.5, TILE_W - px, TILE_H - px, rad);
                            rt.DrawRoundedRectangle(&edge, &b.border, px, None);
                        }
                    }
                    let mid = TILE_W * 0.5;
                    if matches!(item.kind, TileKind::Radio(..)) {
                        let split = D2D_RECT_F { left: r.left + mid, top: r.top, right: r.left + mid + px, bottom: r.bottom };
                        // SAFETY: Vạch chia hai nửa ô.
                        unsafe { rt.FillRectangle(&split, if on { &b.dark_line } else { &b.border }) };
                        t.draw(rt, item.icon, &t.icon_fmt, (r.left, r.top, mid, TILE_H), fg);
                        t.draw(rt, glyph::CHEVRON, &t.icon_small_fmt, (r.left + mid, r.top, mid, TILE_H), fg);
                    } else if matches!(item.kind, TileKind::Airplane | TileKind::Captions) {
                        t.draw(rt, item.icon, &t.icon_fmt, (r.left, r.top, TILE_W, TILE_H), fg);
                    } else {
                        t.draw(rt, item.icon, &t.icon_fmt, (r.left + mid - 26.0, r.top, 32.0, TILE_H), fg);
                        t.draw(rt, glyph::CHEVRON, &t.icon_small_fmt, (r.left + mid + 6.0, r.top, 16.0, TILE_H), fg);
                    }
                });
                let label = (r.left - 4.0, r.bottom + 5.0, TILE_W + 8.0, 18.0);
                t.draw(rt, item.label, &t.tile_fmt, label, &b.text);
            });
        }

        self.divider(rt, SLIDERS_Y - 8.0, b, px);
        let audio = style.status.audio;
        for (slider, y) in slider_rows(style) {
            placed(rt, (0.0, 0.0), (1.0, 0.0, self.intro.shift(3.0)), || {
                let [bright, loud] = self.knobs.get();
                let (icon, ratio) = match slider {
                    Slider::Brightness => (glyph::BRIGHTNESS, bright),
                    Slider::Volume => (glyph::volume(audio), loud),
                };
                let dimmed = slider == Slider::Volume && audio.muted;
                let (left, width) = slider_track();
                let cy = y + SLIDER_H * 0.5;
                if slider == Slider::Volume {
                    for (hit, x) in [(CcHit::Mute, PAD - 6.0), (CcHit::SoundPage, CC_W - PAD - 22.0)] {
                        self.paint_glow(rt, b, hit, &rrect(x, cy - 14.0, 28.0, 28.0, rad));
                    }
                    let more = (CC_W - PAD - 22.0, y, 28.0, SLIDER_H);
                    self.touched(rt, CcHit::SoundPage, more, || t.draw(rt, glyph::CHEVRON, &t.icon_small_fmt, more, &b.text));
                }
                let at = (PAD - 6.0, y, 28.0, SLIDER_H);
                let touch = if slider == Slider::Volume { CcHit::Mute } else { CcHit::None };
                self.touched(rt, touch, at, || t.draw(rt, icon, &t.icon_fmt, at, &b.text));
                let hot = self.glow.of(CcHit::Slider(slider));
                let knob = Vector2 { x: left + width * ratio, y: cy };
                let dot = |r: f32| D2D1_ELLIPSE { point: knob, radiusX: r, radiusY: r };
                let fill = if dimmed { &b.muted } else { &b.accent };
                // SAFETY: Rãnh, phần đã kéo và núm tròn hai lớp kiểu Windows 11.
                unsafe {
                    rt.FillRoundedRectangle(&rrect(left, cy - 2.0, width, 4.0, 2.0), &b.track);
                    rt.FillRoundedRectangle(&rrect(left, cy - 2.0, (width * ratio).max(4.0), 4.0, 2.0), fill);
                    rt.FillEllipse(&dot(8.0), &b.knob);
                    rt.FillEllipse(&dot(knob_dot(4.5, self.glow.touch(CcHit::Slider(slider)), hot)), fill);
                }
            });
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
            self.paint_glow(rt, b, hit, &rrect(r.left, r.top, FOOTER_BTN, FOOTER_BTN, rad));
            let at = (r.left, r.top, FOOTER_BTN, FOOTER_BTN);
            self.touched(rt, hit, at, || t.draw(rt, icon, &t.icon_fmt, at, &b.text));
        }
    }

    fn divider(&self, rt: &ID2D1RenderTarget, y: f32, b: &Brushes, px: f32) {
        let line = D2D_RECT_F { left: 0.0, top: y, right: CC_W, bottom: y + px };
        // SAFETY: Vạch chia ngang trong phiên `BeginDraw`.
        unsafe { rt.FillRectangle(&line, &b.border) };
    }

    fn paint_tray(&self, rt: &ID2D1RenderTarget, style: &ControlStyle, b: &Brushes) {
        for (i, item) in self.tray.borrow().iter().enumerate() {
            let r = tray_cell(i);
            self.paint_glow(rt, b, CcHit::Tray(i), &rrect(r.left, r.top, TRAY_CELL, TRAY_CELL, style.radius * 0.5));
            if let Some(pic) = &item.icon {
                let inset = (TRAY_CELL - TRAY_ICON) * 0.5;
                let touch = self.glow.touch(CcHit::Tray(i));
                let dy = touch.rise(1.0 / style.scale.max(0.1)) + self.intro.shift((i / TRAY_COLS) as f32);
                let center = (r.left + TRAY_CELL * 0.5, r.top + TRAY_CELL * 0.5);
                placed(rt, center, (touch.scale(TRAY_ICON), 0.0, dy), || {
                    draw_pic(rt, pic, r.left + inset, r.top + inset, TRAY_ICON, TRAY_ICON, 1.0);
                });
            }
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
    /// Ngày của tháng khác trên lịch.
    faint: ID2D1Brush,
    dark: ID2D1Brush,
    dark_line: ID2D1Brush,
    danger: ID2D1Brush,
}

impl Brushes {
    fn new(rt: &ID2D1RenderTarget, pal: &Palette) -> Option<Self> {
        let white = |a| solid(rt, Color::rgb(0xFFFFFF).alpha(a));
        let black = |a| solid(rt, Color::rgb(0x000000).alpha(a));
        Some(Self {
            bg: solid(rt, pal.panel)?,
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
            faint: solid(rt, pal.muted.alpha(0.45))?,
            dark: black(0.9)?,
            dark_line: black(0.16)?,
            danger: solid(rt, Color::rgb(0xFF7B72))?,
        })
    }
}

/// Bán kính chấm trong núm trượt: to ra khi trỏ vào, nhỏ lại khi đang giữ, như núm của Windows 11.
fn knob_dot(rest: f32, touch: Touch, hot: f32) -> f32 {
    rest + hot - 2.0 * touch.pressed()
}

fn tile_on(i: usize, style: &ControlStyle) -> bool {
    match TILES[i].kind {
        TileKind::Radio(kind, _) => radio_status(style.quick, kind) == RadioStatus::On,
        TileKind::Airplane => style.quick.airplane == RadioStatus::On,
        TileKind::Page(_) | TileKind::Captions => false,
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

fn tray_cell(i: usize) -> D2D_RECT_F {
    let left = TRAY_PAD + (i % TRAY_COLS) as f32 * TRAY_CELL;
    let top = TRAY_PAD + (i / TRAY_COLS) as f32 * TRAY_CELL;
    D2D_RECT_F { left, top, right: left + TRAY_CELL, bottom: top + TRAY_CELL }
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
        WM_APP_FRAME => {
            if st.visible.get() {
                st.paint();
            }
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_FADE_OUT => {
            motion::finish_fade_out(hwnd);
            LRESULT(0)
        }
        // Đang mờ dần để đóng thì không nhận thao tác nữa.
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_MOUSEMOVE | WM_MOUSEWHEEL | WM_CHAR
            if !st.visible.get() => LRESULT(0),
        WM_ACTIVATE if (wp.0 & 0xFFFF) == WA_INACTIVE as usize => {
            st.hide(true);
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => {
            if st.page.current().is_some() {
                st.show_page(None);
            } else {
                st.hide(false);
            }
            LRESULT(0)
        }
        // Alt+F4 chỉ đóng bảng: cửa sổ được dùng lại cho lần mở sau.
        WM_CLOSE => {
            st.hide(false);
            LRESULT(0)
        }
        WM_CHAR => {
            st.type_page(wp.0 as u32);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as f32;
            if matches!(st.panel.get(), Panel::Notices | Panel::Calendar) {
                st.wheel_notices(delta);
                return LRESULT(0);
            }
            st.scroll_page(-delta * 0.45);
            st.paint();
            LRESULT(0)
        }
        WM_TIMER if wp.0 == page::TIMER_PAGE => {
            st.reload_page();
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
            if let Some(i) = st.dragged_level() {
                st.drag_level(i, st.to_dip(x));
                return LRESULT(0);
            }
            let h = st.hit(x, y);
            if st.hovered.replace(h) != h {
                st.hide_tip();
                if matches!(h, CcHit::Tray(_)) {
                    // SAFETY: Hẹn hiện tên ứng dụng khi con trỏ dừng trên icon.
                    unsafe { SetTimer(Some(hwnd), TIMER_TIP, TIP_DELAY_MS, None) };
                }
                st.paint();
            }
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_TIP => {
            // SAFETY: Bộ hẹn chỉ dùng một lần.
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_TIP);
            }
            st.show_tip();
            LRESULT(0)
        }
        WM_APP_CLOSED => {
            if !st.visible.get() {
                st.forget_page();
            }
            // Chuyển từ bảng icon ẩn sang bảng khác cũng là đã đóng nó.
            if !st.visible.get() || st.panel.get() != Panel::Tray {
                (st.on_action)(ControlAction::Closed);
            }
            LRESULT(0)
        }
        WM_RBUTTONUP | WM_MBUTTONUP => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            if let CcHit::Tray(i) = st.hit(x, y) {
                st.click_tray(i, if msg == WM_RBUTTONUP { TrayMouse::Right } else { TrayMouse::Middle });
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            st.tracking.set(false);
            if st.dragging.get().is_none() && st.dragged_level().is_none() {
                st.release();
            }
            st.hide_tip();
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
            let hit = st.hit(x, y);
            st.press(hit);
            if matches!(hit, CcHit::Slider(_) | CcHit::Level(_)) {
                // SAFETY: Bắt chuột khi người dùng kéo thanh trượt.
                unsafe {
                    let _ = SetCapture(hwnd);
                }
            }
            match hit {
                CcHit::Slider(slider) => {
                    st.dragging.set(Some(slider));
                    st.drag_to(slider, x);
                }
                CcHit::Level(i) => st.drag_level(i, st.to_dip(x)),
                _ => {}
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            st.release();
            if st.dragging.take().is_some() | st.end_level_drag() {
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
