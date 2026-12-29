//! Start Menu riêng của TaskbarUI: bo góc `4 px`, không viền, kính mờ `Translucent`,
//! tìm kiếm tiếng Việt không dấu, lưới ứng dụng 5 cột, cuộn chuột, điều hướng phím và nút nguồn 2 bước.

use std::cell::{Cell, RefCell};
use std::mem::size_of;
use std::rc::Rc;
use std::time::{Duration, Instant};

use taskbar_core::color::{Color, Palette};
use taskbar_core::start::{PowerKind, StartAction, StartApp, StartState};
use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionDrawingSurface, CompositionGeometricClip, CompositionRoundedRectangleGeometry,
    CompositionStretch, CompositionSurfaceBrush, Compositor, ContainerVisual, SpriteVisual,
};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    D2D1_ROUNDED_RECT, ID2D1Brush, ID2D1RenderTarget,
};
use windows::Win32::Graphics::Gdi::{CreateRectRgn, CreateRoundRectRgn, DeleteObject, HBRUSH, SetWindowRgn};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_BACK, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN,
    VK_RIGHT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW,
    HWND_TOPMOST, IDC_ARROW, IDC_HAND, KillTimer, LoadCursorW, RegisterClassExW, SW_HIDE,
    SW_SHOWNOACTIVATE, SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_CHAR, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_SETCURSOR, WM_TIMER, WNDCLASSEXW,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{Interface, PCWSTR, w};

use crate::glass::{self, GlassBrush};
use crate::painter::{WarpPainter, draw_pic};
use crate::spring;
use crate::text::TextEngine;

const START_CLASS: PCWSTR = w!("TaskbarUiStartMenu");
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_CONFIRM: usize = 1;
const CONFIRM_TIMEOUT_MS: u32 = 4_000;

const MENU_W: f32 = 540.0;
const MENU_H: f32 = 500.0;
const PAD: f32 = 16.0;
const SEARCH_Y: f32 = 16.0;
const SEARCH_H: f32 = 38.0;
const LIST_TOP: f32 = SEARCH_Y + SEARCH_H + 14.0;
const FOOTER_H: f32 = 52.0;
const LIST_H: f32 = MENU_H - LIST_TOP - FOOTER_H - 6.0;
const COLS: usize = 5;
const TILE_H: f32 = 82.0;
const TILE_GAP: f32 = 6.0;
const ROW_H: f32 = 44.0;
const ROW_GAP: f32 = 2.0;
const PWR_W: f32 = 34.0;
const PWR_H: f32 = 32.0;
const PWR_GAP: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FooterHit {
    Settings,
    Lock,
    Sleep,
    Restart,
    Shutdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StartHit {
    App(usize),
    Footer(FooterHit),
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
    username: RefCell<String>,
    visible: Cell<bool>,
    last_dismissed: Cell<Option<Instant>>,
    hovered_footer: Cell<Option<FooterHit>>,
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
        username: String,
        on_action: impl Fn(StartAction, Option<String>) + 'static,
    ) -> windows::core::Result<Self> {
        let hinst = ensure_class();
        // SAFETY: Lớp `START_CLASS` đã đăng ký tĩnh.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                START_CLASS,
                w!("TaskbarUI Start"),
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
            username: RefCell::new(username),
            visible: Cell::new(false),
            last_dismissed: Cell::new(None),
            hovered_footer: Cell::new(None),
            tracking: Cell::new(false),
            on_action: Rc::new(on_action),
        });
        let raw = Rc::into_raw(Rc::clone(&inner));
        // SAFETY: Thu hồi đúng một lần trong `WM_NCDESTROY`.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize) };
        Ok(Self { hwnd, inner })
    }

    pub fn set_apps(&self, apps: Vec<StartApp>) {
        self.inner.data.borrow_mut().set_apps(apps);
        if self.inner.visible.get() {
            self.inner.paint();
        }
    }

    pub fn is_visible(&self) -> bool {
        self.inner.visible.get()
    }

    pub fn hide(&self) {
        self.inner.hide(false);
    }

    pub fn toggle(
        &self,
        anchor_x: i32,
        anchor_y: i32,
        above: bool,
        mon: (i32, i32, i32, i32),
        style: StartStyle,
    ) {
        if self.inner.visible.get() {
            self.inner.hide(false);
            return;
        }
        // Tránh bật lại ngay khi click nút Start trên thanh vừa làm mất focus menu Start.
        if self
            .inner
            .last_dismissed
            .get()
            .is_some_and(|t| t.elapsed() < Duration::from_millis(180))
        {
            return;
        }

        let scale = style.scale.max(0.5);
        let mon_lw = (mon.2 as f32 / scale).max(320.0);
        let mon_lh = (mon.3 as f32 / scale).max(320.0);
        let lw = MENU_W.min(mon_lw - 12.0);
        let lh = MENU_H.min(mon_lh - 60.0);
        let phys_w = (lw * scale).round().max(1.0) as i32;
        let phys_h = (lh * scale).round().max(1.0) as i32;
        let x = anchor_x.clamp(mon.0 + 4, (mon.0 + mon.2 - phys_w - 4).max(mon.0 + 4));
        let y = if above {
            (anchor_y - phys_h - 6).max(mon.1 + 4)
        } else {
            (anchor_y + 6).min(mon.1 + mon.3 - phys_h - 4)
        };

        self.inner.style.set(style);
        self.inner.data.borrow_mut().reset_open();
        self.inner.hovered_footer.set(None);
        self.inner.sync_surface_and_glass(phys_w, phys_h, &style);
        self.inner.paint_sized(lw, lh);

        // SAFETY: Đặt vị trí, cắt bo góc 4 px và mở menu Start.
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
                    duration: ((0.24_f64 / std::f64::consts::TAU) * 10_000_000.0).round() as i64,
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
        self.data.borrow_mut().confirm_power = None;
        // SAFETY: Huỷ bộ đếm xác nhận và ẩn cửa sổ Start.
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_CONFIRM);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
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

    fn content_height(data: &StartState) -> f32 {
        if data.query.trim().is_empty() {
            let rows = data.hits.len().div_ceil(COLS);
            rows as f32 * (TILE_H + TILE_GAP)
        } else {
            data.hits.len() as f32 * (ROW_H + ROW_GAP)
        }
    }

    fn clamp_scroll(&self) {
        let mut data = self.data.borrow_mut();
        let max_scroll = (Self::content_height(&data) - LIST_H).max(0.0);
        data.scroll = data.scroll.clamp(0.0, max_scroll);
    }

    fn ensure_selected_visible(&self) {
        let mut data = self.data.borrow_mut();
        let (y0, y1) = if data.query.trim().is_empty() {
            let row = data.selected / COLS;
            let top = row as f32 * (TILE_H + TILE_GAP);
            (top, top + TILE_H)
        } else {
            let top = data.selected as f32 * (ROW_H + ROW_GAP);
            (top, top + ROW_H)
        };
        if y0 < data.scroll {
            data.scroll = y0;
        } else if y1 > data.scroll + LIST_H {
            data.scroll = (y1 - LIST_H).max(0.0);
        }
    }

    fn footer_rects(w: f32, h: f32) -> [(FooterHit, D2D_RECT_F); 5] {
        let y = h - FOOTER_H + (FOOTER_H - PWR_H) * 0.5;
        let items = [
            FooterHit::Shutdown,
            FooterHit::Restart,
            FooterHit::Sleep,
            FooterHit::Lock,
            FooterHit::Settings,
        ];
        let mut right = w - PAD;
        let mut out = [(FooterHit::Settings, D2D_RECT_F::default()); 5];
        for (idx, kind) in items.iter().enumerate() {
            let left = right - PWR_W;
            out[idx] = (
                *kind,
                D2D_RECT_F {
                    left,
                    top: y,
                    right,
                    bottom: y + PWR_H,
                },
            );
            right = left - PWR_GAP;
        }
        out
    }

    fn hit(&self, x_px: i32, y_px: i32) -> StartHit {
        let scale = self.style.get().scale.max(0.1);
        let x = x_px as f32 / scale;
        let y = y_px as f32 / scale;
        for (kind, r) in Self::footer_rects(MENU_W, MENU_H) {
            if x >= r.left && x < r.right && y >= r.top && y < r.bottom {
                return StartHit::Footer(kind);
            }
        }
        if x < PAD || x > MENU_W - PAD || y < LIST_TOP || y > LIST_TOP + LIST_H {
            return StartHit::None;
        }
        let data = self.data.borrow();
        let rel_x = x - PAD;
        let rel_y = y - LIST_TOP + data.scroll;
        let area_w = MENU_W - PAD * 2.0 - 8.0;
        if data.query.trim().is_empty() {
            let tile_w = (area_w - TILE_GAP * (COLS - 1) as f32) / COLS as f32;
            let col = (rel_x / (tile_w + TILE_GAP)) as usize;
            let row = (rel_y / (TILE_H + TILE_GAP)) as usize;
            let idx = row * COLS + col;
            if col < COLS && idx < data.hits.len() {
                return StartHit::App(idx);
            }
        } else {
            let idx = (rel_y / (ROW_H + ROW_GAP)) as usize;
            if idx < data.hits.len() {
                return StartHit::App(idx);
            }
        }
        StartHit::None
    }

    fn fire_action(&self, action: StartAction) {
        let path = match action {
            StartAction::Launch(idx) => {
                let p = self.data.borrow().apps.get(idx).map(|a| a.path.clone());
                self.hide(false);
                p
            }
            StartAction::Close => {
                self.hide(false);
                return;
            }
            StartAction::OpenSettings | StartAction::Lock | StartAction::Power(_) => {
                self.hide(false);
                None
            }
        };
        (self.on_action)(action, path);
    }

    fn handle_footer_click(&self, kind: FooterHit) {
        let power = match kind {
            FooterHit::Settings => return self.fire_action(StartAction::OpenSettings),
            FooterHit::Lock => return self.fire_action(StartAction::Lock),
            FooterHit::Sleep => PowerKind::Sleep,
            FooterHit::Restart => PowerKind::Restart,
            FooterHit::Shutdown => PowerKind::Shutdown,
        };
        let confirmed = self.data.borrow_mut().press_power(power);
        if let Some(p) = confirmed {
            self.fire_action(StartAction::Power(p));
        } else {
            // SAFETY: Tự huỷ trạng thái chờ xác nhận nguồn sau 4 giây.
            unsafe {
                let _ = SetTimer(Some(self.hwnd), TIMER_CONFIRM, CONFIRM_TIMEOUT_MS, None);
            }
            self.paint();
        }
    }

    fn paint(&self) {
        self.paint_sized(MENU_W, MENU_H);
    }

    fn paint_sized(&self, w: f32, h: f32) {
        let Some(surface) = self.surface.borrow().clone() else {
            return;
        };
        let style = self.style.get();
        let pal = style.palette;
        let rad = style.radius;
        let scale = style.scale.max(0.1);
        let b = 1.0 / scale;
        let data = self.data.borrow();
        let username = self.username.borrow();
        let hover_footer = self.hovered_footer.get();

        let _ = self.painter.repaint(&surface, scale, |rt| {
            let (Some(bg_b), Some(box_b), Some(hov_b), Some(sel_b), Some(div_b), Some(acc_b), Some(txt_b), Some(mut_b), Some(red_b)) = (
                solid(rt, pal.popup_bg),
                solid(rt, Color::rgb(0xFFFFFF).alpha(0.07)),
                solid(rt, pal.hover),
                solid(rt, pal.active_bg),
                solid(rt, pal.divider),
                solid(rt, pal.accent),
                solid(rt, pal.text),
                solid(rt, pal.muted),
                solid(rt, Color::rgb(0xFF7B72)),
            ) else {
                return;
            };
            // SAFETY: Mọi đối tượng vẽ hợp lệ trong `BeginDraw`.
            unsafe {
                let outer = rrect(0.0, 0.0, w, h, rad);
                rt.FillRoundedRectangle(&outer, &bg_b);
                if style.show_border
                    && let Some(bb) = solid(rt, pal.border)
                {
                    rt.DrawRoundedRectangle(&rrect(b * 0.5, b * 0.5, w - b, h - b, rad), &bb, b, None);
                }

                // 1. Ô tìm kiếm (auto-focus, vạch nhấn dưới đáy).
                let search_w = w - PAD * 2.0;
                rt.FillRoundedRectangle(&rrect(PAD, SEARCH_Y, search_w, SEARCH_H, rad), &box_b);
                rt.FillRectangle(
                    &D2D_RECT_F {
                        left: PAD,
                        top: SEARCH_Y + SEARCH_H - 1.5,
                        right: PAD + search_w,
                        bottom: SEARCH_Y + SEARCH_H,
                    },
                    &acc_b,
                );
                let (s_text, s_fg) = if data.query.is_empty() {
                    ("Tìm ứng dụng (gõ để lọc, Enter để mở)...", &mut_b)
                } else {
                    (data.query.as_str(), &txt_b)
                };
                if let Ok(tl) = self.text.layout(s_text, &self.text.menu_fmt, search_w - 24.0, SEARCH_H, false) {
                    rt.DrawTextLayout(
                        Vector2 {
                            x: PAD + 12.0,
                            y: SEARCH_Y,
                        },
                        &tl,
                        s_fg,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                }

                // 2. Vùng lưới/danh sách ứng dụng (có cắt clip & cuộn).
                let list_rect = D2D_RECT_F {
                    left: PAD,
                    top: LIST_TOP,
                    right: w - PAD,
                    bottom: LIST_TOP + LIST_H,
                };
                rt.PushAxisAlignedClip(&list_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                let area_w = w - PAD * 2.0 - 8.0;
                if data.hits.is_empty() {
                    if let Ok(tl) = self.text.layout("Không tìm thấy ứng dụng", &self.text.date_fmt, area_w, LIST_H, false) {
                        rt.DrawTextLayout(
                            Vector2 { x: PAD, y: LIST_TOP },
                            &tl,
                            &mut_b,
                            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                        );
                    }
                } else if data.query.trim().is_empty() {
                    let tile_w = (area_w - TILE_GAP * (COLS - 1) as f32) / COLS as f32;
                    for (hit_i, &app_i) in data.hits.iter().enumerate() {
                        let col = hit_i % COLS;
                        let row = hit_i / COLS;
                        let tx = PAD + col as f32 * (tile_w + TILE_GAP);
                        let ty = LIST_TOP + row as f32 * (TILE_H + TILE_GAP) - data.scroll;
                        if ty + TILE_H < LIST_TOP || ty > LIST_TOP + LIST_H {
                            continue;
                        }
                        let selected = hit_i == data.selected;
                        let hovered = data.hovered == Some(hit_i);
                        if selected {
                            rt.FillRoundedRectangle(&rrect(tx, ty, tile_w, TILE_H, rad), &sel_b);
                        } else if hovered {
                            rt.FillRoundedRectangle(&rrect(tx, ty, tile_w, TILE_H, rad), &hov_b);
                        }
                        let app = &data.apps[app_i];
                        let isz = 32.0;
                        let ix = tx + (tile_w - isz) * 0.5;
                        let iy = ty + 12.0;
                        if let Some(pic) = &app.icon {
                            draw_pic(rt, pic, ix, iy, isz, isz, 1.0);
                        } else {
                            rt.FillRoundedRectangle(&rrect(ix + 4.0, iy + 4.0, isz - 8.0, isz - 8.0, rad), &hov_b);
                        }
                        if let Ok(tl) = self.text.layout(&app.name, &self.text.date_fmt, tile_w - 6.0, 26.0, false) {
                            rt.DrawTextLayout(
                                Vector2 {
                                    x: tx + 3.0,
                                    y: ty + 50.0,
                                },
                                &tl,
                                if selected || hovered { &txt_b } else { &mut_b },
                                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                            );
                        }
                    }
                } else {
                    for (hit_i, &app_i) in data.hits.iter().enumerate() {
                        let ry = LIST_TOP + hit_i as f32 * (ROW_H + ROW_GAP) - data.scroll;
                        if ry + ROW_H < LIST_TOP || ry > LIST_TOP + LIST_H {
                            continue;
                        }
                        let selected = hit_i == data.selected;
                        let hovered = data.hovered == Some(hit_i);
                        if selected {
                            rt.FillRoundedRectangle(&rrect(PAD, ry, area_w, ROW_H, rad), &sel_b);
                        } else if hovered {
                            rt.FillRoundedRectangle(&rrect(PAD, ry, area_w, ROW_H, rad), &hov_b);
                        }
                        let app = &data.apps[app_i];
                        let isz = 24.0;
                        let iy = ry + (ROW_H - isz) * 0.5;
                        if let Some(pic) = &app.icon {
                            draw_pic(rt, pic, PAD + 10.0, iy, isz, isz, 1.0);
                        } else {
                            rt.FillRoundedRectangle(&rrect(PAD + 12.0, iy + 2.0, isz - 4.0, isz - 4.0, rad), &hov_b);
                        }
                        let label_w = area_w - 150.0;
                        if let Ok(tl) = self.text.layout(&app.name, &self.text.menu_fmt, label_w, ROW_H, false) {
                            rt.DrawTextLayout(
                                Vector2 {
                                    x: PAD + 44.0,
                                    y: ry,
                                },
                                &tl,
                                &txt_b,
                                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                            );
                        }
                        if !app.folder.is_empty()
                            && let Ok(tl) = self.text.layout(&app.folder, &self.text.status_fmt, 92.0, ROW_H, false)
                        {
                            rt.DrawTextLayout(
                                Vector2 {
                                    x: PAD + area_w - 98.0,
                                    y: ry,
                                },
                                &tl,
                                &mut_b,
                                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                            );
                        }
                    }
                }
                rt.PopAxisAlignedClip();

                // Thanh cuộn mảnh bên phải nếu vượt chiều cao.
                let total_h = Self::content_height(&data);
                if total_h > LIST_H {
                    let bar_h = (LIST_H * LIST_H / total_h).max(24.0);
                    let max_s = (total_h - LIST_H).max(1.0);
                    let by = LIST_TOP + (data.scroll / max_s) * (LIST_H - bar_h);
                    rt.FillRoundedRectangle(
                        &rrect(w - PAD - 3.0, by, 3.0, bar_h, 1.5),
                        &div_b,
                    );
                }

                // 3. Footer (người dùng + xác nhận nguồn + 5 nút tiện ích/nguồn).
                let fy = h - FOOTER_H;
                rt.FillRectangle(
                    &D2D_RECT_F {
                        left: PAD,
                        top: fy,
                        right: w - PAD,
                        bottom: fy + b,
                    },
                    &div_b,
                );
                let foot_text = if let Some(pk) = data.confirm_power {
                    pk.confirm_label().to_string()
                } else {
                    format!("{}  ·  {} ứng dụng", username.as_str(), data.apps.len())
                };
                let foot_fg = if data.confirm_power.is_some() { &red_b } else { &mut_b };
                if let Ok(tl) = self.text.layout(&foot_text, &self.text.menu_fmt, 260.0, FOOTER_H, false) {
                    rt.DrawTextLayout(
                        Vector2 { x: PAD, y: fy },
                        &tl,
                        foot_fg,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                }

                for (kind, r) in Self::footer_rects(w, h) {
                    let active_confirm = matches!(
                        (kind, data.confirm_power),
                        (FooterHit::Sleep, Some(PowerKind::Sleep))
                            | (FooterHit::Restart, Some(PowerKind::Restart))
                            | (FooterHit::Shutdown, Some(PowerKind::Shutdown))
                    );
                    if active_confirm {
                        rt.FillRoundedRectangle(&rrect(r.left, r.top, PWR_W, PWR_H, rad), &red_b);
                    } else if hover_footer == Some(kind) {
                        rt.FillRoundedRectangle(&rrect(r.left, r.top, PWR_W, PWR_H, rad), &hov_b);
                    }
                    let glyph = match kind {
                        FooterHit::Settings => "⚙",
                        FooterHit::Lock => "🔒",
                        FooterHit::Sleep => "☾",
                        FooterHit::Restart => "↻",
                        FooterHit::Shutdown => "⏻",
                    };
                    let fg = if active_confirm || (kind == FooterHit::Shutdown && hover_footer == Some(kind)) {
                        &txt_b
                    } else {
                        &mut_b
                    };
                    if let Ok(tl) = self.text.layout(glyph, &self.text.clock_fmt, PWR_W, PWR_H, false) {
                        rt.DrawTextLayout(
                            Vector2 {
                                x: r.left,
                                y: r.top - 0.5,
                            },
                            &tl,
                            fg,
                            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                        );
                    }
                }
            }
        });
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
            let _ = KillTimer(Some(hwnd), TIMER_CONFIRM);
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
        WM_TIMER if wp.0 == TIMER_CONFIRM => {
            // SAFETY: Huỷ bộ đếm xác nhận và vẽ lại footer.
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_CONFIRM);
            }
            st.data.borrow_mut().confirm_power = None;
            st.paint();
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wp.0 as u32)
                && !ch.is_control()
            {
                st.data.borrow_mut().push_char(ch);
                st.paint();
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
                    st.paint();
                }
            } else if vk == VK_BACK.0 {
                st.data.borrow_mut().backspace();
                st.paint();
            } else if vk == VK_RETURN.0 {
                let idx = st.data.borrow().selected_app();
                if let Some(i) = idx {
                    st.fire_action(StartAction::Launch(i));
                }
            } else if vk == VK_LEFT.0 {
                st.data.borrow_mut().move_selection(-1);
                st.ensure_selected_visible();
                st.paint();
            } else if vk == VK_RIGHT.0 {
                st.data.borrow_mut().move_selection(1);
                st.ensure_selected_visible();
                st.paint();
            } else if vk == VK_UP.0 {
                let step = if st.data.borrow().query.trim().is_empty() {
                    -(COLS as isize)
                } else {
                    -1
                };
                st.data.borrow_mut().move_selection(step);
                st.ensure_selected_visible();
                st.paint();
            } else if vk == VK_DOWN.0 {
                let step = if st.data.borrow().query.trim().is_empty() {
                    COLS as isize
                } else {
                    1
                };
                st.data.borrow_mut().move_selection(step);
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
            let mut changed = false;
            match st.hit(x, y) {
                StartHit::App(hit_i) => {
                    changed |= st.hovered_footer.replace(None).is_some();
                    let mut d = st.data.borrow_mut();
                    if d.hovered != Some(hit_i) {
                        d.hovered = Some(hit_i);
                        d.selected = hit_i;
                        changed = true;
                    }
                }
                StartHit::Footer(f) => {
                    changed |= st.hovered_footer.replace(Some(f)) != Some(f);
                    let mut d = st.data.borrow_mut();
                    if d.hovered.take().is_some() {
                        changed = true;
                    }
                }
                StartHit::None => {
                    changed |= st.hovered_footer.replace(None).is_some();
                    let mut d = st.data.borrow_mut();
                    if d.hovered.take().is_some() {
                        changed = true;
                    }
                }
            }
            if changed {
                st.paint();
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            st.tracking.set(false);
            let mut changed = st.hovered_footer.replace(None).is_some();
            if st.data.borrow_mut().hovered.take().is_some() {
                changed = true;
            }
            if changed {
                st.paint();
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let interactive =
                st.hovered_footer.get().is_some() || st.data.borrow().hovered.is_some();
            let id = if interactive { IDC_HAND } else { IDC_ARROW };
            // SAFETY: Đặt con trỏ chuẩn.
            unsafe {
                if let Ok(c) = LoadCursorW(None, id) {
                    let _ = SetCursor(Some(c));
                }
            }
            LRESULT(1)
        }
        WM_LBUTTONUP => {
            let x = (lp.0 & 0xFFFF) as i16 as i32;
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            match st.hit(x, y) {
                StartHit::App(hit_i) => {
                    let app_idx = st.data.borrow().hits.get(hit_i).copied();
                    if let Some(i) = app_idx {
                        st.fire_action(StartAction::Launch(i));
                    }
                }
                StartHit::Footer(f) => st.handle_footer_click(f),
                StartHit::None => {}
            }
            LRESULT(0)
        }
        // SAFETY: Chuyển tiếp mặc định.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}
