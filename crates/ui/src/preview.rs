//! Bảng ảnh thu nhỏ các cửa sổ khi rê vào icon ứng dụng. Ảnh do DWM vẽ trực tiếp nên luôn là hình đang
//! chạy của cửa sổ; phần khung, tiêu đề và nút đóng do ta vẽ.

use std::cell::{Cell, RefCell};
use std::mem::size_of;
use std::rc::Rc;

use taskbar_core::color::Color;
use taskbar_core::data::MenuAction;
use taskbar_core::layout::RectF;
use taskbar_core::preview::{HEAD_H, PreviewHit, PreviewItem, PreviewLayout};
use windows::UI::Composition::Compositor;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT;
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_VISIBLE, DwmQueryThumbnailSourceSize,
    DwmRegisterThumbnail, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW, GetWindowRect, HWND_TOPMOST,
    IDC_ARROW, IDC_HAND, LoadCursorW, MA_NOACTIVATE, RegisterClassExW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetCursor,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_NCDESTROY, WM_SETCURSOR, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::motion::{self, Glow, Lap, TIMER_FADE_OUT, WM_APP_FRAME, placed};
use crate::painter::{WarpPainter, draw_pic};
use crate::popup::{GlassStyle, VisualStack, solid};
use crate::start::StartStyle;
use crate::text::TextEngine;
use crate::{glyph, icons};

const CLASS: PCWSTR = w!("TaskbarUiPreview");
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Khoảng cách tới thanh.
const GAP: f32 = 6.0;
const ICON: f32 = 16.0;
/// Số icon tối đa ở đầu ô của cả nhóm.
const HEAD_ICONS: usize = 4;
/// Cửa sổ thu nhỏ mà DWM không còn giữ hình thì chỉ báo cỡ của thanh tiêu đề.
const MIN_SOURCE_H: i32 = 48;

/// Một ảnh sống của DWM, tự gỡ khi bỏ.
struct Thumb(isize);

impl Thumb {
    fn new(dest: HWND, source: isize) -> Option<(Self, (f32, f32))> {
        // SAFETY: Cửa sổ nguồn đã đóng thì DWM báo lỗi; `Self` gỡ ảnh cả khi bỏ giữa chừng.
        unsafe {
            let thumb = Self(DwmRegisterThumbnail(dest, HWND(source as *mut _)).ok()?);
            let size = DwmQueryThumbnailSourceSize(thumb.0).ok()?;
            (size.cx > 0 && size.cy >= MIN_SOURCE_H).then_some((thumb, (size.cx as f32, size.cy as f32)))
        }
    }

    fn place(&self, r: RectF, scale: f32, opacity: f32) {
        let px = |v: f32| (v * scale).round() as i32;
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
            rcDestination: RECT { left: px(r.x), top: px(r.y), right: px(r.x + r.w), bottom: px(r.y + r.h) },
            opacity: (opacity * 255.0).round() as u8,
            fVisible: true.into(),
            ..Default::default()
        };
        // SAFETY: `props` sống suốt lời gọi.
        unsafe {
            let _ = DwmUpdateThumbnailProperties(self.0, &props);
        }
    }
}

impl Drop for Thumb {
    fn drop(&mut self) {
        // SAFETY: Gỡ đúng ảnh đã đăng ký.
        unsafe {
            let _ = DwmUnregisterThumbnail(self.0);
        }
    }
}

/// Chỗ đặt bảng: giữa `center_x`, sát thanh, trong màn hình `mon` (x, y, rộng, cao).
#[derive(Clone, Copy)]
pub struct PreviewPlace {
    pub center_x: i32,
    pub anchor_y: i32,
    pub above: bool,
    pub mon: (i32, i32, i32, i32),
    pub style: StartStyle,
}

struct PreviewState {
    hwnd: HWND,
    compositor: Compositor,
    painter: Rc<WarpPainter>,
    text: Rc<TextEngine>,
    visuals: VisualStack,
    items: RefCell<Vec<PreviewItem>>,
    /// Ảnh của từng cửa sổ trong từng ô.
    thumbs: RefCell<Vec<Vec<Option<Thumb>>>>,
    layout: RefCell<PreviewLayout>,
    place: Cell<Option<PreviewPlace>>,
    hovered: Cell<Option<PreviewHit>>,
    glow: Glow<PreviewHit>,
    /// Độ rõ của ảnh, hiện dần cùng khung.
    level: Cell<f32>,
    lap: Lap,
    shown: Cell<bool>,
    tracking: Cell<bool>,
    on_pick: Rc<dyn Fn(MenuAction)>,
}

pub struct PreviewWindow {
    state: Rc<PreviewState>,
}

impl PreviewWindow {
    pub fn new(
        comp: &Compositor,
        painter: Rc<WarpPainter>,
        text: Rc<TextEngine>,
        on_pick: impl Fn(MenuAction) + 'static,
    ) -> windows::core::Result<Self> {
        let hinst = ensure_class();
        // SAFETY: Lớp `CLASS` đã đăng ký; bảng không nhận focus để cửa sổ đang dùng giữ nguyên.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                CLASS,
                w!("SmallTaskbar Preview"),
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
        let state = Rc::new(PreviewState {
            hwnd,
            compositor: comp.clone(),
            painter,
            text,
            visuals: VisualStack::new(comp, hwnd)?,
            items: RefCell::default(),
            thumbs: RefCell::default(),
            layout: RefCell::default(),
            place: Cell::new(None),
            hovered: Cell::new(None),
            glow: Glow::default(),
            level: Cell::new(0.0),
            lap: Lap::default(),
            shown: Cell::new(false),
            tracking: Cell::new(false),
            on_pick: Rc::new(on_pick),
        });
        let raw = Rc::into_raw(Rc::clone(&state));
        // SAFETY: Thu hồi đúng một lần trong `WM_NCDESTROY`.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize) };
        Ok(Self { state })
    }

    /// Hiện các ô `items`; `false` nếu nhiều quá không xếp vừa màn hình.
    pub fn show(&self, items: Vec<PreviewItem>, place: PreviewPlace) -> bool {
        self.state.show(items, place)
    }

    pub fn is_visible(&self) -> bool {
        self.state.shown.get()
    }

    pub fn hide(&self) {
        self.state.hide();
    }

    /// Bảng đang hiện có ô riêng của cửa sổ này không.
    pub fn shows(&self, hwnd: isize) -> bool {
        let own = |it: &PreviewItem| it.group.is_none() && it.windows[0].hwnd == hwnd;
        self.is_visible() && self.state.items.borrow().iter().any(own)
    }

    /// Danh sách cửa sổ vừa đổi: đóng bớt, mở thêm hoặc đổi tiêu đề thì xếp lại, hết thì đóng bảng.
    /// `true` nếu vừa xếp lại.
    pub fn refresh(&self, items: Vec<PreviewItem>) -> bool {
        let st = &self.state;
        if !self.is_visible() {
            return false;
        }
        let (framed, titled) = {
            let now = st.items.borrow();
            let all = |same: fn(&PreviewItem, &PreviewItem) -> bool| now.iter().zip(&items).all(|(a, b)| same(a, b));
            (now.len() == items.len() && all(PreviewItem::same_frame), all(PreviewItem::same_titles))
        };
        if framed {
            // Chỉ tiêu đề đổi thì vẽ lại chữ, giữ nguyên ảnh và nút đang trỏ.
            if !titled {
                *st.items.borrow_mut() = items;
                st.paint();
            }
            return false;
        }
        let shown = st.place.get().is_some_and(|place| st.show(items, place));
        if !shown {
            st.hide();
        }
        shown
    }

    /// Con trỏ có ở trên bảng, hoặc trong khe giữa bảng và thanh, không.
    pub fn holds(&self, at: POINT) -> bool {
        let mut r = RECT::default();
        // SAFETY: `r` nằm trên stack.
        let known = self.is_visible() && unsafe { GetWindowRect(self.state.hwnd, &mut r) }.is_ok();
        let gap = self.state.place.get().map_or(0, |p| (GAP * p.style.scale).ceil() as i32);
        known && (r.left..r.right).contains(&at.x) && (r.top - gap..r.bottom + gap).contains(&at.y)
    }
}

impl Drop for PreviewWindow {
    fn drop(&mut self) {
        self.state.thumbs.borrow_mut().clear();
        self.state.visuals.close();
        // SAFETY: Huỷ cửa sổ khi thanh thoát.
        unsafe {
            let _ = DestroyWindow(self.state.hwnd);
        }
    }
}

impl PreviewState {
    fn show(&self, items: Vec<PreviewItem>, place: PreviewPlace) -> bool {
        let style = place.style;
        let scale = style.scale.max(0.5);
        let (thumbs, sizes): (Vec<_>, Vec<_>) = items
            .iter()
            .map(|item| {
                let (thumbs, sizes): (Vec<_>, Vec<_>) =
                    item.windows.iter().map(|w| Thumb::new(self.hwnd, w.hwnd).unzip()).unzip();
                (thumbs, item.group.or(sizes[0]).unwrap_or((16.0, 10.0)))
            })
            .unzip();
        let Some(layout) = PreviewLayout::compute(&sizes, place.mon.2 as f32 / scale - 8.0) else {
            return false;
        };
        let phys_w = (layout.w * scale).round() as i32;
        let phys_h = (layout.h * scale).round() as i32;
        let left = place.mon.0 + 4;
        let x = (place.center_x - phys_w / 2).clamp(left, (place.mon.0 + place.mon.2 - phys_w - 4).max(left));
        let gap = (GAP * scale).round() as i32;
        let y = if place.above { place.anchor_y - gap - phys_h } else { place.anchor_y + gap };

        *self.items.borrow_mut() = items;
        *self.thumbs.borrow_mut() = thumbs;
        *self.layout.borrow_mut() = layout;
        self.place.set(Some(place));
        self.hovered.set(None);
        self.glow.clear();
        let opening = !self.shown.replace(true);
        if opening {
            self.level.set(0.0);
            self.lap.finish(self.hwnd, false);
        }
        let glass = GlassStyle { radius_px: style.radius * scale, enabled: style.glass_on, blur_sigma: style.blur_sigma };
        let _ = self.visuals.sync_size_and_glass(&self.compositor, self.hwnd, &self.painter, phys_w, phys_h, glass);
        self.paint();
        // SAFETY: Đặt vị trí và hiện bảng, không cướp focus.
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, phys_w, phys_h, SWP_NOACTIVATE);
            if opening {
                // Ảnh của DWM không trượt theo khung được nên bảng chỉ hiện dần.
                motion::reveal(self.hwnd, &self.compositor, &self.visuals.root, 0.0, true);
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
        true
    }

    fn hide(&self) {
        if self.shown.replace(false) {
            self.thumbs.borrow_mut().clear();
            motion::fade_out(self.hwnd, &self.compositor, &self.visuals.root);
        }
    }

    fn hit(&self, lp: LPARAM) -> Option<PreviewHit> {
        let scale = self.place.get()?.style.scale.max(0.5);
        let (x, y) = ((lp.0 & 0xFFFF) as i16, ((lp.0 >> 16) & 0xFFFF) as i16);
        let hit = self.layout.borrow().hit(f32::from(x) / scale, f32::from(y) / scale)?;
        let is_group = |i: usize| self.items.borrow().get(i).is_some_and(|it| it.group.is_some());
        Some(match hit {
            // Ô của cả nhóm không có nút đóng.
            PreviewHit::Close(i) if is_group(i) => PreviewHit::Window(i),
            hit => hit,
        })
    }

    fn hover(&self, hit: Option<PreviewHit>) {
        if self.hovered.replace(hit) != hit {
            self.paint();
        }
    }

    fn release(&self) {
        if self.glow.release() {
            motion::request_frame(self.hwnd);
        }
    }

    /// Ô `i` co lại bao nhiêu khi đang bị nhấn.
    fn pressed_scale(&self, i: usize, frame: RectF) -> f32 {
        self.glow.touch(PreviewHit::Window(i)).scale(frame.w)
    }

    fn pick(&self, hit: PreviewHit, close: bool) {
        let (PreviewHit::Window(i) | PreviewHit::Close(i)) = hit;
        let Some((hwnd, group)) = self.items.borrow().get(i).map(|it| (it.windows[0].hwnd, it.group.is_some())) else {
            return;
        };
        if group {
            if !close {
                self.hide();
                (self.on_pick)(MenuAction::SnapActivate(hwnd));
            }
        } else if close || matches!(hit, PreviewHit::Close(_)) {
            // Bảng ở lại: cửa sổ đóng xong thì danh sách tự xếp lại.
            (self.on_pick)(MenuAction::AppClose(hwnd));
        } else {
            self.hide();
            (self.on_pick)(MenuAction::AppActivate(hwnd));
        }
    }

    fn paint(&self) {
        let (Some(surface), Some(place)) = (self.visuals.surface.borrow().clone(), self.place.get()) else {
            return;
        };
        let style = place.style;
        let scale = style.scale.max(0.5);
        let dt = self.lap.next();
        let hovered = self.hovered.get();
        let hot: Vec<PreviewHit> = match hovered {
            // Trỏ vào nút đóng thì cả ô vẫn sáng.
            Some(PreviewHit::Close(i)) => vec![PreviewHit::Window(i), PreviewHit::Close(i)],
            other => other.into_iter().collect(),
        };
        let glowing = self.glow.step(&hot, dt);
        let level = self.level.get();
        let level = if level > 0.98 { 1.0 } else { level + (1.0 - level) * motion::progress(dt, motion::TAU_MOVE) };
        self.level.set(level);

        let layout = self.layout.borrow();
        let items = self.items.borrow();
        let thumbs = self.thumbs.borrow();
        let (t, pal, rad) = (&self.text, style.palette, style.radius);
        let _ = self.painter.repaint(&surface, scale, |rt| {
            let (Some(bg), Some(hover), Some(text), Some(muted), Some(red), Some(border)) = (
                solid(rt, pal.panel),
                solid(rt, pal.hover),
                solid(rt, pal.text),
                solid(rt, pal.muted),
                solid(rt, Color::rgb(0xC42B1C)),
                solid(rt, pal.border),
            ) else {
                return;
            };
            let px = 1.0 / scale;
            // SAFETY: Mọi brush hợp lệ trong phiên `BeginDraw`.
            unsafe {
                rt.FillRoundedRectangle(&rounded(RectF { x: 0.0, y: 0.0, w: layout.w, h: layout.h }, rad), &bg);
                if style.show_border {
                    let edge = RectF { x: px * 0.5, y: px * 0.5, w: layout.w - px, h: layout.h - px };
                    rt.DrawRoundedRectangle(&rounded(edge, rad), &border, px, None);
                }
            }
            for (i, (cell, item)) in layout.cells.iter().zip(items.iter()).enumerate() {
                let f = cell.frame;
                let center = (f.x + f.w * 0.5, f.y + f.h * 0.5);
                placed(rt, center, (self.pressed_scale(i, f), 0.0, 0.0), || {
                    let glow = self.glow.of(PreviewHit::Window(i));
                    // SAFETY: Như trên.
                    unsafe {
                        hover.SetOpacity(glow);
                        rt.FillRoundedRectangle(&rounded(f, rad * 0.5), &hover);
                    }
                    // Mỗi ứng dụng một icon, kể cả khi nó góp nhiều cửa sổ vào nhóm.
                    let first = |n: usize| !item.windows[..n].iter().any(|o| o.app_id == item.windows[n].app_id);
                    let icons = item.windows.iter().enumerate().filter(|(n, _)| first(*n)).filter_map(|(_, w)| w.icon.as_ref());
                    let mut x = f.x + 8.0;
                    for pic in icons.take(HEAD_ICONS) {
                        draw_pic(rt, pic, x, f.y + (HEAD_H - ICON) * 0.5, ICON, ICON, 1.0);
                        x += ICON + 4.0;
                    }
                    let x = x.max(f.x + 8.0 + ICON + 4.0) + 2.0;
                    let grouped = item.group.is_some();
                    let right = if grouped { f.x + f.w - 8.0 } else { cell.close.x - 4.0 };
                    let title = if grouped { format!("Nhóm {} cửa sổ", item.windows.len()) } else { item.windows[0].title.clone() };
                    t.draw(rt, &title, &t.tip_fmt, (x, f.y, right - x, HEAD_H), &text);
                    if !grouped && hot.contains(&PreviewHit::Window(i)) {
                        let c = cell.close;
                        // SAFETY: Như trên.
                        unsafe {
                            red.SetOpacity(self.glow.of(PreviewHit::Close(i)));
                            rt.FillRoundedRectangle(&rounded(c, rad * 0.5), &red);
                        }
                        let scale = self.glow.touch(PreviewHit::Close(i)).scale(16.0);
                        placed(rt, (c.x + c.w * 0.5, c.y + c.h * 0.5), (scale, 0.0, 0.0), || {
                            t.draw(rt, glyph::CLOSE, &t.icon_small_fmt, (c.x, c.y, c.w, c.h), &text);
                        });
                    }
                    for (n, win) in item.windows.iter().enumerate() {
                        if thumbs.get(i).and_then(|c| c.get(n)).is_some_and(Option::is_some) {
                            continue;
                        }
                        // Không có ảnh (cửa sổ thu nhỏ từ lâu): icon lớn thay chỗ.
                        let at = part_rect(cell.thumb, item.parts[n]);
                        let size = 32.0;
                        let (x, y) = (at.x + (at.w - size) * 0.5, at.y + (at.h - size) * 0.5);
                        match &win.icon {
                            Some(pic) => draw_pic(rt, pic, x, y, size, size, 1.0),
                            None => icons::draw_app_fallback(rt, x + 16.0, y + 16.0, size, &muted),
                        }
                    }
                });
            }
        });
        for (i, ((cell, item), thumbs)) in layout.cells.iter().zip(items.iter()).zip(thumbs.iter()).enumerate() {
            let (f, by) = (cell.frame, self.pressed_scale(i, cell.frame));
            // Ảnh do DWM vẽ nên phải co khung của nó cùng nhịp với phần tự vẽ.
            let shrink = |r: RectF| {
                let (cx, cy) = (f.x + f.w * 0.5, f.y + f.h * 0.5);
                RectF { x: cx + (r.x - cx) * by, y: cy + (r.y - cy) * by, w: r.w * by, h: r.h * by }
            };
            for (thumb, &part) in thumbs.iter().zip(&item.parts) {
                if let Some(thumb) = thumb {
                    thumb.place(shrink(part_rect(cell.thumb, part)), scale, level);
                }
            }
        }
        self.lap.finish(self.hwnd, glowing || level < 1.0);
    }
}

/// Chỗ của một cửa sổ trong ảnh của cả nhóm, chừa khe mảnh giữa các cửa sổ.
fn part_rect(thumb: RectF, part: RectF) -> RectF {
    let gap = if part.w < 1.0 || part.h < 1.0 { 1.0 } else { 0.0 };
    RectF {
        x: thumb.x + part.x * thumb.w + gap,
        y: thumb.y + part.y * thumb.h + gap,
        w: part.w * thumb.w - gap * 2.0,
        h: part.h * thumb.h - gap * 2.0,
    }
}

fn rounded(r: RectF, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left: r.x, top: r.y, right: r.x + r.w, bottom: r.y + r.h },
        radiusX: radius,
        radiusY: radius,
    }
}

fn ensure_class() -> HINSTANCE {
    // SAFETY: Đăng ký lớp cửa sổ tĩnh.
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);
        hinst
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: `GWLP_USERDATA` chỉ gán từ `Rc::into_raw` của `PreviewState`.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const PreviewState;
    if ptr.is_null() {
        // SAFETY: Chưa gắn state.
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    if msg == WM_NCDESTROY {
        // SAFETY: Thu hồi đúng một lần khi huỷ cửa sổ.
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
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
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
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MBUTTONUP | WM_MOUSEMOVE if !st.shown.get() => LRESULT(0),
        WM_MOUSEMOVE => {
            if !st.tracking.get() {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: `tme` hợp lệ.
                st.tracking.set(unsafe { TrackMouseEvent(&mut tme) }.is_ok());
            }
            st.hover(st.hit(lp));
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            st.tracking.set(false);
            st.release();
            st.hover(None);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            if let Some(hit) = st.hit(lp) {
                st.glow.press(hit);
                motion::request_frame(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_MBUTTONUP => {
            st.release();
            if let Some(hit) = st.hit(lp) {
                st.pick(hit, msg == WM_MBUTTONUP);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let id = if st.hovered.get().is_some() { IDC_HAND } else { IDC_ARROW };
            // SAFETY: Đặt con trỏ chuẩn.
            unsafe {
                if let Ok(c) = LoadCursorW(None, id) {
                    let _ = SetCursor(Some(c));
                }
            }
            LRESULT(1)
        }
        // SAFETY: Chuyển tiếp mặc định.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}
