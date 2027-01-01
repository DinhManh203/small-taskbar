//! Cửa sổ nổi bo góc 4 px, không viền, kính mờ Translucent dùng chung cho **menu chuột phải** và **tooltip**.

use std::cell::{Cell, RefCell};
use std::mem::size_of;
use std::rc::Rc;

use taskbar_core::color::{Color, Palette};
use taskbar_core::data::{MenuAction, MenuItem};
use windows::Foundation::Numerics::Vector2;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionDrawingSurface, CompositionGeometricClip, CompositionRoundedRectangleGeometry,
    CompositionStretch, CompositionSurfaceBrush, Compositor, ContainerVisual, SpriteVisual,
};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ROUNDED_RECT, ID2D1Brush, ID2D1RenderTarget,
};
use windows::Win32::Graphics::Gdi::{HBRUSH, ScreenToClient};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_RETURN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW,
    HWND_TOPMOST, IDC_ARROW, IDC_HAND, LoadCursorW, MA_NOACTIVATE, RegisterClassExW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetCursor, SetForegroundWindow, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_CLOSE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_SETCURSOR, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{Interface, PCWSTR, w};

use crate::glass::{self, GlassBrush};
use crate::motion::{self, Glow, Lap, TIMER_FADE_OUT, WM_APP_FRAME, placed};
use crate::painter::WarpPainter;
use crate::text::TextEngine;

const MENU_CLASS: PCWSTR = w!("TaskbarUiPopupMenu");
const TIP_CLASS: PCWSTR = w!("TaskbarUiTooltip");
const WM_MOUSELEAVE: u32 = 0x02A3;
const MENU_MIN_W: f32 = 200.0;
const MENU_MAX_W: f32 = 340.0;
/// Lề trái (chừa dấu chọn) cộng lề phải quanh nhãn.
const LABEL_X: f32 = 28.0;
const LABEL_INSET: f32 = LABEL_X + 14.0;
/// Chỗ cho phím chữ chọn nhanh ở mép phải.
const KEY_W: f32 = 26.0;
const ITEM_H: f32 = 30.0;
const SEP_H: f32 = 9.0;
const PAD: f32 = 5.0;

fn d2d_color(c: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: f32::from(c.r) / 255.0,
        g: f32::from(c.g) / 255.0,
        b: f32::from(c.b) / 255.0,
        a: c.a.clamp(0.0, 1.0),
    }
}

pub(crate) fn solid(rt: &ID2D1RenderTarget, c: Color) -> Option<ID2D1Brush> {
    // SAFETY: `rt` đang trong `BeginDraw`.
    unsafe { rt.CreateSolidColorBrush(&d2d_color(c), None).ok().map(Into::into) }
}

fn ensure_classes() -> HINSTANCE {
    // SAFETY: Đăng ký hai lớp cửa sổ popup tĩnh trên cùng tiến trình.
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let menu_wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(menu_wnd_proc),
            hInstance: hinst,
            hCursor: cursor,
            hbrBackground: HBRUSH::default(),
            lpszClassName: MENU_CLASS,
            ..Default::default()
        };
        let tip_wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(tip_wnd_proc),
            hInstance: hinst,
            hCursor: cursor,
            hbrBackground: HBRUSH::default(),
            lpszClassName: TIP_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&menu_wc);
        let _ = RegisterClassExW(&tip_wc);
        hinst
    }
}

pub(crate) struct VisualStack {
    hwnd: HWND,
    _target: DesktopWindowTarget,
    pub(crate) root: ContainerVisual,
    clip_geom: CompositionRoundedRectangleGeometry,
    clip: CompositionGeometricClip,
    glass_visual: SpriteVisual,
    content_visual: SpriteVisual,
    brush: CompositionSurfaceBrush,
    pub(crate) surface: RefCell<Option<CompositionDrawingSurface>>,
    glass_brush: RefCell<Option<GlassBrush>>,
}

pub(crate) struct GlassStyle {
    pub(crate) radius_px: f32,
    pub(crate) enabled: bool,
    pub(crate) blur_sigma: f32,
}

impl VisualStack {
    pub(crate) fn new(comp: &Compositor, hwnd: HWND) -> windows::core::Result<Self> {
        let interop: ICompositorDesktopInterop = comp.cast()?;
        // SAFETY: `hwnd` thuộc cùng luồng STA đã có `DispatcherQueueController`.
        let target = unsafe { interop.CreateDesktopWindowTarget(hwnd, true)? };
        let root = comp.CreateContainerVisual()?;
        target.SetRoot(&root)?;
        let clip_geom = comp.CreateRoundedRectangleGeometry()?;
        let clip = comp.CreateGeometricClipWithGeometry(&clip_geom)?;
        root.SetClip(&clip)?;
        let glass_visual = comp.CreateSpriteVisual()?;
        let content_visual = comp.CreateSpriteVisual()?;
        let brush = comp.CreateSurfaceBrush()?;
        brush.SetStretch(CompositionStretch::Fill)?;
        content_visual.SetBrush(&brush)?;
        let kids = root.Children()?;
        kids.InsertAtTop(&glass_visual)?;
        kids.InsertAtTop(&content_visual)?;
        Ok(Self {
            hwnd,
            _target: target,
            root,
            clip_geom,
            clip,
            glass_visual,
            content_visual,
            brush,
            surface: RefCell::new(None),
            glass_brush: RefCell::new(None),
        })
    }

    pub(crate) fn sync_size_and_glass(
        &self,
        comp: &Compositor,
        hwnd: HWND,
        painter: &WarpPainter,
        phys_w: i32,
        phys_h: i32,
        style: GlassStyle,
    ) -> windows::core::Result<()> {
        let sz = Vector2 {
            x: phys_w.max(1) as f32,
            y: phys_h.max(1) as f32,
        };
        self.root.SetSize(sz)?;
        self.clip_geom.SetSize(sz)?;
        self.clip_geom.SetCornerRadius(Vector2 {
            x: style.radius_px.max(0.0),
            y: style.radius_px.max(0.0),
        })?;
        self.glass_visual.SetSize(sz)?;
        self.content_visual.SetSize(sz)?;

        let applied_glass = style.enabled && glass::set_window_backdrop(hwnd, true);
        if applied_glass {
            let need_new = self
                .glass_brush
                .borrow()
                .as_ref()
                .is_none_or(|g| (g.sigma - style.blur_sigma).abs() > 0.25);
            if need_new
                && let Ok(gb) = GlassBrush::for_panel(comp, style.blur_sigma)
            {
                let _ = self.glass_visual.SetBrush(&gb.brush);
                if let Some(old) = self.glass_brush.borrow_mut().replace(gb) {
                    old.close();
                }
            }
        } else {
            let _ = glass::set_window_backdrop(hwnd, false);
            let _ = self
                .glass_visual
                .SetBrush(None::<&windows::UI::Composition::CompositionBrush>);
            if let Some(old) = self.glass_brush.borrow_mut().take() {
                old.close();
            }
        }

        let new_surface = painter.create_surface(phys_w, phys_h)?;
        self.brush.SetSurface(&new_surface)?;
        if let Some(old) = self.surface.borrow_mut().replace(new_surface) {
            let _ = old.Close();
        }
        Ok(())
    }

    pub(crate) fn close(&self) {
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
}

struct MenuState {
    compositor: Compositor,
    painter: Rc<WarpPainter>,
    text: Rc<TextEngine>,
    visuals: VisualStack,
    items: RefCell<Vec<MenuItem>>,
    rects: RefCell<Vec<(f32, f32)>>,
    hovered: Cell<Option<usize>>,
    glow: Glow<usize>,
    lap: Lap,
    shown: Cell<bool>,
    palette: Cell<Palette>,
    radius: Cell<f32>,
    show_border: Cell<bool>,
    scale: Cell<f32>,
    width: Cell<f32>,
    /// Chiều cao nhìn thấy; menu dài hơn màn hình thì cuộn.
    height: Cell<f32>,
    scroll: Cell<f32>,
    tracking: Cell<bool>,
    on_pick: Rc<dyn Fn(MenuAction)>,
}

pub struct PopupMenu {
    hwnd: HWND,
    state: Rc<MenuState>,
}

impl PopupMenu {
    pub fn new(
        comp: &Compositor,
        painter: Rc<WarpPainter>,
        text: Rc<TextEngine>,
        on_pick: impl Fn(MenuAction) + 'static,
    ) -> windows::core::Result<Self> {
        let hinst = ensure_classes();
        // SAFETY: Lớp `MENU_CLASS` đã đăng ký.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                MENU_CLASS,
                w!("SmallTaskbar Menu"),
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
        let visuals = VisualStack::new(comp, hwnd)?;
        let state = Rc::new(MenuState {
            compositor: comp.clone(),
            painter,
            text,
            visuals,
            items: RefCell::new(Vec::new()),
            rects: RefCell::new(Vec::new()),
            hovered: Cell::new(None),
            glow: Glow::default(),
            lap: Lap::default(),
            shown: Cell::new(false),
            palette: Cell::new(Palette::default()),
            radius: Cell::new(4.0),
            show_border: Cell::new(false),
            scale: Cell::new(1.0),
            width: Cell::new(MENU_MIN_W),
            height: Cell::new(0.0),
            scroll: Cell::new(0.0),
            tracking: Cell::new(false),
            on_pick: Rc::new(on_pick),
        });
        let raw = Rc::into_raw(Rc::clone(&state));
        // SAFETY: Thu hồi đúng một lần trong `WM_NCDESTROY`.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize) };
        Ok(Self { hwnd, state })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &self,
        items: Vec<MenuItem>,
        anchor_x: i32,
        anchor_y: i32,
        above: bool,
        mon: (i32, i32, i32, i32),
        scale: f32,
        palette: Palette,
        radius: f32,
        show_border: bool,
        glass_on: bool,
        blur_sigma: f32,
    ) {
        let mut y = PAD;
        let mut rects = Vec::with_capacity(items.len());
        for it in &items {
            if it.separator_before {
                y += SEP_H;
            }
            rects.push((y, ITEM_H));
            y += ITEM_H;
        }
        let logical_h = y + PAD;
        let label_w = items
            .iter()
            .map(|it| self.state.text.measure_width(&it.label, &self.state.text.menu_fmt, MENU_MAX_W))
            .fold(0.0, f32::max);
        let key_w = if items.iter().any(|it| it.key.is_some()) { KEY_W } else { 0.0 };
        let menu_w = (label_w.ceil() + LABEL_INSET + key_w).clamp(MENU_MIN_W, MENU_MAX_W);
        self.state.width.set(menu_w);
        let phys_w = (menu_w * scale).round().max(1.0) as i32;
        let room = if above { anchor_y - mon.1 - 4 } else { mon.1 + mon.3 - 4 - anchor_y };
        let phys_h = (logical_h * scale).round().max(1.0) as i32;
        let phys_h = phys_h.min(room.max((ITEM_H * 3.0 * scale) as i32));
        self.state.height.set(logical_h.min(phys_h as f32 / scale));
        self.state.scroll.set(0.0);

        let x = anchor_x.clamp(mon.0 + 4, (mon.0 + mon.2 - phys_w - 4).max(mon.0 + 4));
        let y_px = if above {
            (anchor_y - phys_h).max(mon.1 + 4)
        } else {
            anchor_y.min(mon.1 + mon.3 - phys_h - 4)
        };

        *self.state.items.borrow_mut() = items;
        *self.state.rects.borrow_mut() = rects;
        self.state.hovered.set(None);
        self.state.glow.clear();
        self.state.lap.finish(self.hwnd, false);
        self.state.palette.set(palette);
        self.state.radius.set(radius);
        self.state.show_border.set(show_border);
        self.state.scale.set(scale);

        let _ = self.state.visuals.sync_size_and_glass(
            &self.state.compositor,
            self.hwnd,
            &self.state.painter,
            phys_w,
            phys_h,
            GlassStyle {
                radius_px: radius * scale,
                enabled: glass_on,
                blur_sigma,
            },
        );
        self.state.paint();

        // SAFETY: Đặt vị trí, cắt góc 4 px và hiển thị menu.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y_px,
                phys_w,
                phys_h,
                windows::Win32::UI::WindowsAndMessaging::SET_WINDOW_POS_FLAGS(0),
            );
            let slide = if above { 6.0 * scale } else { -6.0 * scale };
            motion::reveal(self.hwnd, &self.state.compositor, &self.state.visuals.root, slide, true);
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = SetForegroundWindow(self.hwnd);
        }
        self.state.shown.set(true);
    }

    pub fn is_visible(&self) -> bool {
        self.state.shown.get()
    }

    pub fn hide(&self) {
        self.state.hide(self.hwnd);
    }
}

impl Drop for PopupMenu {
    fn drop(&mut self) {
        self.state.visuals.close();
        // SAFETY: Phá huỷ cửa sổ popup khi thanh thoát.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

impl MenuState {
    fn hit(&self, y_px: i32) -> Option<usize> {
        let y = y_px as f32 / self.scale.get().max(0.1);
        if !(0.0..self.height.get()).contains(&y) {
            return None;
        }
        let y = y + self.scroll.get();
        self.rects
            .borrow()
            .iter()
            .position(|&(top, h)| y >= top && y < top + h)
    }

    fn hide(&self, hwnd: HWND) {
        if self.shown.replace(false) {
            motion::fade_out(hwnd, &self.compositor, &self.visuals.root);
        }
    }

    fn pick(&self, hwnd: HWND, index: Option<usize>) {
        let action = index.and_then(|i| self.items.borrow().get(i).map(|m| m.action));
        self.hide(hwnd);
        if let Some(a) = action {
            (self.on_pick)(a);
        }
    }

    /// Phím mũi tên, Home, End chọn mục; Enter hoặc phím chữ của mục thì chạy nó.
    fn on_key(&self, hwnd: HWND, vk: VIRTUAL_KEY) {
        let count = self.items.borrow().len();
        let now = self.hovered.get();
        let next = match vk {
            _ if count == 0 => return,
            VK_ESCAPE => return self.hide(hwnd),
            VK_RETURN if now.is_some() => return self.pick(hwnd, now),
            VK_DOWN => now.map_or(0, |i| (i + 1) % count),
            VK_UP => now.map_or(count - 1, |i| (i + count - 1) % count),
            VK_HOME => 0,
            VK_END => count - 1,
            _ => {
                let key = char::from_u32(u32::from(vk.0));
                let at = self.items.borrow().iter().position(|m| m.key.is_some() && m.key == key);
                if at.is_some() {
                    self.pick(hwnd, at);
                }
                return;
            }
        };
        self.hovered.set(Some(next));
        let (top, h) = self.rects.borrow()[next];
        let (seen, room) = (self.scroll.get(), self.height.get());
        self.scroll_by((top - PAD - seen).min(0.0) + (top + h + PAD - seen - room).max(0.0));
        self.paint();
    }

    fn scroll_by(&self, by: f32) {
        let full = self.rects.borrow().last().map_or(0.0, |&(t, h)| t + h + PAD);
        // Bỏ phần lẻ do làm tròn điểm ảnh để menu vừa màn hình không nhúc nhích.
        let max = full - self.height.get();
        self.scroll.set((self.scroll.get() + by).clamp(0.0, if max < 1.0 { 0.0 } else { max }));
    }

    fn paint(&self) {
        let logical_h = self.height.get();
        let scroll = self.scroll.get();
        let Some(surface) = self.visuals.surface.borrow().clone() else {
            return;
        };
        let scale = self.scale.get().max(0.1);
        let pal = self.palette.get();
        let rad = self.radius.get();
        let show_border = self.show_border.get();
        let moving = self.glow.step(self.hovered.get().as_slice(), self.lap.next());
        let items = self.items.borrow();
        let rects = self.rects.borrow();
        let b = 1.0 / scale;
        let menu_w = self.width.get();

        let _ = self.painter.repaint(&surface, scale, |rt| {
            let (Some(bg_b), Some(hov_b), Some(sep_b), Some(txt_b), Some(red_b), Some(acc_b), Some(key_b)) = (
                solid(rt, pal.panel),
                solid(rt, pal.hover),
                solid(rt, pal.divider),
                solid(rt, pal.text),
                solid(rt, Color::rgb(0xFF7B72)),
                solid(rt, pal.accent),
                solid(rt, pal.muted),
            ) else {
                return;
            };
            // SAFETY: Mọi đối tượng vẽ hợp lệ trong phiên `BeginDraw`.
            unsafe {
                let outer = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: menu_w,
                        bottom: logical_h,
                    },
                    radiusX: rad,
                    radiusY: rad,
                };
                rt.FillRoundedRectangle(&outer, &bg_b);
                if show_border && let Some(bb) = solid(rt, pal.border) {
                    rt.DrawRoundedRectangle(&outer, &bb, b, None);
                }
                let inner = D2D_RECT_F { left: 0.0, top: b, right: menu_w, bottom: logical_h - b };
                rt.PushAxisAlignedClip(&inner, D2D1_ANTIALIAS_MODE_ALIASED);
                for (i, (item, &(top, h))) in items.iter().zip(rects.iter()).enumerate() {
                    let top = top - scroll;
                    if item.separator_before {
                        let sy = top - SEP_H * 0.5;
                        rt.FillRectangle(
                            &D2D_RECT_F {
                                left: 10.0,
                                top: sy,
                                right: menu_w - 10.0,
                                bottom: sy + b,
                            },
                            &sep_b,
                        );
                    }
                    let level = self.glow.of(i);
                    if level > 0.0 {
                        hov_b.SetOpacity(level);
                        let rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: PAD,
                                top,
                                right: menu_w - PAD,
                                bottom: top + h,
                            },
                            radiusX: rad.min(4.0),
                            radiusY: rad.min(4.0),
                        };
                        rt.FillRoundedRectangle(&rr, &hov_b);
                    }
                    let scale = self.glow.touch(i).scale(menu_w);
                    placed(rt, (menu_w * 0.5, top + h * 0.5), (scale, 0.0, 0.0), || {
                        if item.checked == Some(true) {
                            self.text.draw(rt, crate::glyph::CHECK, &self.text.icon_small_fmt, (8.0, top, 18.0, h), &acc_b);
                        }
                        let fg = if item.danger {
                            &red_b
                        } else {
                            &txt_b
                        };
                        let key_w = if item.key.is_some() { KEY_W } else { 0.0 };
                        if let Some(key) = item.key {
                            let at = (menu_w - KEY_W, top, KEY_W, h);
                            self.text.draw(rt, key.encode_utf8(&mut [0; 4]), &self.text.menu_fmt, at, &key_b);
                        }
                        if let Ok(layout) = self.text.layout(&item.label, &self.text.menu_fmt, menu_w - LABEL_INSET - key_w, h, false) {
                            rt.DrawTextLayout(
                                Vector2 { x: LABEL_X, y: top },
                                &layout,
                                fg,
                                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                            );
                        }
                    });
                }
                rt.PopAxisAlignedClip();
            }
        });
        self.lap.finish(self.visuals.hwnd, moving);
    }
}

unsafe extern "system" fn menu_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: `GWLP_USERDATA` chứa con trỏ `Rc<MenuState>`.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const MenuState;
    if ptr.is_null() {
        // SAFETY: Chưa gắn state.
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    if msg == WM_NCDESTROY {
        // SAFETY: Thu hồi đúng một lần khi huỷ menu.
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
            if st.shown.get() {
                st.paint();
            }
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_FADE_OUT => {
            motion::finish_fade_out(hwnd);
            LRESULT(0)
        }
        // Đang mờ dần để đóng thì không nhận thao tác nữa.
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE | WM_MOUSEWHEEL if !st.shown.get() => LRESULT(0),
        WM_ACTIVATE if (wp.0 & 0xFFFF) == WA_INACTIVE as usize => {
            st.hide(hwnd);
            LRESULT(0)
        }
        // Alt+F4 chỉ đóng bảng: cửa sổ được dùng lại cho lần mở sau.
        WM_CLOSE => {
            st.hide(hwnd);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as f32;
            st.scroll_by(-delta * 0.45);
            let mut at = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 };
            // SAFETY: `at` nằm trên stack; toạ độ bánh xe là của màn hình.
            unsafe {
                let _ = ScreenToClient(hwnd, &mut at);
            }
            st.hovered.set(st.hit(at.y));
            st.paint();
            LRESULT(0)
        }
        WM_KEYDOWN if st.shown.get() => {
            st.on_key(hwnd, VIRTUAL_KEY(wp.0 as u16));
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
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            let next = st.hit(y);
            if next != st.hovered.get() {
                st.hovered.set(next);
                st.paint();
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            st.tracking.set(false);
            let released = st.glow.release();
            if st.hovered.replace(None).is_some() || released {
                st.paint();
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            // SAFETY: Đặt con trỏ tay cho menu.
            unsafe {
                if let Ok(c) = LoadCursorW(None, IDC_HAND) {
                    let _ = SetCursor(Some(c));
                }
            }
            LRESULT(1)
        }
        WM_LBUTTONDOWN => {
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            if let Some(i) = st.hit(y) {
                st.glow.press(i);
                motion::request_frame(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            st.glow.release();
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            st.pick(hwnd, st.hit(y));
            LRESULT(0)
        }
        // SAFETY: Chuyển tiếp mặc định.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

struct TipState {
    compositor: Compositor,
    painter: Rc<WarpPainter>,
    text: Rc<TextEngine>,
    visuals: VisualStack,
    shown: Cell<bool>,
}

pub struct Tooltip {
    hwnd: HWND,
    state: Rc<TipState>,
}

impl Tooltip {
    pub fn new(
        comp: &Compositor,
        painter: Rc<WarpPainter>,
        text: Rc<TextEngine>,
    ) -> windows::core::Result<Self> {
        let hinst = ensure_classes();
        // SAFETY: Lớp `TIP_CLASS` đã đăng ký; tooltip không nhận focus.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                TIP_CLASS,
                w!("SmallTaskbar Tip"),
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
        let visuals = VisualStack::new(comp, hwnd)?;
        let state = Rc::new(TipState {
            compositor: comp.clone(),
            painter,
            text,
            visuals,
            shown: Cell::new(false),
        });
        let raw = Rc::into_raw(Rc::clone(&state));
        // SAFETY: Thu hồi đúng một lần trong `WM_NCDESTROY`.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize) };
        Ok(Self { hwnd, state })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &self,
        label: &str,
        center_x: i32,
        anchor_y: i32,
        above: bool,
        mon: (i32, i32, i32, i32),
        scale: f32,
        palette: Palette,
        radius: f32,
        glass_on: bool,
        blur_sigma: f32,
    ) {
        let text_w = self.state.text.measure_width(label, &self.state.text.tip_fmt, 360.0);
        let lw = (text_w + 20.0).clamp(48.0, 380.0);
        let lh = 28.0;
        let phys_w = (lw * scale).round().max(1.0) as i32;
        let phys_h = (lh * scale).round().max(1.0) as i32;
        let x = (center_x - phys_w / 2).clamp(mon.0 + 4, (mon.0 + mon.2 - phys_w - 4).max(mon.0 + 4));
        let y = if above {
            (anchor_y - phys_h - 6).max(mon.1 + 4)
        } else {
            (anchor_y + 6).min(mon.1 + mon.3 - phys_h - 4)
        };

        let _ = self.state.visuals.sync_size_and_glass(
            &self.state.compositor,
            self.hwnd,
            &self.state.painter,
            phys_w,
            phys_h,
            GlassStyle {
                radius_px: radius * scale,
                enabled: glass_on,
                blur_sigma,
            },
        );
        if let Some(surface) = self.state.visuals.surface.borrow().clone() {
            let _ = self.state.painter.repaint(&surface, scale, |rt| {
                let (Some(bg_b), Some(txt_b)) = (solid(rt, palette.panel), solid(rt, palette.text)) else {
                    return;
                };
                // SAFETY: Vẽ nền bo góc 4 px và nhãn tooltip trong `BeginDraw`.
                unsafe {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: 0.0,
                                top: 0.0,
                                right: lw,
                                bottom: lh,
                            },
                            radiusX: radius,
                            radiusY: radius,
                        },
                        &bg_b,
                    );
                    if let Ok(layout) =
                        self.state.text.layout(label, &self.state.text.tip_fmt, lw - 20.0, lh, false)
                    {
                        rt.DrawTextLayout(
                            Vector2 { x: 10.0, y: 0.0 },
                            &layout,
                            &txt_b,
                            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                        );
                    }
                }
            });
        }
        // SAFETY: Không kích hoạt focus khi hiện tooltip.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                phys_w,
                phys_h,
                SWP_NOACTIVATE,
            );
            let slide = if above { 4.0 * scale } else { -4.0 * scale };
            motion::reveal(self.hwnd, &self.state.compositor, &self.state.visuals.root, slide, true);
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.state.shown.set(true);
    }

    pub fn hide(&self) {
        if self.state.shown.replace(false) {
            motion::fade_out(self.hwnd, &self.state.compositor, &self.state.visuals.root);
        }
    }
}

impl Drop for Tooltip {
    fn drop(&mut self) {
        self.state.visuals.close();
        // SAFETY: Huỷ tooltip khi thoát.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn tip_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: `GWLP_USERDATA` chứa `Rc<TipState>`.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const TipState;
    if ptr.is_null() {
        // SAFETY: Chưa gắn state.
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    if msg == WM_NCDESTROY {
        // SAFETY: Thu hồi đúng một lần.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Rc::from_raw(ptr));
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
    }
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER if wp.0 == TIMER_FADE_OUT => {
            motion::finish_fade_out(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        // SAFETY: Chuyển tiếp mặc định.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}
