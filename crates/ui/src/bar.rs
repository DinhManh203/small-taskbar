//! Cửa sổ taskbar nổi bo góc **4 px**, **không viền**, nền **Translucent** (`HostBackdropBrush` + Gaussian Blur),
//! tích hợp vạch chỉ báo chuyển động lò xo GPU, tooltip và menu chuột phải.

use std::cell::{Cell, RefCell};
use std::mem::size_of;
use std::rc::Rc;

use taskbar_core::color::{Color, Palette};
use taskbar_core::config::{Config, Edge};
use taskbar_core::data::{MenuAction, MenuItem, NetKind, StatusSnapshot, WindowEntry};
use taskbar_core::layout::{BarLayout, HitTarget};
use windows::Foundation::Numerics::Vector2;
use windows::System::DispatcherQueueController;
use windows::UI::Color as UiColor;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionDrawingSurface, CompositionGeometricClip, CompositionRoundedRectangleGeometry,
    CompositionStretch, CompositionSurfaceBrush, Compositor, ContainerVisual, SpriteVisual,
};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ROUNDED_RECT, ID2D1Brush, ID2D1RenderTarget,
};
use windows::Win32::Graphics::Gdi::{CreateRectRgn, CreateRoundRectRgn, DeleteObject, HBRUSH, SetWindowRgn};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
    RO_INIT_SINGLETHREADED, RoInitialize,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetMessageW,
    GetWindowLongPtrW, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, IDC_HAND, KillTimer, LoadCursorW,
    MA_NOACTIVATE, MSG, PostMessageW, PostQuitMessage, RegisterClassExW, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetCursor, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, TranslateMessage, WM_CLOSE, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ERASEBKGND,
    WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY,
    WM_QUIT, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{Interface, PCWSTR, w};

use crate::glass::{self, GlassBrush};
use crate::painter::{WarpPainter, draw_pic};
use crate::popup::{PopupMenu, Tooltip};
use crate::spring;
use crate::start::{StartStyle, StartWindow};
use crate::text::TextEngine;

const CLASS_NAME: PCWSTR = w!("TaskbarUiFloatingBar");
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_CLOCK: usize = 1;
const TIMER_STATUS: usize = 2;
const TIMER_TOOLTIP: usize = 3;
const TIMER_REHIDE: usize = 4;
const STATUS_INTERVAL_MS: u32 = 4_000;
const TOOLTIP_DELAY_MS: u32 = 420;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub mon_x: i32,
    pub mon_y: i32,
    pub mon_w: i32,
    pub mon_h: i32,
    pub scale: f32,
    pub band: Option<(i32, i32)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BarView {
    pub config: Config,
    pub palette: Palette,
    pub glass_active: bool,
    pub fullscreen: bool,
    pub time: String,
    pub date: String,
    pub apps: Vec<WindowEntry>,
    pub status: StatusSnapshot,
    pub hover: Option<HitTarget>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarEvent {
    Tick,
    StatusPoll,
    DisplayChanged,
    Hover(Option<HitTarget>),
    Click(HitTarget),
    MiddleClick(HitTarget),
    RightClick {
        target: HitTarget,
        screen_x: i32,
        screen_y: i32,
    },
    WheelAudio(i32),
    MenuPick(MenuAction),
    RehideTaskbar,
    Closing,
}

type EventHandler = Box<dyn Fn(BarEvent) -> Option<u32>>;
type RawHandler = Box<dyn Fn(u32, usize, isize) -> bool>;

pub struct BarWindow {
    hwnd: HWND,
    state: Rc<BarState>,
    _dispatcher: DispatcherQueueController,
}

struct BarState {
    hwnd: Cell<HWND>,
    compositor: Compositor,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    clip_geom: CompositionRoundedRectangleGeometry,
    clip: CompositionGeometricClip,
    glass_visual: SpriteVisual,
    content_visual: SpriteVisual,
    indicator_visual: SpriteVisual,
    brush: CompositionSurfaceBrush,
    surface: RefCell<Option<CompositionDrawingSurface>>,
    glass_brush: RefCell<Option<GlassBrush>>,
    painter: Rc<WarpPainter>,
    text: Rc<TextEngine>,
    menu: RefCell<Option<PopupMenu>>,
    tooltip: RefCell<Option<Tooltip>>,
    start_menu: RefCell<Option<StartWindow>>,
    view: RefCell<BarView>,
    layout: RefCell<BarLayout>,
    placement: Cell<Placement>,
    phys_rect: Cell<(i32, i32, i32, i32)>,
    phys_size: Cell<(i32, i32)>,
    glass_applied: Cell<bool>,
    topmost_applied: Cell<bool>,
    tracking_mouse: Cell<bool>,
    last_active_hwnd: Cell<Option<isize>>,
    tip_target: Cell<Option<usize>>,
    on_event: RefCell<EventHandler>,
    on_raw: RefCell<Option<RawHandler>>,
}

impl BarWindow {
    pub fn new(
        placement: Placement,
        initial: BarView,
        on_event: impl Fn(BarEvent) -> Option<u32> + 'static,
    ) -> windows::core::Result<Self> {
        // SAFETY: Bật DPI Per-Monitor V2 và WinRT STA trước khi tạo Compositor.
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let _ = RoInitialize(RO_INIT_SINGLETHREADED);
        }

        let options = DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_STA,
        };
        // SAFETY: `options.dwSize` khớp cấu trúc.
        let dispatcher = unsafe { CreateDispatcherQueueController(options)? };

        let hinstance = register_class()?;
        let (x, y, phys_w, phys_h, logical_w) = compute_rect(placement, &initial.config);

        // SAFETY: `CLASS_NAME` đã đăng ký.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                CLASS_NAME,
                w!("TaskbarUI"),
                WS_POPUP,
                x,
                y,
                phys_w,
                phys_h,
                None,
                None,
                Some(hinstance),
                None,
            )?
        };

        let compositor = Compositor::new()?;
        let painter = Rc::new(WarpPainter::new(&compositor)?);
        let text = Rc::new(TextEngine::new()?);

        let interop: ICompositorDesktopInterop = compositor.cast()?;
        // SAFETY: `hwnd` cùng luồng STA với `DispatcherQueueController`.
        let target = unsafe { interop.CreateDesktopWindowTarget(hwnd, true)? };

        let root = compositor.CreateContainerVisual()?;
        let clip_geom = compositor.CreateRoundedRectangleGeometry()?;
        let clip = compositor.CreateGeometricClipWithGeometry(&clip_geom)?;
        root.SetClip(&clip)?;
        target.SetRoot(&root)?;

        let glass_visual = compositor.CreateSpriteVisual()?;
        let content_visual = compositor.CreateSpriteVisual()?;
        let brush = compositor.CreateSurfaceBrush()?;
        brush.SetStretch(CompositionStretch::Fill)?;
        content_visual.SetBrush(&brush)?;

        // Vạch chỉ báo ứng dụng đang mở: SpriteVisual độc lập trượt bằng lò xo GPU.
        let indicator_visual = compositor.CreateSpriteVisual()?;
        indicator_visual.SetOpacity(0.0)?;

        let kids = root.Children()?;
        kids.InsertAtTop(&glass_visual)?;
        kids.InsertAtTop(&content_visual)?;
        kids.InsertAtTop(&indicator_visual)?;

        let initial_layout = BarLayout::compute(
            logical_w,
            initial.config.height,
            &initial.apps,
            initial.status,
        );

        let state = Rc::new(BarState {
            hwnd: Cell::new(hwnd),
            compositor: compositor.clone(),
            _target: target,
            root,
            clip_geom,
            clip,
            glass_visual,
            content_visual,
            indicator_visual,
            brush,
            surface: RefCell::new(None),
            glass_brush: RefCell::new(None),
            painter: Rc::clone(&painter),
            text: Rc::clone(&text),
            menu: RefCell::new(None),
            tooltip: RefCell::new(None),
            start_menu: RefCell::new(None),
            view: RefCell::new(initial),
            layout: RefCell::new(initial_layout),
            placement: Cell::new(placement),
            phys_rect: Cell::new((0, 0, 0, 0)),
            phys_size: Cell::new((0, 0)),
            glass_applied: Cell::new(false),
            topmost_applied: Cell::new(true),
            tracking_mouse: Cell::new(false),
            last_active_hwnd: Cell::new(None),
            tip_target: Cell::new(None),
            on_event: RefCell::new(Box::new(on_event)),
            on_raw: RefCell::new(None),
        });

        let weak = Rc::downgrade(&state);
        if let Ok(menu) = PopupMenu::new(&compositor, Rc::clone(&painter), Rc::clone(&text), move |action| {
            if let Some(st) = weak.upgrade() {
                st.dispatch(BarEvent::MenuPick(action));
            }
        }) {
            *state.menu.borrow_mut() = Some(menu);
        }
        if let Ok(tip) = Tooltip::new(&compositor, painter, text) {
            *state.tooltip.borrow_mut() = Some(tip);
        }

        let raw = Rc::into_raw(Rc::clone(&state));
        // SAFETY: Thu hồi đúng một lần trong `WM_NCDESTROY`.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize) };

        state.apply_layout_and_paint(true)?;

        // SAFETY: Hiện thanh không cướp focus và bật nhịp kiểm tra trạng thái nhẹ 4 giây/lần.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetTimer(Some(hwnd), TIMER_STATUS, STATUS_INTERVAL_MS, None);
        }

        Ok(Self {
            hwnd,
            state,
            _dispatcher: dispatcher,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn set_raw_handler(&self, handler: impl Fn(u32, usize, isize) -> bool + 'static) {
        *self.state.on_raw.borrow_mut() = Some(Box::new(handler));
    }

    pub fn update(&self, placement: Placement, view: BarView) -> windows::core::Result<()> {
        let layout_changed = {
            let prev = self.state.view.borrow();
            let p = &prev.config;
            self.state.placement.get() != placement
                || p.edge != view.config.edge
                || p.full_width != view.config.full_width
                || (p.width - view.config.width).abs() > 0.01
                || (p.height - view.config.height).abs() > 0.01
                || (p.gap - view.config.gap).abs() > 0.01
                || (p.apron - view.config.apron).abs() > 0.01
                || (p.radius - view.config.radius).abs() > 0.01
        };
        self.state.placement.set(placement);
        *self.state.view.borrow_mut() = view;
        self.state.apply_layout_and_paint(layout_changed)
    }

    pub fn attach_start(
        &self,
        username: String,
        on_action: impl Fn(taskbar_core::start::StartAction, Option<String>) + 'static,
    ) {
        let st = &self.state;
        if let Ok(win) = StartWindow::new(
            &st.compositor,
            Rc::clone(&st.painter),
            Rc::clone(&st.text),
            username,
            on_action,
        ) {
            *st.start_menu.borrow_mut() = Some(win);
        }
    }

    pub fn set_start_apps(&self, apps: Vec<taskbar_core::start::StartApp>) {
        if let Some(sm) = self.state.start_menu.borrow().as_ref() {
            sm.set_apps(apps);
        }
    }

    pub fn toggle_start(&self) {
        let st = &self.state;
        st.hide_tip();
        if let Some(menu) = st.menu.borrow().as_ref() {
            menu.hide();
        }
        let p = st.placement.get();
        let v = st.view.borrow();
        let scale = valid_scale(p.scale);
        let bar_r = st.phys_rect.get();
        let (anchor_y, above) = match v.config.edge {
            Edge::Top => (bar_r.1 + bar_r.3, false),
            Edge::Bottom => (bar_r.1, true),
        };
        if let Some(sm) = st.start_menu.borrow().as_ref() {
            sm.toggle(
                bar_r.0,
                anchor_y,
                above,
                (p.mon_x, p.mon_y, p.mon_w, p.mon_h),
                StartStyle {
                    palette: v.palette,
                    radius: v.config.radius,
                    show_border: v.config.show_border,
                    glass_on: st.glass_applied.get(),
                    blur_sigma: v.config.glass_blur * scale,
                    scale,
                    smooth_motion: v.config.smooth_motion,
                },
            );
        }
    }

    pub fn show_menu(&self, items: Vec<MenuItem>, screen_x: i32, screen_y: i32) {
        let st = &self.state;
        st.hide_tip();
        if let Some(sm) = st.start_menu.borrow().as_ref() {
            sm.hide();
        }
        let p = st.placement.get();
        let v = st.view.borrow();
        let scale = valid_scale(p.scale);
        let anchor_y = match v.config.edge {
            Edge::Top => st.phys_rect.get().1 + st.phys_rect.get().3 + 4,
            Edge::Bottom => st.phys_rect.get().1 - 4,
        };
        if let Some(menu) = st.menu.borrow().as_ref() {
            let _ = screen_y;
            menu.show(
                items,
                screen_x,
                anchor_y,
                (p.mon_x, p.mon_y, p.mon_w, p.mon_h),
                scale,
                v.palette,
                v.config.radius,
                v.config.show_border,
                st.glass_applied.get(),
                v.config.glass_blur * scale,
            );
        }
    }

    pub fn schedule_tick(&self, delay_ms: u32) {
        self.state.schedule_tick(delay_ms);
    }

    pub fn schedule_rehide(&self, delay_ms: u32) {
        // SAFETY: Hẹn một nhịp ngắn để ẩn lại taskbar Windows nếu Explorer vừa hiện lại trong cooldown.
        unsafe {
            let _ = SetTimer(Some(self.hwnd), TIMER_REHIDE, delay_ms.max(1), None);
        }
    }

    pub fn close(&self) {
        // SAFETY: Yêu cầu đóng cửa sổ qua message loop.
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

impl Drop for BarWindow {
    fn drop(&mut self) {
        self.state.start_menu.borrow_mut().take();
        self.state.menu.borrow_mut().take();
        self.state.tooltip.borrow_mut().take();
        let _ = self
            .state
            .brush
            .SetSurface(None::<&windows::UI::Composition::ICompositionSurface>);
        if let Some(s) = self.state.surface.borrow_mut().take() {
            let _ = s.Close();
        }
        let _ = self
            .state
            .glass_visual
            .SetBrush(None::<&windows::UI::Composition::CompositionBrush>);
        if let Some(g) = self.state.glass_brush.borrow_mut().take() {
            g.close();
        }
        let _ = self.state.root.SetClip(None::<&windows::UI::Composition::CompositionClip>);
        let _ = self.state.clip.Close();
        let _ = self.state.clip_geom.Close();
        let _ = self.state.indicator_visual.Close();
        let _ = self.state.content_visual.Close();
        let _ = self.state.glass_visual.Close();
        let _ = self.state.brush.Close();
        let _ = self.state.root.Close();
        self.state.painter.trim();
    }
}

impl BarState {
    fn schedule_tick(&self, delay_ms: u32) {
        // SAFETY: Hẹn bộ đếm căn theo đầu giây tiếp theo.
        unsafe {
            let _ = SetTimer(Some(self.hwnd.get()), TIMER_CLOCK, delay_ms.max(16), None);
        }
    }

    fn hide_tip(&self) {
        self.tip_target.set(None);
        // SAFETY: Huỷ bộ đếm tooltip của cửa sổ này.
        unsafe {
            let _ = KillTimer(Some(self.hwnd.get()), TIMER_TOOLTIP);
        }
        if let Some(tip) = self.tooltip.borrow().as_ref() {
            tip.hide();
        }
    }

    fn show_tip_if_pending(&self) {
        let Some(idx) = self.tip_target.get() else {
            return;
        };
        let view = self.view.borrow();
        let layout = self.layout.borrow();
        let (Some(app), Some(rect)) = (view.apps.get(idx), layout.apps.get(idx)) else {
            return;
        };
        let p = self.placement.get();
        let scale = valid_scale(p.scale);
        let bar_rect = self.phys_rect.get();
        let center_x = bar_rect.0 + ((rect.x + rect.w * 0.5) * scale).round() as i32;
        let (anchor_y, above) = match view.config.edge {
            Edge::Top => (bar_rect.1 + bar_rect.3, false),
            Edge::Bottom => (bar_rect.1, true),
        };
        if let Some(tip) = self.tooltip.borrow().as_ref() {
            tip.show(
                &app.title,
                center_x,
                anchor_y,
                above,
                (p.mon_x, p.mon_y, p.mon_w, p.mon_h),
                scale,
                view.palette,
                view.config.radius,
                self.glass_applied.get(),
                view.config.glass_blur * scale,
            );
        }
    }

    fn sync_glass(&self, want_glass: bool, blur_sigma: f32) {
        let applied = want_glass && glass::set_window_backdrop(self.hwnd.get(), true);
        if applied {
            let need_new = self
                .glass_brush
                .borrow()
                .as_ref()
                .is_none_or(|g| (g.sigma - blur_sigma).abs() > 0.25);
            if need_new
                && let Ok(gb) = GlassBrush::create(&self.compositor, blur_sigma)
            {
                let _ = self.glass_visual.SetBrush(&gb.brush);
                if let Some(old) = self.glass_brush.borrow_mut().replace(gb) {
                    old.close();
                }
            }
        } else {
            let _ = glass::set_window_backdrop(self.hwnd.get(), false);
            let _ = self
                .glass_visual
                .SetBrush(None::<&windows::UI::Composition::CompositionBrush>);
            if let Some(old) = self.glass_brush.borrow_mut().take() {
                old.close();
            }
        }
        self.glass_applied.set(applied);
    }

    fn sync_topmost(&self, fullscreen: bool) {
        let want_topmost = !fullscreen;
        if self.topmost_applied.get() == want_topmost {
            return;
        }
        self.topmost_applied.set(want_topmost);
        let z = if want_topmost {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        // SAFETY: Hạ khỏi topmost khi app toàn màn hình chạy để không che game/video.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd.get(),
                Some(z),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    fn sync_indicator(&self, layout: &BarLayout, view: &BarView, scale: f32) {
        let active = view
            .apps
            .iter()
            .enumerate()
            .find(|(_, a)| a.active)
            .and_then(|(i, a)| layout.apps.get(i).map(|r| (a.hwnd, *r)));
        let Some((hwnd, rect)) = active else {
            let _ = self.indicator_visual.SetOpacity(0.0);
            self.last_active_hwnd.set(None);
            return;
        };
        let accent = view.palette.accent;
        if let Ok(b) = self.compositor.CreateColorBrushWithColor(UiColor {
            A: (accent.a * 255.0).round() as u8,
            R: accent.r,
            G: accent.g,
            B: accent.b,
        }) {
            let _ = self.indicator_visual.SetBrush(&b);
        }
        let ind_w = (rect.w * 0.48).clamp(16.0, 28.0) * scale;
        let ind_h = (2.0 * scale).max(2.0);
        let ind_x = (rect.x + rect.w * 0.5) * scale - ind_w * 0.5;
        let ind_y = (rect.y + rect.h) * scale - ind_h - scale;

        if self.last_active_hwnd.get().is_none() {
            let _ = self.indicator_visual.SetOffset(windows::Foundation::Numerics::Vector3 {
                x: ind_x,
                y: ind_y,
                z: 0.0,
            });
            let _ = self.indicator_visual.SetSize(Vector2 { x: ind_w, y: ind_h });
        } else {
            spring::animate_indicator(
                &self.compositor,
                &self.indicator_visual,
                ind_x,
                ind_y,
                ind_w,
                ind_h,
                view.config.smooth_motion,
            );
        }
        let _ = self.indicator_visual.SetOpacity(1.0);
        self.last_active_hwnd.set(Some(hwnd));
    }

    fn apply_layout_and_paint(&self, move_window: bool) -> windows::core::Result<()> {
        let placement = self.placement.get();
        let view = self.view.borrow().clone();
        let scale = valid_scale(placement.scale);
        let (x, y, phys_w, phys_h, logical_w) = compute_rect(placement, &view.config);
        let rect = (x, y, phys_w, phys_h);
        let rect_changed = self.phys_rect.get() != rect;
        let size_changed = self.phys_size.get() != (phys_w, phys_h);
        let radius_px = view.config.radius * scale;

        self.sync_topmost(view.fullscreen);
        self.sync_glass(view.glass_active, view.config.glass_blur * scale);

        if (move_window && rect_changed) || size_changed {
            let z = if view.fullscreen {
                HWND_NOTOPMOST
            } else {
                HWND_TOPMOST
            };
            // SAFETY: Đặt vị trí/kích thước mới cho thanh nổi.
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd.get(),
                    Some(z),
                    x,
                    y,
                    phys_w,
                    phys_h,
                    SWP_NOACTIVATE,
                );
            }
            apply_round_region(self.hwnd.get(), phys_w, phys_h, radius_px.round() as i32);
            self.phys_rect.set(rect);
            let sz = Vector2 {
                x: phys_w as f32,
                y: phys_h as f32,
            };
            self.root.SetSize(sz)?;
            self.clip_geom.SetSize(sz)?;
            self.glass_visual.SetSize(sz)?;
            self.content_visual.SetSize(sz)?;
        }
        self.clip_geom.SetCornerRadius(Vector2 {
            x: radius_px.max(0.0),
            y: radius_px.max(0.0),
        })?;

        if size_changed || self.surface.borrow().is_none() {
            let new_surface = self.painter.create_surface(phys_w, phys_h)?;
            self.brush.SetSurface(&new_surface)?;
            if let Some(old) = self.surface.borrow_mut().replace(new_surface) {
                let _ = old.Close();
            }
            self.phys_size.set((phys_w, phys_h));
        }

        let layout = BarLayout::compute(logical_w, view.config.height, &view.apps, view.status);
        self.sync_indicator(&layout, &view, scale);

        if let Some(surface) = self.surface.borrow().as_ref() {
            self.painter.repaint(surface, scale, |rt| {
                draw_bar(rt, &self.text, &view, &layout, scale);
            })?;
        }
        *self.layout.borrow_mut() = layout;
        Ok(())
    }

    fn hit(&self, x_px: i32, y_px: i32) -> HitTarget {
        let scale = valid_scale(self.placement.get().scale);
        self.layout
            .borrow()
            .hit_test(x_px as f32 / scale, y_px as f32 / scale)
    }

    fn dispatch(&self, event: BarEvent) {
        let next_delay = (self.on_event.borrow())(event);
        if let Some(ms) = next_delay {
            self.schedule_tick(ms);
        }
    }
}

fn valid_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

fn compute_rect(p: Placement, cfg: &Config) -> (i32, i32, i32, i32, f32) {
    let scale = valid_scale(p.scale);
    let mon_logical_w = p.mon_w as f32 / scale;
    let logical_w = cfg.effective_width(mon_logical_w);
    let phys_w = (logical_w * scale).round().max(1.0) as i32;
    let phys_h = (cfg.height * scale).round().max(1.0) as i32;
    let x = p.mon_x + (p.mon_w - phys_w) / 2;
    let (band_top, band_bottom) = p.band.unwrap_or((p.mon_y, p.mon_y + p.mon_h));
    let y = cfg.bar_y_in_band(band_top, band_bottom, scale);
    (x, y, phys_w, phys_h, logical_w)
}

fn apply_round_region(hwnd: HWND, phys_w: i32, phys_h: i32, radius_px: i32) {
    // SAFETY: Khi `SetWindowRgn` thành công, Windows sở hữu `rgn`.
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

fn draw_bar(
    rt: &ID2D1RenderTarget,
    text: &TextEngine,
    view: &BarView,
    layout: &BarLayout,
    scale: f32,
) {
    let w = layout.width;
    let h = layout.height;
    let pal = view.palette;
    let rad = view.config.radius;
    let b = 1.0 / valid_scale(scale);

    let (Some(bg_b), Some(hov_b), Some(act_b), Some(div_b), Some(acc_b), Some(txt_b), Some(mut_b)) = (
        solid(rt, pal.background),
        solid(rt, pal.hover),
        solid(rt, pal.active_bg),
        solid(rt, pal.divider),
        solid(rt, pal.accent),
        solid(rt, pal.text),
        solid(rt, pal.muted),
    ) else {
        return;
    };

    // SAFETY: Mọi brush, rect và layout hợp lệ trong phiên `BeginDraw`.
    unsafe {
        // 1. Nền Translucent / Solid / Wallpaper bo góc 4 px, mặc định không viền.
        let bar_rr = rrect(0.0, 0.0, w, h, rad);
        rt.FillRoundedRectangle(&bar_rr, &bg_b);
        if view.config.show_border
            && let Some(border_b) = solid(rt, pal.border)
        {
            rt.DrawRoundedRectangle(&rrect(b * 0.5, b * 0.5, w - b, h - b, rad), &border_b, b, None);
        }

        // 2. Nút Start (4 ô vuông kiểu Windows 11).
        if view.hover == Some(HitTarget::Start) {
            rt.FillRoundedRectangle(&rrect(layout.start.x, layout.start.y, layout.start.w, layout.start.h, rad), &hov_b);
        }
        let scx = layout.start.x + layout.start.w * 0.5;
        let scy = layout.start.y + layout.start.h * 0.5;
        let tile = 6.5;
        let tgap = 2.0;
        let x0 = scx - tile - tgap * 0.5;
        let y0 = scy - tile - tgap * 0.5;
        for (dx, dy) in [(0.0, 0.0), (tile + tgap, 0.0), (0.0, tile + tgap), (tile + tgap, tile + tgap)] {
            rt.FillRoundedRectangle(&rrect(x0 + dx, y0 + dy, tile, tile, 1.0), &acc_b);
        }

        // Vạch ngăn sau Start.
        let sep_x = layout.start.x + layout.start.w + 4.0;
        rt.FillRectangle(
            &D2D_RECT_F {
                left: sep_x,
                top: 10.0,
                right: sep_x + b,
                bottom: h - 10.0,
            },
            &div_b,
        );

        // 3. Hàng ứng dụng đang mở.
        for (i, r) in layout.apps.iter().enumerate() {
            let Some(app) = view.apps.get(i) else {
                break;
            };
            let hovered = view.hover == Some(HitTarget::App(i));
            if app.active {
                rt.FillRoundedRectangle(&rrect(r.x, r.y, r.w, r.h, rad), &act_b);
            } else if hovered {
                rt.FillRoundedRectangle(&rrect(r.x, r.y, r.w, r.h, rad), &hov_b);
            }
            let alpha = if app.minimized { 0.58 } else { 1.0 };
            let icon_sz = 18.0;
            let ix = r.x + 8.0;
            let iy = r.y + (r.h - icon_sz) * 0.5;
            if let Some(pic) = &app.icon {
                draw_pic(rt, pic, ix, iy, icon_sz, icon_sz, alpha);
            } else {
                rt.FillRoundedRectangle(&rrect(ix + 2.0, iy + 2.0, icon_sz - 4.0, icon_sz - 4.0, 2.0), &mut_b);
            }
            if r.w >= 72.0 {
                let tx = ix + icon_sz + 7.0;
                let tw = (r.x + r.w - tx - 8.0).max(8.0);
                let fg = if app.active {
                    &txt_b
                } else {
                    &mut_b
                };
                if let Ok(tl) = text.layout(&app.title, &text.app_fmt, tw, r.h, false) {
                    rt.DrawTextLayout(
                        Vector2 { x: tx, y: r.y - 0.5 },
                        &tl,
                        fg,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                }
            }
        }

        // 4. Vạch ngăn trước khay trạng thái.
        let rsep_x = layout.net.x - 5.0;
        rt.FillRectangle(
            &D2D_RECT_F {
                left: rsep_x,
                top: 10.0,
                right: rsep_x + b,
                bottom: h - 10.0,
            },
            &div_b,
        );

        // 5. Biểu tượng Mạng.
        let ncx = layout.net.x + layout.net.w * 0.5;
        let ncy = layout.net.y + layout.net.h * 0.5;
        match view.status.net {
            NetKind::Ethernet => {
                rt.DrawRoundedRectangle(&rrect(ncx - 6.0, ncy - 5.0, 12.0, 8.0, 1.5), &txt_b, 1.3, None);
                rt.FillRectangle(
                    &D2D_RECT_F {
                        left: ncx - 3.0,
                        top: ncy + 4.0,
                        right: ncx + 3.0,
                        bottom: ncy + 5.5,
                    },
                    &txt_b,
                );
            }
            NetKind::Wifi => {
                for (half, dy) in [(6.0, -3.5), (3.6, 0.0)] {
                    rt.FillRectangle(
                        &D2D_RECT_F {
                            left: ncx - half,
                            top: ncy + dy,
                            right: ncx + half,
                            bottom: ncy + dy + 1.6,
                        },
                        &txt_b,
                    );
                }
                rt.FillRectangle(
                    &D2D_RECT_F {
                        left: ncx - 1.4,
                        top: ncy + 3.5,
                        right: ncx + 1.4,
                        bottom: ncy + 6.3,
                    },
                    &acc_b,
                );
            }
            NetKind::Offline => {
                rt.DrawLine(
                    Vector2 { x: ncx - 5.0, y: ncy - 5.0 },
                    Vector2 { x: ncx + 5.0, y: ncy + 5.0 },
                    &mut_b,
                    1.4,
                    None,
                );
                rt.DrawLine(
                    Vector2 { x: ncx + 5.0, y: ncy - 5.0 },
                    Vector2 { x: ncx - 5.0, y: ncy + 5.0 },
                    &mut_b,
                    1.4,
                    None,
                );
            }
        }

        // 6. Âm lượng (click tắt/mở tiếng, lăn chuột ±2%).
        if view.hover == Some(HitTarget::Audio) {
            rt.FillRoundedRectangle(&rrect(layout.audio.x, layout.audio.y, layout.audio.w, layout.audio.h, rad), &hov_b);
        }
        let a = view.status.audio;
        let ax = layout.audio.x + 8.0;
        let acy = layout.audio.y + layout.audio.h * 0.5;
        let spk_b = if a.muted || a.level == 0 { &mut_b } else { &txt_b };
        rt.FillRectangle(
            &D2D_RECT_F {
                left: ax,
                top: acy - 3.5,
                right: ax + 4.5,
                bottom: acy + 3.5,
            },
            spk_b,
        );
        rt.FillRectangle(
            &D2D_RECT_F {
                left: ax + 4.5,
                top: acy - 5.5,
                right: ax + 6.5,
                bottom: acy + 5.5,
            },
            spk_b,
        );
        let vol_label = if a.muted {
            "×".to_string()
        } else {
            format!("{}%", a.level)
        };
        if let Ok(vl) = text.layout(&vol_label, &text.status_fmt, layout.audio.w - 19.0, layout.audio.h, true) {
            rt.DrawTextLayout(
                Vector2 {
                    x: ax + 11.0,
                    y: layout.audio.y,
                },
                &vl,
                spk_b,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }

        // 7. Pin (chỉ hiện trên laptop có pin).
        if let (Some(br), Some(bat)) = (layout.battery, view.status.battery) {
            let bx = br.x + 6.0;
            let bcy = br.y + br.h * 0.5;
            rt.DrawRoundedRectangle(&rrect(bx, bcy - 4.5, 13.0, 9.0, 1.5), &txt_b, 1.1, None);
            let fill_w = (9.0 * f32::from(bat.percent) / 100.0).max(1.0);
            let bat_b = if bat.charging { &acc_b } else { &txt_b };
            rt.FillRectangle(
                &D2D_RECT_F {
                    left: bx + 2.0,
                    top: bcy - 2.5,
                    right: bx + 2.0 + fill_w,
                    bottom: bcy + 2.5,
                },
                bat_b,
            );
            let lbl = format!("{}%", bat.percent);
            if let Ok(bl) = text.layout(&lbl, &text.status_fmt, br.w - 22.0, br.h, true) {
                rt.DrawTextLayout(
                    Vector2 { x: bx + 16.0, y: br.y },
                    &bl,
                    &mut_b,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }
        }

        // 8. Ngày & Đồng hồ `tnum`.
        if let Ok(dl) = text.layout(&view.date, &text.date_fmt, layout.date.w, layout.date.h, true) {
            rt.DrawTextLayout(
                Vector2 {
                    x: layout.date.x,
                    y: layout.date.y,
                },
                &dl,
                &mut_b,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
        if let Ok(cl) = text.layout(&view.time, &text.clock_fmt, layout.clock.w, layout.clock.h, true) {
            rt.DrawTextLayout(
                Vector2 {
                    x: layout.clock.x,
                    y: layout.clock.y,
                },
                &cl,
                &txt_b,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }

        // 9. Nút menu `≡`.
        if view.hover == Some(HitTarget::Menu) {
            rt.FillRoundedRectangle(&rrect(layout.menu.x, layout.menu.y, layout.menu.w, layout.menu.h, rad), &hov_b);
        }
        let mcx = layout.menu.x + layout.menu.w * 0.5;
        let mcy = layout.menu.y + layout.menu.h * 0.5;
        for dy in [-4.0, 0.0, 4.0] {
            rt.FillRectangle(
                &D2D_RECT_F {
                    left: mcx - 6.0,
                    top: mcy + dy - 0.6,
                    right: mcx + 6.0,
                    bottom: mcy + dy + 0.6,
                },
                &mut_b,
            );
        }

        // 10. Dải "Hiện desktop" ở mép phải.
        if view.hover == Some(HitTarget::ShowDesktop) {
            rt.FillRoundedRectangle(
                &rrect(layout.show_desktop.x, layout.show_desktop.y, layout.show_desktop.w, layout.show_desktop.h, rad),
                &hov_b,
            );
        }
    }
}

fn register_class() -> windows::core::Result<HINSTANCE> {
    // SAFETY: Đăng ký lớp cửa sổ tĩnh.
    unsafe {
        let hinstance: HINSTANCE = GetModuleHandleW(None)?.into();
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            hCursor: cursor,
            hbrBackground: HBRUSH::default(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);
        Ok(hinstance)
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: `GWLP_USERDATA` chỉ gán từ `Rc::into_raw` của `BarState`.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const BarState;
    if ptr.is_null() {
        // SAFETY: Chưa gắn state.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    if msg == WM_NCDESTROY {
        // SAFETY: Dọn sạch timer và thu hồi đúng một lần `Rc<BarState>`.
        unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_CLOCK);
            let _ = KillTimer(Some(hwnd), TIMER_STATUS);
            let _ = KillTimer(Some(hwnd), TIMER_TOOLTIP);
            let _ = KillTimer(Some(hwnd), TIMER_REHIDE);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Rc::from_raw(ptr));
            PostQuitMessage(0);
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
    }
    // SAFETY: Giữ refcount sống trong lời gọi.
    let state = unsafe {
        Rc::increment_strong_count(ptr);
        Rc::from_raw(ptr)
    };

    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_TIMER if wparam.0 == TIMER_CLOCK => {
            state.dispatch(BarEvent::Tick);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_STATUS => {
            state.dispatch(BarEvent::StatusPoll);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_TOOLTIP => {
            // SAFETY: Huỷ one-shot timer rồi hiển thị tooltip.
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_TOOLTIP);
            }
            state.show_tip_if_pending();
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_REHIDE => {
            // SAFETY: Huỷ one-shot timer rồi thử ẩn lại taskbar Windows.
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_REHIDE);
            }
            state.dispatch(BarEvent::RehideTaskbar);
            LRESULT(0)
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            state.dispatch(BarEvent::DisplayChanged);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if !state.tracking_mouse.get() {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: `tme` hợp lệ.
                if unsafe { TrackMouseEvent(&mut tme) }.is_ok() {
                    state.tracking_mouse.set(true);
                }
            }
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let hit = state.hit(x, y);
            let want_tip = match hit {
                HitTarget::App(i) => Some(i),
                _ => None,
            };
            if want_tip != state.tip_target.get() {
                state.hide_tip();
                if let Some(idx) = want_tip {
                    state.tip_target.set(Some(idx));
                    // SAFETY: Hẹn tooltip sau 420 ms đứng yên trên icon app.
                    unsafe {
                        let _ = SetTimer(Some(hwnd), TIMER_TOOLTIP, TOOLTIP_DELAY_MS, None);
                    }
                }
            }
            state.dispatch(BarEvent::Hover(Some(hit)));
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            state.tracking_mouse.set(false);
            state.hide_tip();
            state.dispatch(BarEvent::Hover(None));
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let interactive = !matches!(state.view.borrow().hover, None | Some(HitTarget::Empty));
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
            state.hide_tip();
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            state.dispatch(BarEvent::Click(state.hit(x, y)));
            LRESULT(0)
        }
        WM_MBUTTONUP => {
            state.hide_tip();
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            state.dispatch(BarEvent::MiddleClick(state.hit(x, y)));
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            state.hide_tip();
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let bar_r = state.phys_rect.get();
            state.dispatch(BarEvent::RightClick {
                target: state.hit(x, y),
                screen_x: bar_r.0 + x,
                screen_y: bar_r.1 + y,
            });
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let steps = delta / 120;
            if steps != 0 {
                state.dispatch(BarEvent::WheelAudio(steps));
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            state.hide_tip();
            state.dispatch(BarEvent::Closing);
            // SAFETY: Huỷ cửa sổ chính.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        other => {
            let handled = state
                .on_raw
                .borrow()
                .as_ref()
                .is_some_and(|cb| cb(other, wparam.0, lparam.0));
            if handled {
                LRESULT(0)
            } else {
                // SAFETY: Chuyển tiếp mặc định.
                unsafe { DefWindowProcW(hwnd, other, wparam, lparam) }
            }
        }
    }
}

pub fn run() {
    let mut msg = MSG::default();
    // SAFETY: Vòng lặp tin nhắn chuẩn trên luồng giao diện.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if msg.message == WM_QUIT {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
