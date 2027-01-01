//! Start Menu theo bố cục Windows 11 thu gọn: ô tìm kiếm, "Đã ghim", "Tất cả ứng dụng",
//! chân menu có người dùng, Cài đặt và nút Nguồn.

use std::cell::{Cell, RefCell};
use std::mem::size_of;
use std::rc::Rc;
use std::time::{Duration, Instant};

use taskbar_core::color::{Color, Palette};
use taskbar_core::layout::{ACCOUNT_PIC, APP_ICON, DETAIL_ICON};
use taskbar_core::start::{Account, FootPanel, Kind, PowerKind, Section, StartAction, StartApp, StartState};
use windows::Foundation::Numerics::Vector2;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionDrawingSurface, CompositionGeometricClip, CompositionRoundedRectangleGeometry,
    CompositionStretch, CompositionSurfaceBrush, Compositor, ContainerVisual, SpriteVisual,
};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ELLIPSE, D2D1_ROUNDED_RECT, ID2D1Brush, ID2D1RenderTarget,
};
use windows::Win32::Graphics::Gdi::HBRUSH;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_BACK, VK_CONTROL, VK_DOWN, VK_ESCAPE,
    VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetForegroundWindow, GetWindowLongPtrW,
    HWND_TOPMOST, IDC_ARROW, IDC_HAND, LoadCursorW, RegisterClassExW, 
    SW_SHOWNOACTIVATE, SetCursor, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_CHAR, WM_CLOSE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_SETCURSOR, WM_TIMER, WNDCLASSEXW,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{Interface, PCWSTR, w};

use crate::glass::{self, GlassBrush};
use crate::{glyph, icons};
use crate::painter::{WarpPainter, draw_pic};
use crate::motion::{self, Bounce, Glow, Intro, Lap, TIMER_FADE_OUT, WM_APP_FRAME, placed};
use crate::text::TextEngine;

const START_CLASS: PCWSTR = w!("TaskbarUiStartMenu");
const WM_MOUSELEAVE: u32 = 0x02A3;

const MENU_W: f32 = 540.0;
const MENU_H: f32 = 372.0;
const PAD: f32 = 22.0;
const SEARCH_Y: f32 = 20.0;
const SEARCH_H: f32 = 34.0;
const LIST_TOP: f32 = SEARCH_Y + SEARCH_H + 10.0;
const FOOTER_H: f32 = 46.0;
/// Bảng tìm kiếm không có chân.
const FINDER_H: f32 = MENU_H - FOOTER_H + 4.0;
const LIST_H: f32 = MENU_H - LIST_TOP - FOOTER_H;
const LIST_W: f32 = MENU_W - PAD * 2.0;
const COLS: usize = 6;
const TILE_W: f32 = (LIST_W - TILE_GAP * (COLS - 1) as f32) / COLS as f32;
const TILE_H: f32 = 64.0;
const TILE_GAP: f32 = 4.0;
const HEAD_H: f32 = 30.0;
const SECTION_GAP: f32 = 6.0;
const ROW_H: f32 = 34.0;
const FOOT_BTN: f32 = 30.0;

/// Kết quả tìm kiếm: danh sách bên trái, khung chi tiết của ứng dụng đang chọn bên phải.
const RESULT_W: f32 = 288.0;
const BEST_H: f32 = 48.0;
const MORE_W: f32 = 30.0;
const PANE_X: f32 = PAD + RESULT_W + 10.0;
const PANE_W: f32 = LIST_W - RESULT_W - 10.0;
const PANE_H: f32 = LIST_H - 8.0;
const PANE_ACTIONS: f32 = 130.0;
const ACTION_H: f32 = 32.0;

const AVATAR: f32 = ACCOUNT_PIC;
/// Tên tài khoản, tính từ mép trái ô tài khoản.
const NAME_X: f32 = AVATAR + 16.0;
const NAME_MAX: f32 = 260.0;
const PANEL_ROW_H: f32 = 30.0;
const PANEL_PAD: f32 = 4.0;
type PanelItem = (&'static str, &'static str, StartAction);
const ACCOUNT_ITEMS: [PanelItem; 3] = [
    (glyph::PERSON, "Cài đặt tài khoản", StartAction::AccountSettings),
    (glyph::LOCK, "Khoá", StartAction::Lock),
    (glyph::SIGN_OUT, "Đăng xuất", StartAction::SignOut),
];
const POWER_ITEMS: [PanelItem; 4] = [
    (glyph::LOCK, "Khoá", StartAction::Lock),
    (glyph::SLEEP, "Ngủ", StartAction::Power(PowerKind::Sleep)),
    (glyph::POWER, "Tắt máy", StartAction::Power(PowerKind::Shutdown)),
    (glyph::RESTART, "Khởi động lại", StartAction::Power(PowerKind::Restart)),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StartHit {
    App(usize),
    /// Mũi tên cuối dòng kết quả: xem chi tiết mà chưa mở.
    More(usize),
    /// Lệnh trong khung chi tiết.
    Action(usize),
    Settings,
    Account,
    Power,
    PanelItem(usize),
    None,
}

#[derive(Clone, Copy, Debug)]
pub struct StartStyle {
    pub palette: Palette,
    pub radius: f32,
    pub show_border: bool,
    pub glass_on: bool,
    pub blur_sigma: f32,
    pub scale: f32,
    pub smooth_motion: bool,
}

struct StartInner {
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
    data: RefCell<StartState>,
    style: Cell<StartStyle>,
    account: RefCell<Account>,
    visible: Cell<bool>,
    last_dismissed: Cell<Option<Instant>>,
    hovered: Cell<StartHit>,
    glow: Glow<StartHit>,
    intro: Intro,
    /// Bảng nhỏ ở chân đang bật lên.
    foot: Cell<Bounce>,
    lap: Lap,
    /// Vị trí cuộn đang thấy, trượt dần tới `data.scroll`.
    scroll: Cell<f32>,
    tracking: Cell<bool>,
    on_action: Rc<dyn Fn(StartAction, Option<String>)>,
}

pub struct StartWindow {
    hwnd: HWND,
    inner: Rc<StartInner>,
}

impl StartWindow {
    pub fn new(
        comp: &Compositor,
        painter: Rc<WarpPainter>,
        text: Rc<TextEngine>,
        account: Account,
        on_action: impl Fn(StartAction, Option<String>) + 'static,
    ) -> windows::core::Result<Self> {
        let hinst = ensure_class();
        // SAFETY: Lớp `START_CLASS` đã đăng ký tĩnh.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                START_CLASS,
                w!("SmallTaskbar Start"),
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

        let inner = Rc::new(StartInner {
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
            data: RefCell::new(StartState::default()),
            style: Cell::new(StartStyle {
                palette: Palette::default(),
                radius: 4.0,
                show_border: false,
                glass_on: false,
                blur_sigma: 20.0,
                scale: 1.0,
                smooth_motion: false,
            }),
            account: RefCell::new(account),
            visible: Cell::new(false),
            last_dismissed: Cell::new(None),
            hovered: Cell::new(StartHit::None),
            glow: Glow::default(),
            intro: Intro::default(),
            foot: Cell::default(),
            lap: Lap::default(),
            scroll: Cell::new(0.0),
            tracking: Cell::new(false),
            on_action: Rc::new(on_action),
        });
        let raw = Rc::into_raw(Rc::clone(&inner));
        // SAFETY: Thu hồi đúng một lần trong `WM_NCDESTROY`.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize) };
        Ok(Self { hwnd, inner })
    }

    pub fn set_account(&self, account: Account) {
        if *self.inner.account.borrow() == account {
            return;
        }
        *self.inner.account.borrow_mut() = account;
        if self.inner.visible.get() {
            self.inner.paint();
        }
    }

    pub fn set_apps(&self, apps: Vec<StartApp>) {
        let changed = self.inner.data.borrow_mut().set_apps(apps);
        if changed && self.inner.visible.get() {
            self.inner.clamp_scroll();
            self.inner.paint();
        }
    }

    pub fn set_found(&self, query: &str, items: Vec<StartApp>) {
        let inner = &self.inner;
        if !inner.data.borrow_mut().set_found(query, items) || !inner.visible.get() {
            return;
        }
        let queued = std::mem::take(&mut inner.data.borrow_mut().enter_queued);
        if queued {
            inner.press_enter();
        } else {
            inner.clamp_scroll();
            inner.paint();
        }
    }

    /// Đưa bảng lên nhận phím; `true` nếu đã nhận được.
    pub fn focus(&self) -> bool {
        // SAFETY: Chỉ đổi foreground sang cửa sổ của chính ta.
        unsafe { SetForegroundWindow(self.hwnd).as_bool() && GetForegroundWindow() == self.hwnd }
    }

    pub fn is_visible(&self) -> bool {
        self.inner.visible.get()
    }

    pub fn hide(&self) {
        self.inner.hide(false);
    }

    pub fn toggle(
        &self,
        anchor_y: i32,
        above: bool,
        mon: (i32, i32, i32, i32),
        style: StartStyle,
        finder: bool,
    ) {
        // Start và Tìm kiếm dùng chung cửa sổ: đang mở bảng kia thì đổi nội dung tại chỗ.
        let switching = self.inner.visible.get();
        if switching && self.inner.data.borrow().finder == finder {
            self.inner.hide(false);
            return;
        }
        let just_closed = |t: Instant| t.elapsed() < Duration::from_millis(180);
        if !switching && self.inner.last_dismissed.get().is_some_and(just_closed) {
            return;
        }

        let scale = style.scale.max(0.5);
        let mon_lw = (mon.2 as f32 / scale).max(320.0);
        let mon_lh = (mon.3 as f32 / scale).max(320.0);
        let lw = MENU_W.min(mon_lw - 12.0);
        let lh = menu_height(finder).min(mon_lh - 60.0);
        let phys_w = (lw * scale).round().max(1.0) as i32;
        let phys_h = (lh * scale).round().max(1.0) as i32;
        let x = mon.0 + (mon.2 - phys_w) / 2;
        let y = if above {
            (anchor_y - phys_h - 6).max(mon.1 + 4)
        } else {
            (anchor_y + 6).min(mon.1 + mon.3 - phys_h - 4)
        };

        self.inner.style.set(style);
        self.inner.data.borrow_mut().reset_open(finder);
        self.inner.hovered.set(StartHit::None);
        self.inner.sync_surface_and_glass(phys_w, phys_h, &style);
        self.inner.snap();
        self.inner.intro.begin(above);
        self.inner.paint_sized(lw, lh);

        // SAFETY: Đặt vị trí và mở menu Start.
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
            if switching {
                return;
            }
            let slide = if above { 10.0 * scale } else { -10.0 * scale };
            motion::reveal(self.hwnd, &self.inner.compositor, &self.inner.root, slide, style.smooth_motion);
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = SetForegroundWindow(self.hwnd);
        }
        self.inner.visible.set(true);
    }
}

impl Drop for StartWindow {
    fn drop(&mut self) {
        self.inner.close_visuals();
        // SAFETY: Huỷ cửa sổ Start khi ứng dụng thoát.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

impl StartInner {
    fn hide(&self, from_deactivate: bool) {
        if !self.visible.replace(false) {
            return;
        }
        if from_deactivate {
            self.last_dismissed.set(Some(Instant::now()));
        }
        motion::fade_out(self.hwnd, &self.compositor, &self.root);
    }

    fn sync_surface_and_glass(&self, phys_w: i32, phys_h: i32, style: &StartStyle) {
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

        if let Ok(new_s) = self.painter.create_surface(phys_w, phys_h) {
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

    fn clamp_scroll(&self) {
        let mut data = self.data.borrow_mut();
        let max_scroll = (content_height(&data) - LIST_H).max(0.0);
        data.scroll = data.scroll.clamp(0.0, max_scroll);
    }

    fn ensure_selected_visible(&self) {
        let mut data = self.data.borrow_mut();
        let (top, height) = if data.sections.is_empty() {
            result_rows(&data).nth(data.selected).unwrap_or((0.0, 0.0))
        } else {
            let selected = data.selected;
            let Some((section, y)) = section_tops(&data).find(|(s, _)| selected < s.start + s.len) else {
                return;
            };
            let row = (selected - section.start) / COLS;
            // Hàng đầu của mục thì kéo luôn tiêu đề vào khung nhìn.
            if row == 0 {
                (y, HEAD_H + TILE_H)
            } else {
                (y + HEAD_H + row as f32 * (TILE_H + TILE_GAP), TILE_H)
            }
        };
        if data.searching() && data.selected == 0 {
            data.scroll = 0.0;
        } else if top < data.scroll {
            data.scroll = top;
        } else if top + height > data.scroll + LIST_H {
            data.scroll = top + height - LIST_H;
        }
    }

    fn hit(&self, x_px: i32, y_px: i32) -> StartHit {
        let scale = self.style.get().scale.max(0.1);
        let (x, y) = (x_px as f32 / scale, y_px as f32 / scale);
        let data = self.data.borrow();
        if let Some(panel) = data.panel {
            let (px, py, pw, ph) = panel_rect(panel);
            if x >= px && x < px + pw && y >= py && y < py + ph {
                let row = ((y - py - PANEL_PAD) / PANEL_ROW_H).max(0.0) as usize;
                return StartHit::PanelItem(row.min(panel_items(panel).len() - 1));
            }
        }
        if y >= MENU_H - FOOTER_H {
            if data.finder {
                return StartHit::None;
            }
            for (hit, bx) in footer_buttons() {
                if x >= bx && x < bx + FOOT_BTN {
                    return hit;
                }
            }
            if (PAD..PAD + self.account_width()).contains(&x) {
                return StartHit::Account;
            }
            return StartHit::None;
        }
        if !(PAD..PAD + LIST_W).contains(&x) || y < LIST_TOP {
            return StartHit::None;
        }
        let list_y = y - LIST_TOP + self.scroll.get();
        if data.sections.is_empty() {
            if x >= PANE_X {
                let row = (y - LIST_TOP - PANE_ACTIONS) / ACTION_H;
                let count = data.detail_actions().len() as f32;
                return if (0.0..count).contains(&row) { StartHit::Action(row as usize) } else { StartHit::None };
            }
            if x >= PAD + RESULT_W {
                return StartHit::None;
            }
            let row = result_rows(&data).position(|(top, height)| (top..top + height).contains(&list_y));
            return match row {
                Some(i) if x >= PAD + RESULT_W - MORE_W => StartHit::More(i),
                Some(i) => StartHit::App(i),
                None => StartHit::None,
            };
        }
        let col = ((x - PAD) / (TILE_W + TILE_GAP)) as usize;
        for (section, top) in section_tops(&data) {
            let grid_y = list_y - top - HEAD_H;
            if grid_y < 0.0 {
                return StartHit::None;
            }
            let index = (grid_y / (TILE_H + TILE_GAP)) as usize * COLS + col;
            if grid_y < grid_height(section) {
                return if index < section.len { StartHit::App(section.start + index) } else { StartHit::None };
            }
        }
        StartHit::None
    }

    fn fire_action(&self, action: StartAction) {
        let path = match action {
            StartAction::Launch(idx) | StartAction::RunAsAdmin(idx) => {
                self.data.borrow().item(idx).map(|a| a.path.clone())
            }
            StartAction::OpenLocation(idx) => self.data.borrow().item(idx).and_then(|a| a.target.clone()),
            _ => None,
        };
        self.hide(false);
        if action != StartAction::Close {
            (self.on_action)(action, path);
        }
    }

    /// Đoạn gõ vừa đổi: hiện ngay ứng dụng khớp, tệp tìm xong thì thêm vào sau.
    fn query_edited(&self) {
        self.snap();
        self.paint();
        let query = self.data.borrow().query.trim().to_owned();
        if !query.is_empty() {
            (self.on_action)(StartAction::Find, Some(query));
        }
    }

    fn press_enter(&self) {
        let action = {
            let mut data = self.data.borrow_mut();
            // Gõ nhanh rồi Enter: chờ tệp tìm xong, đừng vội mở web. Enter lần nữa thì mở luôn.
            if data.only_web_yet() && !data.enter_queued {
                data.enter_queued = true;
                return;
            }
            data.enter_action()
        };
        if let Some(action) = action {
            self.fire_action(action);
        }
    }

    fn click(&self, hit: StartHit) {
        let panel = self.data.borrow_mut().panel.take();
        let was_open = panel.is_some();
        match hit {
            StartHit::App(i) if !was_open => {
                let app = self.data.borrow().hits.get(i).copied();
                if let Some(app) = app {
                    self.fire_action(StartAction::Launch(app));
                }
            }
            StartHit::More(i) if !was_open => {
                self.data.borrow_mut().select(i);
                self.paint();
            }
            StartHit::Action(i) if !was_open => {
                let action = self.data.borrow().detail_actions().get(i).copied();
                if let Some(action) = action {
                    self.fire_action(action);
                }
            }
            StartHit::Settings => self.fire_action(StartAction::OpenSettings),
            StartHit::PanelItem(i) => {
                if let Some(panel) = panel {
                    self.fire_action(panel_items(panel)[i].2);
                }
            }
            StartHit::Power | StartHit::Account => {
                let wanted = if hit == StartHit::Power { FootPanel::Power } else { FootPanel::Account };
                self.data.borrow_mut().panel = (panel != Some(wanted)).then_some(wanted);
                self.paint();
            }
            // Bấm ra ngoài chỉ đóng bảng nhỏ, không mở nhầm ứng dụng bên dưới.
            StartHit::App(_) | StartHit::More(_) | StartHit::Action(_) | StartHit::None => {
                if was_open {
                    self.paint();
                }
            }
        }
    }

    /// Nút dưới con trỏ lún xuống cho tới khi nhả chuột.
    fn press(&self, hit: StartHit) {
        if hit != StartHit::None {
            self.glow.press(hit);
            motion::request_frame(self.hwnd);
        }
    }

    fn release(&self) {
        if self.glow.release() {
            motion::request_frame(self.hwnd);
        }
    }

    fn hover(&self, hit: StartHit) {
        if self.hovered.replace(hit) == hit {
            return;
        }
        if self.data.borrow().searching() {
            // Đang tìm thì chuột chỉ làm sáng dòng: Enter vẫn mở kết quả đang chọn, và khung chi tiết
            // không đổi khi rê chuột ngang qua danh sách.
        } else if let StartHit::App(i) = hit {
            let mut data = self.data.borrow_mut();
            data.selected = i;
            data.navigating = true;
        } else {
            // Rời chuột khỏi lưới thì bỏ tô.
            self.data.borrow_mut().navigating = false;
        }
        self.paint();
    }

    fn paint(&self) {
        let finder = self.data.borrow().finder;
        self.paint_sized(MENU_W, menu_height(finder));
    }

    /// Nội dung vừa đổi hẳn: vào chỗ ngay, không cuộn hay mờ từ trạng thái cũ sang.
    fn snap(&self) {
        self.glow.clear();
        self.scroll.set(self.data.borrow().scroll);
        self.lap.finish(self.hwnd, false);
    }

    /// Tiến các chuyển động tới thời điểm hiện tại; `true` nếu còn dở dang.
    fn advance(&self, data: &StartState) -> bool {
        let dt = self.lap.next();
        let mut hot = Vec::with_capacity(2);
        if data.navigating && !data.searching() {
            hot.push(StartHit::App(data.selected));
        }
        match self.hovered.get() {
            StartHit::App(_) if !data.searching() => {}
            StartHit::None => {}
            // Trỏ vào mũi tên thì cả dòng vẫn sáng.
            StartHit::More(i) => hot.extend([StartHit::App(i), StartHit::More(i)]),
            other => hot.push(other),
        }
        let opener = data.panel.map(|p| if p == FootPanel::Power { StartHit::Power } else { StartHit::Account });
        if let Some(opener) = opener.filter(|o| !hot.contains(o)) {
            hot.push(opener);
        }
        let glowing = self.glow.step(&hot, dt);
        let left = data.scroll - self.scroll.get();
        let near = left.abs() < 0.3;
        let step = if near { left } else { left * motion::progress(dt, motion::TAU_SCROLL) };
        self.scroll.set(self.scroll.get() + step);
        let mut foot = if data.panel.is_some() { self.foot.get() } else { Bounce::default() };
        let rising = data.panel.is_some() && foot.step(1.0, dt);
        self.foot.set(foot);
        glowing || rising || self.intro.moving() || !near
    }

    fn paint_sized(&self, w: f32, h: f32) {
        let Some(surface) = self.surface.borrow().clone() else {
            return;
        };
        let style = self.style.get();
        let scale = style.scale.max(0.1);
        let data = self.data.borrow();
        let moving = self.advance(&data);
        let scroll = self.scroll.get();
        let _ = self.painter.repaint(&surface, scale, |rt| {
            let Some(b) = Brushes::new(rt, &style.palette) else {
                return;
            };
            let px = 1.0 / scale;
            // SAFETY: Mọi brush và rect hợp lệ trong phiên `BeginDraw`.
            unsafe {
                rt.FillRoundedRectangle(&rrect(0.0, 0.0, w, h, style.radius), &b.bg);
            }
            self.paint_search(rt, &b, &data, style.radius * 0.5, px);

            let clip = D2D_RECT_F { left: 0.0, top: LIST_TOP, right: w, bottom: LIST_TOP + LIST_H };
            // SAFETY: `PushAxisAlignedClip` luôn đi cặp với `PopAxisAlignedClip` bên dưới.
            unsafe { rt.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
            if data.hits.is_empty() {
                let label = if data.apps.is_empty() { "Đang tải ứng dụng..." } else { "Gõ để tìm" };
                self.text.draw(rt, label, &self.text.tile_fmt, (PAD, LIST_TOP, LIST_W, LIST_H), &b.muted);
            } else if data.sections.is_empty() {
                self.paint_results(rt, &b, &data, style.radius * 0.5);
            } else {
                self.paint_grid(rt, &b, &data, style.radius * 0.5, px);
            }
            // SAFETY: Đóng vùng cắt vừa mở.
            unsafe { rt.PopAxisAlignedClip() };
            if data.searching() {
                self.paint_details(rt, &b, &data, style.radius * 0.5, px);
            }

            let total = content_height(&data);
            if total > LIST_H {
                let bar_h = (LIST_H * LIST_H / total).max(28.0);
                let y = LIST_TOP + scroll / (total - LIST_H) * (LIST_H - bar_h);
                let x = if data.searching() { PAD + RESULT_W + 3.0 } else { w - 9.0 };
                // SAFETY: Thanh cuộn mảnh ở lề phải của danh sách.
                unsafe { rt.FillRoundedRectangle(&rrect(x, y, 3.0, bar_h, 1.5), &b.track) };
            }
            if !data.finder {
                self.paint_footer(rt, &b, &data, style.radius * 0.5, px);
            }
            if style.show_border {
                let edge = rrect(px * 0.5, px * 0.5, w - px, h - px, style.radius);
                // SAFETY: Như trên.
                unsafe { rt.DrawRoundedRectangle(&edge, &b.border, px, None) };
            }
        });
        self.lap.finish(self.hwnd, moving);
    }

    /// Nền sáng của ô `hit`, đậm nhạt theo tiến độ hiệu ứng.
    fn paint_glow(&self, rt: &ID2D1RenderTarget, b: &Brushes, hit: StartHit, shape: &D2D1_ROUNDED_RECT) {
        let level = self.glow.of(hit);
        if level > 0.0 {
            // SAFETY: Đổi độ đậm của brush rồi tô trong phiên `BeginDraw`.
            unsafe {
                b.hover.SetOpacity(level);
                rt.FillRoundedRectangle(shape, &b.hover);
            }
        }
    }

    fn paint_search(&self, rt: &ID2D1RenderTarget, b: &Brushes, data: &StartState, rad: f32, px: f32) {
        let t = &self.text;
        // SAFETY: Ô tìm kiếm nền sẫm viền mảnh.
        unsafe {
            rt.FillRoundedRectangle(&rrect(PAD, SEARCH_Y, LIST_W, SEARCH_H, rad), &b.field);
            let edge = rrect(PAD + px * 0.5, SEARCH_Y + px * 0.5, LIST_W - px, SEARCH_H - px, rad);
            rt.DrawRoundedRectangle(&edge, &b.border, px, None);
            // Ô luôn nhận phím nên có vạch nhấn dưới đáy như ô nhập của Windows 11.
            rt.FillRoundedRectangle(&rrect(PAD + 2.0, SEARCH_Y + SEARCH_H - 2.0, LIST_W - 4.0, 2.0, 1.0), &b.accent);
        }
        t.draw(rt, glyph::SEARCH, &t.icon_fmt, (PAD + 4.0, SEARCH_Y, 32.0, SEARCH_H), &b.muted);
        let area = (PAD + 40.0, SEARCH_Y, LIST_W - 52.0, SEARCH_H);
        let caret = if data.query.is_empty() {
            t.draw(rt, "Tìm ứng dụng, tệp, cài đặt và web", &t.menu_fmt, area, &b.muted);
            0.0
        } else {
            t.draw(rt, &data.query, &t.menu_fmt, area, &b.text);
            t.measure_width(&data.query, &t.menu_fmt, area.2).min(area.2)
        };
        // SAFETY: Con trỏ nhập cuối đoạn đã gõ.
        unsafe { rt.FillRectangle(&rrect(area.0 + caret, SEARCH_Y + 9.0, 1.0, SEARCH_H - 18.0, 0.0).rect, &b.text) };
    }

    fn paint_icon(&self, rt: &ID2D1RenderTarget, b: &Brushes, app: &StartApp, x: f32, y: f32) {
        let size = APP_ICON;
        if let Some(pic) = &app.icon {
            draw_pic(rt, pic, x, y, size, size, 1.0);
        } else if let Some(icon) = kind_glyph(app.kind) {
            self.text.draw(rt, icon, &self.text.icon_dock_fmt, (x, y, size, size), &b.accent);
        } else {
            icons::draw_app_fallback(rt, x + size * 0.5, y + size * 0.5, size * 0.8, &b.muted);
        }
    }

    fn paint_grid(&self, rt: &ID2D1RenderTarget, b: &Brushes, data: &StartState, rad: f32, px: f32) {
        let t = &self.text;
        for (section, top) in section_tops(data) {
            let y0 = LIST_TOP + top - self.scroll.get();
            if y0 > LIST_TOP + LIST_H {
                break;
            }
            let shift = self.intro.shift((y0 - LIST_TOP).max(0.0) / TILE_H);
            placed(rt, (0.0, 0.0), (1.0, 0.0, shift), || {
                t.draw(rt, section.title, &t.heading_fmt, (PAD + 6.0, y0, LIST_W, HEAD_H), &b.text);
            });
            for i in 0..section.len {
                let x = PAD + (i % COLS) as f32 * (TILE_W + TILE_GAP);
                let y = y0 + HEAD_H + (i / COLS) as f32 * (TILE_H + TILE_GAP);
                if y + TILE_H < LIST_TOP || y > LIST_TOP + LIST_H {
                    continue;
                }
                let hit = section.start + i;
                let app = &data.apps[data.hits[hit]];
                let touch = self.glow.touch(StartHit::App(hit));
                // Hàng dưới vào chỗ sau hàng trên một nhịp.
                let shift = self.intro.shift((y - LIST_TOP).max(0.0) / TILE_H);
                placed(rt, (0.0, 0.0), (1.0, 0.0, shift), || {
                    self.paint_glow(rt, b, StartHit::App(hit), &rrect(x, y, TILE_W, TILE_H, rad));
                    let (ix, iy) = (x + (TILE_W - APP_ICON) * 0.5, y + 10.0);
                    let center = (ix + APP_ICON * 0.5, iy + APP_ICON * 0.5);
                    placed(rt, center, (touch.scale(APP_ICON), 0.0, touch.rise(px)), || self.paint_icon(rt, b, app, ix, iy));
                    t.draw(rt, &app.name, &t.tile_fmt, (x + 4.0, y + 39.0, TILE_W - 8.0, 20.0), &b.text);
                });
            }
        }
    }

    fn paint_results(&self, rt: &ID2D1RenderTarget, b: &Brushes, data: &StartState, rad: f32) {
        let t = &self.text;
        let offset = LIST_TOP - self.scroll.get();
        for (group, top) in group_tops(data) {
            t.draw(rt, group.title, &t.heading_fmt, (PAD + 6.0, offset + top, RESULT_W, HEAD_H), &b.text);
        }
        for (i, (top, height)) in result_rows(data).enumerate() {
            let y = offset + top;
            if y + height < LIST_TOP || y > LIST_TOP + LIST_H {
                continue;
            }
            let row = rrect(PAD, y + 1.0, RESULT_W, height - 2.0, rad);
            if data.selected == i {
                // SAFETY: Nền và vạch nhấn bên trái của dòng đang chọn.
                unsafe {
                    b.hover.SetOpacity(1.0);
                    rt.FillRoundedRectangle(&row, &b.hover);
                    let mark = rrect(PAD, y + (height - 16.0) * 0.5, 3.0, 16.0, 1.5);
                    rt.FillRoundedRectangle(&mark, &b.accent);
                }
            } else {
                self.paint_glow(rt, b, StartHit::App(i), &row);
            }
            let Some(app) = data.item(data.hits[i]) else {
                continue;
            };
            let (ix, iy) = (PAD + 12.0, y + (height - APP_ICON) * 0.5);
            let center = (ix + APP_ICON * 0.5, iy + APP_ICON * 0.5);
            let scale = self.glow.touch(StartHit::App(i)).scale(APP_ICON);
            placed(rt, center, (scale, 0.0, 0.0), || self.paint_icon(rt, b, app, ix, iy));
            let (x, w) = (PAD + 46.0, RESULT_W - 46.0 - MORE_W);
            if i == 0 {
                t.draw(rt, &app.name, &t.heading_fmt, (x, y + 6.0, w, 20.0), &b.text);
                t.draw(rt, kind_label(app), &t.tip_fmt, (x, y + 24.0, w, 18.0), &b.muted);
            } else {
                t.draw(rt, &app.name, &t.menu_fmt, (x, y, w, height), &b.text);
            }
            let more = (PAD + RESULT_W - MORE_W, y, MORE_W, height);
            self.paint_glow(rt, b, StartHit::More(i), &rrect(more.0 + 3.0, y + (height - 24.0) * 0.5, 24.0, 24.0, rad));
            let scale = self.glow.touch(StartHit::More(i)).scale(16.0);
            placed(rt, (more.0 + more.2 * 0.5, y + height * 0.5), (scale, 0.0, 0.0), || {
                t.draw(rt, glyph::CHEVRON, &t.icon_small_fmt, more, &b.muted);
            });
        }
    }

    /// Khung bên phải: icon lớn, tên và các lệnh của ứng dụng đang chọn.
    fn paint_details(&self, rt: &ID2D1RenderTarget, b: &Brushes, data: &StartState, rad: f32, px: f32) {
        let Some(app) = data.selected_app().and_then(|i| data.item(i)) else {
            return;
        };
        let t = &self.text;
        // SAFETY: Nền khung và vạch chia phía trên các lệnh.
        unsafe {
            rt.FillRoundedRectangle(&rrect(PANE_X, LIST_TOP, PANE_W, PANE_H, rad), &b.field);
            let y = LIST_TOP + PANE_ACTIONS - 7.0;
            rt.FillRectangle(&rrect(PANE_X + 12.0, y, PANE_W - 24.0, px, 0.0).rect, &b.border);
        }
        let x = PANE_X + (PANE_W - DETAIL_ICON) * 0.5;
        match app.big_icon.as_ref().or(app.icon.as_ref()) {
            Some(pic) => draw_pic(rt, pic, x, LIST_TOP + 16.0, DETAIL_ICON, DETAIL_ICON, 1.0),
            None if kind_glyph(app.kind).is_some() => {
                let area = (x, LIST_TOP + 16.0, DETAIL_ICON, DETAIL_ICON);
                t.draw(rt, kind_glyph(app.kind).unwrap_or_default(), &t.icon_big_fmt, area, &b.accent);
            }
            None => {
                let half = DETAIL_ICON * 0.5;
                icons::draw_app_fallback(rt, x + half, LIST_TOP + 16.0 + half, half * 1.6, &b.muted);
            }
        }
        t.draw(rt, &app.name, &t.tile_fmt, (PANE_X + 10.0, LIST_TOP + 72.0, PANE_W - 20.0, 20.0), &b.text);
        t.draw(rt, kind_label(app), &t.small_fmt, (PANE_X, LIST_TOP + 91.0, PANE_W, 18.0), &b.muted);
        if matches!(app.kind, Kind::Folder | Kind::File)
            && let Some((folder, _)) = app.path.rsplit_once('\\')
        {
            t.draw(rt, folder, &t.tile_fmt, (PANE_X + 10.0, LIST_TOP + 105.0, PANE_W - 20.0, 16.0), &b.muted);
        }
        for (i, action) in data.detail_actions().into_iter().enumerate() {
            let (icon, label) = match action {
                StartAction::RunAsAdmin(_) => (glyph::SHIELD, "Chạy với quyền quản trị"),
                StartAction::OpenLocation(_) => (glyph::FOLDER, "Mở vị trí file"),
                _ if app.kind == Kind::Web => (glyph::OPEN, "Tìm bằng trình duyệt"),
                _ => (glyph::OPEN, "Mở"),
            };
            let y = LIST_TOP + PANE_ACTIONS + i as f32 * ACTION_H;
            let row = rrect(PANE_X + 6.0, y + 1.0, PANE_W - 12.0, ACTION_H - 2.0, rad);
            if data.action == Some(i) {
                // SAFETY: Nền của lệnh đang chọn bằng bàn phím.
                unsafe {
                    b.hover.SetOpacity(1.0);
                    rt.FillRoundedRectangle(&row, &b.hover);
                }
            } else {
                self.paint_glow(rt, b, StartHit::Action(i), &row);
            }
            let scale = self.glow.touch(StartHit::Action(i)).scale(PANE_W);
            placed(rt, (PANE_X + PANE_W * 0.5, y + ACTION_H * 0.5), (scale, 0.0, 0.0), || {
                t.draw(rt, icon, &t.icon_fmt, (PANE_X + 8.0, y, 30.0, ACTION_H), &b.text);
                t.draw(rt, label, &t.tip_fmt, (PANE_X + 40.0, y, PANE_W - 48.0, ACTION_H), &b.text);
            });
        }
    }

    /// Ô tài khoản rộng vừa ảnh và tên.
    fn account_width(&self) -> f32 {
        NAME_X + self.text.measure_width(&self.account.borrow().name, &self.text.menu_fmt, NAME_MAX) + 12.0
    }

    fn paint_footer(&self, rt: &ID2D1RenderTarget, b: &Brushes, data: &StartState, rad: f32, px: f32) {
        let t = &self.text;
        let fy = MENU_H - FOOTER_H;
        // SAFETY: Dải chân sẫm và vạch chia.
        unsafe {
            rt.FillRectangle(&D2D_RECT_F { left: 0.0, top: fy, right: MENU_W, bottom: MENU_H }, &b.footer);
            rt.FillRectangle(&D2D_RECT_F { left: 0.0, top: fy, right: MENU_W, bottom: fy + px }, &b.border);
        }
        let account = self.account.borrow();
        let row = rrect(PAD, fy + 4.0, self.account_width(), FOOTER_H - 8.0, rad);
        self.paint_glow(rt, b, StartHit::Account, &row);
        let wide = self.account_width();
        let scale = self.glow.touch(StartHit::Account).scale(wide);
        placed(rt, (PAD + wide * 0.5, fy + FOOTER_H * 0.5), (scale, 0.0, 0.0), || {
            let (ax, ay) = (PAD + 6.0, fy + (FOOTER_H - AVATAR) * 0.5);
            if let Some(pic) = &account.pic {
                draw_pic(rt, pic, ax, ay, AVATAR, AVATAR, 1.0);
            } else {
                let radius = AVATAR * 0.5;
                let point = Vector2 { x: ax + radius, y: ay + radius };
                let initial: String = account.name.chars().take(1).flat_map(char::to_uppercase).collect();
                // SAFETY: Tài khoản chưa đặt ảnh thì vẽ chữ cái đầu trong hình tròn.
                unsafe { rt.FillEllipse(&D2D1_ELLIPSE { point, radiusX: radius, radiusY: radius }, &b.accent) };
                t.draw(rt, &initial, &t.clock_fmt, (ax, fy, AVATAR, FOOTER_H), &b.dark);
            }
            t.draw(rt, &account.name, &t.menu_fmt, (PAD + NAME_X, fy, NAME_MAX + 4.0, FOOTER_H), &b.text);
        });
        for (hit, x) in footer_buttons() {
            let y = fy + (FOOTER_H - FOOT_BTN) * 0.5;
            self.paint_glow(rt, b, hit, &rrect(x, y, FOOT_BTN, FOOT_BTN, rad));
            let icon = if hit == StartHit::Power { glyph::POWER } else { glyph::SETTINGS };
            let touch = self.glow.touch(hit);
            let turn = if hit == StartHit::Settings { touch.spin() } else { 0.0 };
            placed(rt, (x + FOOT_BTN * 0.5, y + FOOT_BTN * 0.5), (touch.scale(20.0), turn, 0.0), || {
                t.draw(rt, icon, &t.icon_fmt, (x, y, FOOT_BTN, FOOT_BTN), &b.text);
            });
        }

        let Some(panel) = data.panel else {
            return;
        };
        let (x, y, w, h) = panel_rect(panel);
        // Bật lên từ nút của nó ở chân bảng, rõ dần trong lúc nở.
        let grown = self.foot.get().x;
        let fade = [&b.panel, &b.border, &b.text];
        let opacity = |v: f32| {
            for brush in fade {
                // SAFETY: Brush của chính lượt vẽ này.
                unsafe { brush.SetOpacity(v.clamp(0.0, 1.0)) };
            }
        };
        opacity(grown * 1.4);
        let from = (x + if panel == FootPanel::Power { w - 20.0 } else { 20.0 }, y + h);
        placed(rt, from, (0.86 + 0.14 * grown, 0.0, 0.0), || {
            // SAFETY: Bảng nhỏ nổi trên lưới, nền đặc để không lẫn chữ bên dưới.
            unsafe {
                rt.FillRoundedRectangle(&rrect(x, y, w, h, rad * 2.0), &b.panel);
                rt.DrawRoundedRectangle(&rrect(x, y, w, h, rad * 2.0), &b.border, px, None);
            }
            for (i, (icon, label, _)) in panel_items(panel).iter().enumerate() {
                let ry = y + PANEL_PAD + i as f32 * PANEL_ROW_H;
                let row = rrect(x + PANEL_PAD, ry, w - PANEL_PAD * 2.0, PANEL_ROW_H, rad);
                self.paint_glow(rt, b, StartHit::PanelItem(i), &row);
                let scale = self.glow.touch(StartHit::PanelItem(i)).scale(w);
                placed(rt, (x + w * 0.5, ry + PANEL_ROW_H * 0.5), (scale, 0.0, 0.0), || {
                    t.draw(rt, icon, &t.icon_fmt, (x + 8.0, ry, 32.0, PANEL_ROW_H), &b.text);
                    t.draw(rt, label, &t.menu_fmt, (x + 46.0, ry, w - 54.0, PANEL_ROW_H), &b.text);
                });
            }
        });
        opacity(1.0);
    }
}

fn kind_label(app: &StartApp) -> &'static str {
    if app.system { "Công cụ hệ thống" } else { app.kind.label() }
}

/// Ký hiệu cho loại kết quả không có icon riêng.
fn kind_glyph(kind: Kind) -> Option<&'static str> {
    match kind {
        Kind::Setting => Some(glyph::SETTINGS),
        Kind::Web => Some(glyph::GLOBE),
        Kind::Folder => Some(glyph::FOLDER),
        Kind::App | Kind::File => None,
    }
}

/// Chiều cao dòng thứ `i`; kết quả phù hợp nhất cao hơn.
fn row_height(i: usize) -> f32 {
    if i == 0 { BEST_H } else { ROW_H }
}

/// Các nhóm kết quả cùng toạ độ `y` (tính từ đầu nội dung cuộn) của tiêu đề.
fn group_tops(data: &StartState) -> impl Iterator<Item = (Section, f32)> + '_ {
    data.groups.iter().scan(0.0, |y, &group| {
        let top = *y;
        *y += HEAD_H + row_height(group.start) * group.len as f32 + SECTION_GAP;
        Some((group, top))
    })
}

/// Toạ độ `y` và chiều cao của từng kết quả, theo thứ tự trong `hits`.
fn result_rows(data: &StartState) -> impl Iterator<Item = (f32, f32)> + '_ {
    group_tops(data).flat_map(|(group, top)| {
        let height = row_height(group.start);
        (0..group.len).map(move |i| (top + HEAD_H + i as f32 * height, height))
    })
}

fn grid_height(section: Section) -> f32 {
    section.len.div_ceil(COLS) as f32 * (TILE_H + TILE_GAP)
}

/// Các mục của lưới cùng toạ độ `y` (tính từ đầu nội dung cuộn) của tiêu đề.
fn section_tops(data: &StartState) -> impl Iterator<Item = (Section, f32)> + '_ {
    data.sections.iter().scan(0.0, |y, &section| {
        let top = *y;
        *y += HEAD_H + grid_height(section) + SECTION_GAP;
        Some((section, top))
    })
}

fn content_height(data: &StartState) -> f32 {
    if data.sections.is_empty() {
        return result_rows(data).last().map_or(0.0, |(top, height)| top + height);
    }
    section_tops(data).last().map_or(0.0, |(s, top)| top + HEAD_H + grid_height(s) + SECTION_GAP)
}

fn menu_height(finder: bool) -> f32 {
    if finder { FINDER_H } else { MENU_H }
}

fn footer_buttons() -> [(StartHit, f32); 2] {
    let power = MENU_W - PAD - FOOT_BTN;
    [(StartHit::Settings, power - FOOT_BTN - 4.0), (StartHit::Power, power)]
}

fn panel_items(panel: FootPanel) -> &'static [PanelItem] {
    match panel {
        FootPanel::Account => &ACCOUNT_ITEMS,
        FootPanel::Power => &POWER_ITEMS,
    }
}

fn panel_rect(panel: FootPanel) -> (f32, f32, f32, f32) {
    let h = panel_items(panel).len() as f32 * PANEL_ROW_H + PANEL_PAD * 2.0;
    let (x, w) = match panel {
        FootPanel::Account => (PAD, 184.0),
        FootPanel::Power => (MENU_W - PAD - 156.0, 156.0),
    };
    (x, MENU_H - FOOTER_H - h - 4.0, w, h)
}

struct Brushes {
    bg: ID2D1Brush,
    panel: ID2D1Brush,
    field: ID2D1Brush,
    footer: ID2D1Brush,
    hover: ID2D1Brush,
    border: ID2D1Brush,
    track: ID2D1Brush,
    accent: ID2D1Brush,
    text: ID2D1Brush,
    muted: ID2D1Brush,
    dark: ID2D1Brush,
}

impl Brushes {
    fn new(rt: &ID2D1RenderTarget, pal: &Palette) -> Option<Self> {
        Some(Self {
            bg: solid(rt, pal.panel)?,
            panel: solid(rt, Color::rgb(0x2E2E2E))?,
            field: solid(rt, Color::rgb(0x000000).alpha(0.22))?,
            footer: solid(rt, Color::rgb(0x000000).alpha(0.18))?,
            hover: solid(rt, pal.hover)?,
            border: solid(rt, pal.border)?,
            track: solid(rt, Color::rgb(0xFFFFFF).alpha(0.35))?,
            accent: solid(rt, pal.accent)?,
            text: solid(rt, pal.text)?,
            muted: solid(rt, pal.muted)?,
            dark: solid(rt, Color::rgb(0x000000).alpha(0.9))?,
        })
    }
}

fn solid(rt: &ID2D1RenderTarget, c: Color) -> Option<ID2D1Brush> {
    // SAFETY: `rt` đang trong `BeginDraw`.
    unsafe {
        rt.CreateSolidColorBrush(
            &D2D1_COLOR_F {
                r: f32::from(c.r) / 255.0,
                g: f32::from(c.g) / 255.0,
                b: f32::from(c.b) / 255.0,
                a: c.a.clamp(0.0, 1.0),
            },
            None,
        )
        .ok()
        .map(Into::into)
    }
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
    // SAFETY: Đăng ký lớp cửa sổ Start tĩnh.
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            hCursor: cursor,
            hbrBackground: HBRUSH::default(),
            lpszClassName: START_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);
        hinst
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: `GWLP_USERDATA` chỉ gán từ `Rc::into_raw` của `StartInner`.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const StartInner;
    if ptr.is_null() {
        // SAFETY: Chưa gắn state.
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    if msg == WM_NCDESTROY {
        // SAFETY: Thu hồi đúng một lần khi huỷ cửa sổ Start.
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
        WM_CHAR | WM_KEYDOWN | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEWHEEL | WM_MOUSEMOVE if !st.visible.get() => LRESULT(0),
        WM_ACTIVATE if (wp.0 & 0xFFFF) == WA_INACTIVE as usize => {
            st.hide(true);
            LRESULT(0)
        }
        // Alt+F4 chỉ đóng bảng: cửa sổ được dùng lại cho lần mở sau.
        WM_CLOSE => {
            st.hide(false);
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wp.0 as u32)
                && !ch.is_control()
            {
                st.data.borrow_mut().push_char(ch);
                st.query_edited();
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wp.0 as u16;
            if vk == VK_ESCAPE.0 {
                let close = st.data.borrow_mut().clear_or_close();
                if close {
                    st.hide(false);
                } else {
                    st.snap();
                    st.paint();
                }
            } else if vk == VK_BACK.0 {
                st.data.borrow_mut().backspace();
                st.query_edited();
            } else if vk == VK_RETURN.0 {
                // Ctrl+Shift+Enter mở với quyền quản trị, như ô tìm kiếm của Windows.
                // SAFETY: Đọc trạng thái phím của luồng hiện tại.
                let admin = unsafe { GetKeyState(VK_CONTROL.0.into()) < 0 && GetKeyState(VK_SHIFT.0.into()) < 0 };
                if admin && st.data.borrow().searching() {
                    let actions = st.data.borrow().detail_actions();
                    if let Some(elevated) = actions.into_iter().find(|a| matches!(a, StartAction::RunAsAdmin(_))) {
                        st.fire_action(elevated);
                    }
                } else {
                    st.press_enter();
                }
            } else if vk == VK_LEFT.0 || vk == VK_RIGHT.0 {
                st.data.borrow_mut().move_side(vk == VK_RIGHT.0);
                st.ensure_selected_visible();
                st.paint();
            } else if vk == VK_UP.0 || vk == VK_DOWN.0 {
                st.data.borrow_mut().move_row(vk == VK_DOWN.0, COLS);
                st.ensure_selected_visible();
                st.paint();
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as f32;
            st.data.borrow_mut().scroll -= delta * 0.45;
            st.clamp_scroll();
            st.paint();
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
            st.hover(st.hit(x, y));
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            st.tracking.set(false);
            st.release();
            st.hover(StartHit::None);
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let interactive = st.hovered.get() != StartHit::None;
            let id = if interactive { IDC_HAND } else { IDC_ARROW };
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
            st.press(st.hit(x, y));
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            st.release();
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            st.click(st.hit(x, y));
            LRESULT(0)
        }
        // SAFETY: Chuyển tiếp mặc định.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}
