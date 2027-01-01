//! Cửa sổ taskbar nổi dạng cụm kiểu Pilune (3 đảo 4 px tách nhau hoặc thanh liền),
//! **không viền**, nền **Translucent** (`HostBackdropBrush` + Gaussian Blur),
//! icon vector Direct2D, chip CPU/RAM live, chỉ báo lò xo GPU, Control Center và Start Menu.

use std::cell::{Cell, RefCell};
use std::mem::size_of;
use std::rc::Rc;
use std::time::Instant;

use taskbar_core::clock::LocalTime;
use taskbar_core::color::{Color, Palette, ThemeMode};
use taskbar_core::config::{Config, Edge};
use taskbar_core::data::{MenuAction, MenuItem, NetKind, QuickStatus, StatusSnapshot, SystemMetrics, TrayIcon};
use taskbar_core::groups::AppGroup;
use taskbar_core::preview::preview_items;
use taskbar_core::snap::SnapGroup;
use taskbar_core::gadgets::Gadget;
use taskbar_core::layout::{
    APP_ICON, APP_SLOT_LABEL_MIN, BarLayout, BarSpec, HitTarget, RectF, TRAY_ICON,
};
use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::System::DispatcherQueueController;
use windows::UI::Color as UiColor;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionDrawingSurface, CompositionGeometricClip, CompositionRoundedRectangleGeometry,
    CompositionShadow, CompositionStretch, CompositionSurfaceBrush, Compositor, ContainerVisual, SpriteVisual,
};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ROUNDED_RECT, ID2D1Brush, ID2D1RenderTarget,
};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, DeleteObject, HBRUSH, RGN_OR, SetWindowRgn,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
    RO_INIT_SINGLETHREADED, RoInitialize,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetCursorPos, GetMessageW,
    GetWindowLongPtrW, HWND_BOTTOM, HWND_TOPMOST, IDC_ARROW, IDC_HAND, KillTimer, LoadCursorW,
    MA_NOACTIVATE, MSG, PostMessageW, PostQuitMessage, RegisterClassExW, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetCursor, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, TranslateMessage, WM_CLOSE, WM_DISPLAYCHANGE, WM_DPICHANGED, ENDSESSION_CLOSEAPP, WM_ENDSESSION, WM_ERASEBKGND,
    WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY,
    WM_QUIT, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{Interface, PCWSTR, w};

use crate::control::{ControlAction, ControlStyle, ControlWindow, Panel};
use crate::glass::{self, GlassBrush};
use crate::{glyph, icons};
use crate::painter::{WarpPainter, draw_pic};
use crate::popup::{PopupMenu, Tooltip};
use crate::preview::{PreviewPlace, PreviewWindow};
use crate::motion::{self, Bounce, Glow, Lap, Touch, WM_APP_FRAME, placed};
use crate::spring;
use crate::start::{StartStyle, StartWindow};
use crate::text::TextEngine;

pub const CLASS_NAME: PCWSTR = w!("TaskbarUiFloatingBar");
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Bóng đổ dưới chữ khi thanh trong suốt: độ nhoè (DIP) và độ đậm.
const HALO_BLUR: f32 = 3.0;
const HALO_OPACITY: f32 = 0.9;
const TIMER_CLOCK: usize = 1;
const TIMER_STATUS: usize = 2;
const TIMER_TOOLTIP: usize = 3;
const TIMER_REHIDE: usize = 4;
const TIMER_PREVIEW: usize = 5;
const STATUS_INTERVAL_MS: u32 = 2_000;
const TOOLTIP_DELAY_MS: u32 = 420;
/// Đang xem ảnh cửa sổ của một ứng dụng thì rê sang ứng dụng khác là đổi gần như ngay.
const PREVIEW_SWITCH_MS: u32 = 60;
/// Nhịp xem con trỏ còn ở bảng ảnh không; rời đi đủ số nhịp này mới đóng.
const PREVIEW_CHECK_MS: u32 = 80;
const PREVIEW_AWAY: u8 = 4;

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
    pub now: LocalTime,
    pub time: String,
    pub date: String,
    pub apps: Vec<AppGroup>,
    /// Các nhóm cửa sổ đang chia màn hình.
    pub snaps: Vec<SnapGroup>,
    pub status: StatusSnapshot,
    pub metrics: SystemMetrics,
    pub quick: QuickStatus,
    /// Pin thiết bị không dây; rỗng khi tắt trong cấu hình.
    pub gadgets: Vec<Gadget>,
    /// Số thông báo chưa xem.
    pub unread: usize,
    /// Icon khay luôn hiện trên thanh.
    pub tray: Vec<TrayIcon>,
    /// Icon khay nằm trong bảng sau mũi tên.
    pub tray_rest: Vec<TrayIcon>,
    pub tray_open: bool,
    /// Mép trái và phải (điểm ảnh màn hình) của ô Search gốc đang nằm ở chỗ dock.
    pub search_box: Option<(i32, i32)>,
    pub hover: Option<HitTarget>,
}

impl BarView {
    /// `bar_x` là mép trái của thanh trên màn hình (điểm ảnh).
    fn spec(&self, width: f32, bar_x: i32, scale: f32) -> BarSpec {
        BarSpec {
            width,
            height: self.config.height,
            app_count: self.apps.len(),
            labels: self.config.app_labels,
            status: self.status,
            tray_count: self.tray.len(),
            tray_more: !self.tray_rest.is_empty(),
            clustered: self.config.clustered,
            show_sys_chip: self.config.show_sys_chip,
            gadget_count: self.gadgets.len(),
            shell_buttons: self.config.shell_buttons,
            search_box: self.search_box.map(|(from, to)| {
                let local = |x: i32| (x - bar_x) as f32 / scale;
                (local(from), local(to))
            }),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarEvent {
    /// Sắp hiện ảnh cửa sổ của một nút.
    PreviewOpening,
    Tick,
    StatusPoll,
    DisplayChanged,
    Hover(Option<HitTarget>),
    Click(HitTarget),
    /// Đang kéo nút chứa cửa sổ `hwnd` tới vị trí `to`.
    Reorder {
        hwnd: isize,
        to: usize,
    },
    /// Đã thả nút, thứ tự mới cần được lưu.
    ReorderDone,
    MiddleClick(HitTarget),
    RightClick {
        target: HitTarget,
        screen_x: i32,
    },
    WheelAudio(i32),
    MenuPick(MenuAction),
    RehideTaskbar,
    Closing,
    /// Windows đang tắt máy, khởi động lại hoặc đăng xuất.
    SessionEnding,
}

/// Nút ứng dụng đang được nhấn giữ; `moved` khi đã kéo đủ xa để thành thao tác sắp xếp.
#[derive(Clone, Copy)]
struct Drag {
    hwnd: isize,
    start_x: i32,
    /// Khoảng cách (DIP) từ mép trái nút tới con trỏ lúc nhấn.
    grab: f32,
    x: i32,
    moved: bool,
}

const DRAG_THRESHOLD: f32 = 5.0;
const MK_LBUTTON: usize = 0x0001;

type EventHandler = Box<dyn Fn(BarEvent) -> Option<u32>>;
type RawHandler = Box<dyn Fn(u32, usize, isize) -> bool>;
type RgnKey = (bool, i32, i32, i32, i32, i32, i32);

/// Mọi chuyển động của các nút trên thanh, trừ vị trí.
#[derive(Default)]
struct Feel {
    glow: Glow<HitTarget>,
    /// Cửa sổ đang dùng: nền nút sáng dần lên và tắt dần.
    active: Glow<isize>,
    /// Nút của ứng dụng vừa mở đang phóng lên.
    pops: RefCell<Vec<(isize, Bounce)>>,
    /// Mũi tên của khay lật nửa vòng khi bảng icon ẩn mở.
    arrow: Cell<Bounce>,
    /// Lúc chuông bắt đầu rung vì có thông báo mới.
    ring: Cell<Option<Instant>>,
    unread: Cell<usize>,
}

/// Nút mới bắt đầu từ cỡ này.
const POP_FROM: f32 = 0.45;

impl Feel {
    /// Tiến `dt` giây; `old` là các nút của khung trước. `true` nếu còn gì đang đổi.
    fn step(&self, view: &BarView, old: Option<&[isize]>, hot: Option<HitTarget>, dt: f32) -> bool {
        let still = !dt.is_finite();
        let mut moving = self.glow.step(hot.as_slice(), dt);

        let lit: Vec<isize> = view.apps.iter().filter(|g| g.is_active()).map(|g| g.main().hwnd).collect();
        if old.is_some() {
            moving |= self.active.step(&lit, dt);
        } else {
            self.active.snap(&lit);
        }

        let mut pops = self.pops.borrow_mut();
        pops.retain_mut(|(_, pop)| pop.step(1.0, dt));
        if let Some(old) = old.filter(|_| !still) {
            let new = view.apps.iter().filter(|g| !old.iter().any(|&k| g.contains(k)));
            pops.extend(new.map(|g| (g.main().hwnd, Bounce::at(POP_FROM))));
        }
        moving |= !pops.is_empty();

        let mut arrow = self.arrow.get();
        moving |= arrow.step(if view.tray_open { 1.0 } else { 0.0 }, dt);
        self.arrow.set(arrow);

        let unread = view.unread;
        if unread > self.unread.replace(unread) && old.is_some() && !still {
            self.ring.set(Some(Instant::now()));
        }
        let ringing = self.ring.get().is_some_and(|t| t.elapsed().as_secs_f32() < motion::RING_TIME);
        if !ringing || still {
            self.ring.set(None);
        }
        moving || ringing
    }

    fn pop(&self, group: &AppGroup) -> f32 {
        self.pops.borrow().iter().find(|(k, _)| group.contains(*k)).map_or(1.0, |(_, p)| p.x)
    }

    fn active(&self, group: &AppGroup) -> f32 {
        group.windows.iter().map(|w| self.active.of(w.hwnd)).fold(0.0, f32::max)
    }

    /// Góc nghiêng của chuông và cỡ của số đếm trên nó.
    fn ring(&self) -> (f32, f32) {
        self.ring.get().map_or((0.0, 1.0), |t| {
            let t = t.elapsed().as_secs_f32();
            let left = (1.0 - t / 0.3).max(0.0);
            (motion::ring_turn(t), 1.0 + 0.5 * left * left)
        })
    }
}

struct Shown {
    layout: BarLayout,
    /// Cửa sổ chính của từng nút và mã của từng icon khay, để nhận ra cùng một nút sau khi đổi chỗ.
    apps: Vec<isize>,
    tray: Vec<u32>,
}

#[derive(Clone, Copy, PartialEq)]
struct Indicator {
    hwnd: isize,
    rect: RectF,
    scale: f32,
    accent: Color,
}

struct GlassIsland {
    visual: SpriteVisual,
    geom: CompositionRoundedRectangleGeometry,
    clip: CompositionGeometricClip,
}

impl GlassIsland {
    fn new(comp: &Compositor) -> windows::core::Result<Self> {
        let visual = comp.CreateSpriteVisual()?;
        let geom = comp.CreateRoundedRectangleGeometry()?;
        let clip = comp.CreateGeometricClipWithGeometry(&geom)?;
        visual.SetClip(&clip)?;
        visual.SetIsVisible(false)?;
        Ok(Self { visual, geom, clip })
    }

    fn set_rect(&self, rect: Option<RectF>, scale: f32, radius_px: f32) {
        let Some(r) = rect else {
            let _ = self.visual.SetIsVisible(false);
            return;
        };
        let sz = Vector2 {
            x: (r.w * scale).max(1.0),
            y: (r.h * scale).max(1.0),
        };
        let _ = self.visual.SetOffset(Vector3 {
            x: r.x * scale,
            y: r.y * scale,
            z: 0.0,
        });
        let _ = self.visual.SetSize(sz);
        let _ = self.geom.SetSize(sz);
        let _ = self.geom.SetCornerRadius(Vector2 {
            x: radius_px.max(0.0),
            y: radius_px.max(0.0),
        });
        let _ = self.visual.SetIsVisible(true);
    }

    fn close(&self) {
        let _ = self
            .visual
            .SetBrush(None::<&windows::UI::Composition::CompositionBrush>);
        let _ = self
            .visual
            .SetClip(None::<&windows::UI::Composition::CompositionClip>);
        let _ = self.clip.Close();
        let _ = self.geom.Close();
        let _ = self.visual.Close();
    }
}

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
    islands: [GlassIsland; 3],
    content_visual: SpriteVisual,
    indicator_visual: SpriteVisual,
    brush: CompositionSurfaceBrush,
    surface: RefCell<Option<CompositionDrawingSurface>>,
    glass_brush: RefCell<Option<GlassBrush>>,
    /// Độ nhoè (điểm ảnh) của bóng đổ đang có dưới chữ và biểu tượng; 0 là không có.
    halo: Cell<f32>,
    painter: Rc<WarpPainter>,
    text: Rc<TextEngine>,
    menu: RefCell<Option<PopupMenu>>,
    tooltip: RefCell<Option<Tooltip>>,
    preview: RefCell<Option<PreviewWindow>>,
    /// Số nhịp liên tiếp con trỏ không ở bảng ảnh hay nút của nó.
    preview_away: Cell<u8>,
    /// Chỗ con trỏ đứng khi bảng ảnh vừa xếp lại: bảng co vào thì vẫn giữ mở tới khi chuột nhúc nhích.
    preview_rest: Cell<Option<POINT>>,
    /// Bảng ảnh mở do bấm: bấm lại nút đó thì đóng.
    preview_clicked: Cell<bool>,
    start_menu: RefCell<Option<StartWindow>>,
    control_center: RefCell<Option<ControlWindow>>,
    view: RefCell<BarView>,
    layout: RefCell<BarLayout>,
    placement: Cell<Placement>,
    phys_rect: Cell<(i32, i32, i32, i32)>,
    phys_size: Cell<(i32, i32)>,
    last_rgn_key: Cell<Option<RgnKey>>,
    glass_applied: Cell<bool>,
    topmost_applied: Cell<bool>,
    tracking_mouse: Cell<bool>,
    drag: Cell<Option<Drag>>,
    /// Vị trí vạch chỉ báo đã đặt lần cuối; `None` khi đang ẩn.
    indicator_at: Cell<Option<Indicator>>,
    /// Bố cục đang thấy trên màn hình, trượt dần tới `layout`.
    shown: RefCell<Option<Shown>>,
    feel: Feel,
    lap: Lap,
    tip_target: Cell<Option<HitTarget>>,
    /// Nút vừa bấm: không hiện tên lại cho tới khi con trỏ rời nó, kẻo che menu vừa mở.
    tip_muted: Cell<Option<HitTarget>>,
    /// Nút đang mở menu; bấm lại chính nút đó thì chỉ đóng menu.
    menu_owner: Cell<Option<HitTarget>>,
    on_event: RefCell<EventHandler>,
    on_raw: RefCell<Option<RawHandler>>,
    /// Phần bánh xe chưa đủ một nấc.
    wheel: Cell<i32>,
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
                w!("SmallTaskbar"),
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
        target.SetRoot(&root)?;

        let islands = [
            GlassIsland::new(&compositor)?,
            GlassIsland::new(&compositor)?,
            GlassIsland::new(&compositor)?,
        ];
        let content_visual = compositor.CreateSpriteVisual()?;
        let brush = compositor.CreateSurfaceBrush()?;
        brush.SetStretch(CompositionStretch::Fill)?;
        content_visual.SetBrush(&brush)?;

        let indicator_visual = compositor.CreateSpriteVisual()?;
        indicator_visual.SetOpacity(0.0)?;

        let kids = root.Children()?;
        for isl in &islands {
            kids.InsertAtTop(&isl.visual)?;
        }
        kids.InsertAtTop(&content_visual)?;
        kids.InsertAtTop(&indicator_visual)?;

        let initial_layout = BarLayout::compute(initial.spec(logical_w, x, valid_scale(placement.scale)));

        let state = Rc::new(BarState {
            hwnd: Cell::new(hwnd),
            compositor: compositor.clone(),
            _target: target,
            root,
            islands,
            content_visual,
            indicator_visual,
            brush,
            surface: RefCell::new(None),
            glass_brush: RefCell::new(None),
            halo: Cell::new(0.0),
            painter: Rc::clone(&painter),
            text: Rc::clone(&text),
            menu: RefCell::new(None),
            tooltip: RefCell::new(None),
            preview: RefCell::new(None),
            preview_away: Cell::new(0),
            preview_rest: Cell::new(None),
            preview_clicked: Cell::new(false),
            start_menu: RefCell::new(None),
            control_center: RefCell::new(None),
            view: RefCell::new(initial),
            layout: RefCell::new(initial_layout),
            placement: Cell::new(placement),
            phys_rect: Cell::new((0, 0, 0, 0)),
            phys_size: Cell::new((0, 0)),
            last_rgn_key: Cell::new(None),
            glass_applied: Cell::new(false),
            topmost_applied: Cell::new(true),
            tracking_mouse: Cell::new(false),
            drag: Cell::new(None),
            indicator_at: Cell::new(None),
            shown: RefCell::new(None),
            feel: Feel::default(),
            lap: Lap::default(),
            tip_target: Cell::new(None),
            tip_muted: Cell::new(None),
            menu_owner: Cell::new(None),
            on_event: RefCell::new(Box::new(on_event)),
            on_raw: RefCell::new(None),
            wheel: Cell::new(0),
        });

        let weak = Rc::downgrade(&state);
        if let Ok(menu) = PopupMenu::new(&compositor, Rc::clone(&painter), Rc::clone(&text), move |action| {
            if let Some(st) = weak.upgrade() {
                st.dispatch(BarEvent::MenuPick(action));
            }
        }) {
            *state.menu.borrow_mut() = Some(menu);
        }
        let weak = Rc::downgrade(&state);
        if let Ok(preview) = PreviewWindow::new(&compositor, Rc::clone(&painter), Rc::clone(&text), move |action| {
            if let Some(st) = weak.upgrade() {
                st.dispatch(BarEvent::MenuPick(action));
            }
        }) {
            *state.preview.borrow_mut() = Some(preview);
        }
        if let Ok(tip) = Tooltip::new(&compositor, painter, text) {
            *state.tooltip.borrow_mut() = Some(tip);
        }

        let raw = Rc::into_raw(Rc::clone(&state));
        // SAFETY: Thu hồi đúng một lần trong `WM_NCDESTROY`.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize) };

        state.apply_layout_and_paint(true)?;

        // SAFETY: Hiện thanh không cướp focus và bật nhịp đo trạng thái/CPU/RAM 2 giây/lần.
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
                || p.clustered != view.config.clustered
                || p.show_sys_chip != view.config.show_sys_chip
        };
        self.state.placement.set(placement);
        *self.state.view.borrow_mut() = view;
        self.state.apply_layout_and_paint(layout_changed)?;
        self.state.refresh_control_if_open();
        self.state.refresh_preview();
        Ok(())
    }

    pub fn attach_start(
        &self,
        account: taskbar_core::start::Account,
        on_action: impl Fn(taskbar_core::start::StartAction, Option<String>) + 'static,
    ) {
        let st = &self.state;
        if let Ok(win) = StartWindow::new(
            &st.compositor,
            Rc::clone(&st.painter),
            Rc::clone(&st.text),
            account,
            on_action,
        ) {
            *st.start_menu.borrow_mut() = Some(win);
        }
    }

    pub fn attach_control(&self, on_action: impl Fn(ControlAction) + 'static) {
        let st = &self.state;
        if let Ok(win) = ControlWindow::new(
            &st.compositor,
            Rc::clone(&st.painter),
            Rc::clone(&st.text),
            on_action,
        ) {
            *st.control_center.borrow_mut() = Some(win);
        }
    }

    pub fn set_account(&self, account: taskbar_core::start::Account) {
        if let Some(sm) = self.state.start_menu.borrow().as_ref() {
            sm.set_account(account);
        }
    }

    pub fn set_start_apps(&self, apps: Vec<taskbar_core::start::StartApp>) {
        if let Some(sm) = self.state.start_menu.borrow().as_ref() {
            sm.set_apps(apps);
        }
    }

    /// Tệp và thư mục vừa tìm được cho đoạn gõ `query`.
    pub fn set_found(&self, query: &str, items: Vec<taskbar_core::start::StartApp>) {
        if let Some(sm) = self.state.start_menu.borrow().as_ref() {
            sm.set_found(query, items);
        }
    }

    pub fn set_notices(&self, list: taskbar_core::notices::NoticeList) {
        if let Some(cc) = self.state.control_center.borrow().as_ref() {
            cc.set_notices(list);
        }
    }

    pub fn set_page_data(&self, data: taskbar_core::pages::PageData) {
        if let Some(cc) = self.state.control_center.borrow().as_ref() {
            cc.set_page_data(data);
        }
    }

    /// Khung của một nút trên màn hình: trái, trên, phải, dưới (điểm ảnh).
    pub fn screen_rect(&self, target: HitTarget) -> Option<(i32, i32, i32, i32)> {
        let st = &self.state;
        let r = target_rect(&st.layout.borrow(), target)?;
        let (bx, by, ..) = st.phys_rect.get();
        let scale = valid_scale(st.placement.get().scale);
        let px = |v: f32| (v * scale).round() as i32;
        Some((bx + px(r.x), by + px(r.y), bx + px(r.x + r.w), by + px(r.y + r.h)))
    }

    /// `finder` mở bảng tìm kiếm thay cho lưới Start. Trả về `true` nếu bảng đang mở.
    pub fn toggle_start(&self, finder: bool) -> bool {
        let st = &self.state;
        st.hide_tip();
        st.hide_preview();
        if let Some(menu) = st.menu.borrow().as_ref() {
            menu.hide();
        }
        if let Some(cc) = st.control_center.borrow().as_ref() {
            cc.hide();
        }
        let p = st.placement.get();
        let v = st.view.borrow();
        let scale = valid_scale(p.scale);
        let bar_r = st.phys_rect.get();
        let (anchor_y, above) = match v.config.edge {
            Edge::Top => (bar_r.1 + bar_r.3, false),
            Edge::Bottom => (bar_r.1, true),
        };
        let menu = st.start_menu.borrow();
        menu.as_ref().is_some_and(|sm| {
            sm.toggle(
                anchor_y,
                above,
                (p.mon_x, p.mon_y, p.mon_w, p.mon_h),
                StartStyle {
                    palette: v.palette,
                    radius: v.config.radius * 2.0,
                    show_border: v.config.show_border,
                    glass_on: st.glass_applied.get(),
                    blur_sigma: v.config.glass_blur * scale,
                    scale,
                    smooth_motion: v.config.smooth_motion,
                },
                finder,
            );
            sm.is_visible()
        })
    }

    /// Mở Start (hoặc bảng tìm kiếm) nếu chưa mở và cho nó nhận phím; `true` khi đã nhận được.
    pub fn focus_start(&self, finder: bool) -> bool {
        let open = self.state.start_menu.borrow().as_ref().is_some_and(StartWindow::is_visible);
        (open || self.toggle_start(finder)) && self.state.start_menu.borrow().as_ref().is_some_and(StartWindow::focus)
    }

    pub fn toggle_control(&self, panel: Panel) {
        let st = &self.state;
        st.hide_tip();
        st.hide_preview();
        if let Some(menu) = st.menu.borrow().as_ref() {
            menu.hide();
        }
        if let Some(sm) = st.start_menu.borrow().as_ref() {
            sm.hide();
        }
        let p = st.placement.get();
        let v = st.view.borrow();
        let scale = valid_scale(p.scale);
        let bar_r = st.phys_rect.get();
        let (anchor_y, above) = match v.config.edge {
            Edge::Top => (bar_r.1 + bar_r.3, false),
            Edge::Bottom => (bar_r.1, true),
        };
        let more = target_rect(&st.layout.borrow(), HitTarget::TrayMore);
        let anchor_x = match more {
            Some(r) if panel == Panel::Tray => bar_r.0 + ((r.x + r.w * 0.5) * scale).round() as i32,
            _ => bar_r.0 + bar_r.2,
        };
        if let Some(cc) = st.control_center.borrow().as_ref() {
            cc.set_tray(v.tray_rest.clone());
            cc.toggle(
                panel,
                anchor_x,
                anchor_y,
                above,
                (p.mon_x, p.mon_y, p.mon_w, p.mon_h),
                st.control_style(&v, scale),
            );
        }
    }

    /// Đóng mọi bảng và menu của thanh, trước khi mở một bảng gốc của Windows.
    pub fn close_panels(&self) {
        let st = &self.state;
        st.hide_tip();
        st.hide_preview();
        if let Some(menu) = st.menu.borrow().as_ref() {
            menu.hide();
        }
        if let Some(sm) = st.start_menu.borrow().as_ref() {
            sm.hide();
        }
        if let Some(cc) = st.control_center.borrow().as_ref() {
            cc.hide();
        }
    }

    pub fn is_panel_open(&self, panel: Panel) -> bool {
        self.state.control_center.borrow().as_ref().is_some_and(|cc| cc.is_open(panel))
    }

    /// Bấm vào nút có nhiều cửa sổ: mở bảng ảnh, bấm lần nữa thì đóng. `false` nếu nhiều quá không xếp vừa.
    pub fn toggle_preview(&self, target: HitTarget) -> bool {
        let st = &self.state;
        if st.preview_shows(target) && st.preview_clicked.get() {
            st.hide_preview();
            return true;
        }
        let shown = st.show_preview(target);
        st.preview_clicked.set(shown);
        shown
    }

    /// Như [`Self::show_menu_for`] nhưng gọi được từ ngoài cú bấm chuột (phím tắt, menu nối tiếp).
    pub fn toggle_menu_for(&self, target: HitTarget, items: Vec<MenuItem>) {
        self.state.close_menu();
        self.show_menu_for(target, items);
    }

    /// Mở menu thẳng hàng với một nút trên thanh; bấm lại nút đó sẽ đóng menu.
    pub fn show_menu_for(&self, target: HitTarget, items: Vec<MenuItem>) {
        let st = &self.state;
        if st.menu_owner.take() == Some(target) || items.is_empty() {
            return;
        }
        let Some(rect) = target_rect(&st.layout.borrow(), target) else {
            return;
        };
        let scale = valid_scale(st.placement.get().scale);
        let x = st.phys_rect.get().0 + (rect.x * scale).round() as i32;
        self.show_menu(items, x);
        st.menu_owner.set(Some(target));
    }

    pub fn show_menu(&self, items: Vec<MenuItem>, screen_x: i32) {
        let st = &self.state;
        st.menu_owner.set(None);
        st.hide_tip();
        st.hide_preview();
        if let Some(sm) = st.start_menu.borrow().as_ref() {
            sm.hide();
        }
        if let Some(cc) = st.control_center.borrow().as_ref() {
            cc.hide();
        }
        let p = st.placement.get();
        let v = st.view.borrow();
        let scale = valid_scale(p.scale);
        let (anchor_y, above) = match v.config.edge {
            Edge::Top => (st.phys_rect.get().1 + st.phys_rect.get().3 + 6, false),
            Edge::Bottom => (st.phys_rect.get().1 - 6, true),
        };
        if let Some(menu) = st.menu.borrow().as_ref() {
            menu.show(
                items,
                screen_x,
                anchor_y,
                above,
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
        self.state.control_center.borrow_mut().take();
        self.state.start_menu.borrow_mut().take();
        self.state.menu.borrow_mut().take();
        self.state.tooltip.borrow_mut().take();
        self.state.preview.borrow_mut().take();
        let _ = self
            .state
            .brush
            .SetSurface(None::<&windows::UI::Composition::ICompositionSurface>);
        if let Some(s) = self.state.surface.borrow_mut().take() {
            let _ = s.Close();
        }
        for isl in &self.state.islands {
            isl.close();
        }
        if let Some(g) = self.state.glass_brush.borrow_mut().take() {
            g.close();
        }
        let _ = self.state.indicator_visual.Close();
        let _ = self.state.content_visual.Close();
        let _ = self.state.brush.Close();
        let _ = self.state.root.Close();
        self.state.painter.trim();
    }
}

impl BarState {
    fn control_style(&self, v: &BarView, scale: f32) -> ControlStyle {
        ControlStyle {
            palette: v.palette,
            show_border: v.config.show_border,
            smooth_motion: v.config.smooth_motion,
            radius: v.config.radius * 2.0,
            glass_on: self.glass_applied.get(),
            blur_sigma: v.config.glass_blur * scale,
            scale,
            now: v.now,
            show_seconds: v.config.show_seconds,
            status: v.status,
            quick: v.quick,
        }
    }

    fn refresh_control_if_open(&self) {
        if let Some(cc) = self.control_center.borrow().as_ref()
            && cc.is_visible()
        {
            let v = self.view.borrow();
            let scale = valid_scale(self.placement.get().scale);
            cc.set_tray(v.tray_rest.clone());
            cc.refresh(self.control_style(&v, scale));
        }
    }

    fn schedule_tick(&self, delay_ms: u32) {
        // SAFETY: Hẹn bộ đếm căn theo đầu giây tiếp theo.
        unsafe {
            let _ = SetTimer(Some(self.hwnd.get()), TIMER_CLOCK, delay_ms.max(16), None);
        }
    }

    /// Đóng menu đang mở trước khi xử lý cú bấm; quên nút chủ nếu menu đã tự đóng từ trước.
    fn close_menu(&self) {
        let was_open = self.menu.borrow().as_ref().is_some_and(PopupMenu::is_visible);
        if !was_open {
            self.menu_owner.set(None);
        } else if let Some(menu) = self.menu.borrow().as_ref() {
            menu.hide();
        }
    }

    /// Cú bấm không mở menu nào thì bỏ nút chủ cũ.
    fn menu_owner_settled(&self) {
        if !self.menu.borrow().as_ref().is_some_and(PopupMenu::is_visible) {
            self.menu_owner.set(None);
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

    fn hide_preview(&self) {
        self.preview_clicked.set(false);
        // SAFETY: Dừng nhịp theo dõi của cửa sổ này.
        unsafe {
            let _ = KillTimer(Some(self.hwnd.get()), TIMER_PREVIEW);
        }
        if let Some(preview) = self.preview.borrow().as_ref() {
            preview.hide();
        }
    }

    fn window_count(&self, target: HitTarget) -> usize {
        let HitTarget::App(i) = target else {
            return 0;
        };
        self.view.borrow().apps.get(i).map_or(0, |g| g.windows.len())
    }

    fn preview_open(&self) -> bool {
        self.preview.borrow().as_ref().is_some_and(PreviewWindow::is_visible)
    }

    /// Bảng ảnh đang mở là của nút `target`.
    fn preview_shows(&self, target: HitTarget) -> bool {
        let HitTarget::App(i) = target else {
            return false;
        };
        let main = self.view.borrow().apps.get(i).map(|g| g.main().hwnd);
        main.is_some_and(|h| self.preview.borrow().as_ref().is_some_and(|p| p.shows(h)))
    }

    /// Mở (hoặc chuyển) bảng ảnh sang các cửa sổ của nút `target`.
    fn show_preview(&self, target: HitTarget) -> bool {
        let HitTarget::App(i) = target else {
            return false;
        };
        let view = self.view.borrow();
        let (Some(group), Some(rect)) = (view.apps.get(i), target_rect(&self.layout.borrow(), target)) else {
            return false;
        };
        let p = self.placement.get();
        let scale = valid_scale(p.scale);
        let bar_rect = self.phys_rect.get();
        let (anchor_y, above) = match view.config.edge {
            Edge::Top => (bar_rect.1 + bar_rect.3, false),
            Edge::Bottom => (bar_rect.1, true),
        };
        let place = PreviewPlace {
            center_x: bar_rect.0 + ((rect.x + rect.w * 0.5) * scale).round() as i32,
            anchor_y,
            above,
            mon: (p.mon_x, p.mon_y, p.mon_w, p.mon_h),
            style: StartStyle {
                palette: view.palette,
                radius: view.config.radius * 2.0,
                show_border: view.config.show_border,
                glass_on: self.glass_applied.get(),
                blur_sigma: view.config.glass_blur * scale,
                scale,
                smooth_motion: view.config.smooth_motion,
            },
        };
        let shown = self.preview.borrow().as_ref().is_some_and(|w| {
            w.show(preview_items(group, &view.apps, &view.snaps), place)
        });
        if shown {
            self.preview_away.set(0);
            // SAFETY: Theo dõi con trỏ trong lúc bảng mở; dừng trong `hide_preview`.
            unsafe {
                let _ = SetTimer(Some(self.hwnd.get()), TIMER_PREVIEW, PREVIEW_CHECK_MS, None);
            }
        }
        shown
    }

    fn refresh_preview(&self) {
        let preview = self.preview.borrow();
        let Some(preview) = preview.as_ref().filter(|p| p.is_visible()) else {
            return;
        };
        let view = self.view.borrow();
        let group = view.apps.iter().find(|g| g.windows.iter().any(|w| preview.shows(w.hwnd)));
        let mut at = POINT::default();
        // SAFETY: `at` nằm trên stack.
        let held = unsafe { GetCursorPos(&mut at) }.is_ok() && preview.holds(at);
        let items = group.map(|g| preview_items(g, &view.apps, &view.snaps)).unwrap_or_default();
        if preview.refresh(items) && held {
            self.preview_rest.set(Some(at));
        }
    }

    /// Đóng bảng ảnh khi con trỏ đã rời cả bảng lẫn nút của nó một lúc.
    fn check_preview(&self) {
        let mut at = POINT::default();
        // SAFETY: `at` nằm trên stack.
        let known = unsafe { GetCursorPos(&mut at) }.is_ok();
        let r = self.phys_rect.get();
        let on_bar = (r.0..r.0 + r.2).contains(&at.x) && (r.1..r.1 + r.3).contains(&at.y);
        let on_owner = on_bar && self.preview_shows(self.hit(at.x - r.0, at.y - r.1));
        let inside = self.preview.borrow().as_ref().is_some_and(|p| p.holds(at));
        let resting = self.preview_rest.get() == Some(at);
        if !resting {
            self.preview_rest.set(None);
        }
        let away = if known && (on_owner || resting || (inside && !on_bar)) { 0 } else { self.preview_away.get() + 1 };
        self.preview_away.set(away);
        if away >= PREVIEW_AWAY || !self.preview_open() {
            self.hide_preview();
        }
    }

    fn show_tip_if_pending(&self) {
        let Some(target) = self.tip_target.get() else {
            return;
        };
        if matches!(target, HitTarget::App(_)) {
            // Chia màn hình bằng phím không báo sự kiện nào: đọc lại danh sách ngay trước khi hiện.
            self.dispatch(BarEvent::PreviewOpening);
        }
        if self.show_preview(target) {
            self.preview_clicked.set(false);
            return;
        }
        // Tên của nút khác không được đè lên bảng ảnh sắp đóng.
        self.hide_preview();
        let view = self.view.borrow();
        let layout = self.layout.borrow();
        let (Some(label), Some(rect)) = (tip_text(&view, target), target_rect(&layout, target)) else {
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
                &label,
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

    /// Bóng đổ theo đúng nét chữ và biểu tượng, để chúng đọc được trên hình nền sáng khi thanh không có nền.
    fn sync_halo(&self, blur_px: f32) {
        if (self.halo.replace(blur_px) - blur_px).abs() < 0.01 {
            return;
        }
        let shadow = (blur_px > 0.0).then(|| self.make_halo(blur_px)).and_then(Result::ok);
        let _ = self.content_visual.SetShadow(shadow.as_ref());
    }

    fn make_halo(&self, blur_px: f32) -> windows::core::Result<CompositionShadow> {
        let shadow = self.compositor.CreateDropShadow()?;
        shadow.SetMask(&self.brush)?;
        shadow.SetColor(windows::UI::Color { A: 255, R: 0, G: 0, B: 0 })?;
        shadow.SetOpacity(HALO_OPACITY)?;
        shadow.SetBlurRadius(blur_px)?;
        shadow.cast()
    }

    /// `blur_sigma` là `None` thì thanh trong suốt: cửa sổ vẫn bật kính mờ nhưng không vẽ lớp nào.
    fn sync_glass(&self, want_glass: bool, blur_sigma: Option<f32>) {
        let applied = want_glass && glass::set_window_backdrop(self.hwnd.get(), true);
        if applied && let Some(blur_sigma) = blur_sigma {
            let need_new = self
                .glass_brush
                .borrow()
                .as_ref()
                .is_none_or(|g| (g.sigma - blur_sigma).abs() > 0.25);
            if need_new
                && let Ok(gb) = GlassBrush::create(&self.compositor, blur_sigma)
            {
                for isl in &self.islands {
                    let _ = isl.visual.SetBrush(&gb.brush);
                }
                if let Some(old) = self.glass_brush.borrow_mut().replace(gb) {
                    old.close();
                }
            }
        } else {
            if !applied {
                let _ = glass::set_window_backdrop(self.hwnd.get(), false);
            }
            for isl in &self.islands {
                let _ = isl
                    .visual
                    .SetBrush(None::<&windows::UI::Composition::CompositionBrush>);
            }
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
        // `HWND_NOTOPMOST` vẫn đặt thanh trên mọi cửa sổ thường, kể cả cửa sổ đang phủ kín màn hình.
        let z = if want_topmost { HWND_TOPMOST } else { HWND_BOTTOM };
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

    /// Đưa vạch chỉ báo tới nút đang focus. `follow` là nút đang kéo: vạch bám sát thay vì bật lò xo.
    fn sync_indicator(&self, layout: &BarLayout, view: &BarView, follow: Option<(usize, RectF)>, scale: f32) {
        // Nhóm đang focus nằm trong phần tràn thì vạch chỉ báo đậu ở nút `+N`.
        let active = view
            .apps
            .iter()
            .enumerate()
            .find(|(_, g)| g.is_active())
            .and_then(|(i, g)| {
                let held = follow.filter(|&(at, _)| at == i).map(|(_, r)| r);
                let rect = held.or_else(|| layout.apps.get(i).copied()).or(layout.overflow)?;
                Some((g.main().hwnd, rect, held.is_some()))
            });
        let before = self.indicator_at.get();
        let Some((hwnd, rect, held)) = active else {
            if before.is_some() {
                motion::fade_to(&self.compositor, &self.indicator_visual, 0.0);
                self.indicator_at.set(None);
            }
            return;
        };
        let accent = view.palette.accent;
        let now = Indicator { hwnd, rect, scale, accent };
        if before == Some(now) {
            return;
        }
        if before.is_none_or(|b| b.accent != accent)
            && let Ok(b) = self.compositor.CreateColorBrushWithColor(UiColor {
                A: (accent.a * 255.0).round() as u8,
                R: accent.r,
                G: accent.g,
                B: accent.b,
            })
        {
            let _ = self.indicator_visual.SetBrush(&b);
        }
        let ind_w = (rect.w * 0.48).clamp(16.0, 28.0) * scale;
        let ind_h = (2.0 * scale).max(2.0);
        let ind_x = (rect.x + rect.w * 0.5) * scale - ind_w * 0.5;
        let ind_y = (rect.y + rect.h) * scale - ind_h - scale;

        if before.is_none() || held {
            spring::place_indicator(&self.indicator_visual, ind_x, ind_y, ind_w, ind_h);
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
        if before.is_none() {
            motion::fade_to(&self.compositor, &self.indicator_visual, 1.0);
        }
        self.indicator_at.set(Some(now));
    }

    fn apply_layout_and_paint(&self, move_window: bool) -> windows::core::Result<()> {
        let placement = self.placement.get();
        let view = self.view.borrow().clone();
        let scale = valid_scale(placement.scale);
        let (x, y, phys_w, phys_h, logical_w) = compute_rect(placement, &view.config);
        let rect = (x, y, phys_w, phys_h);
        let rect_changed = self.phys_rect.get() != rect;
        let size_changed = self.phys_size.get() != (phys_w, phys_h);

        self.sync_topmost(view.fullscreen);
        // Chế độ trong suốt không làm mờ phía sau thanh, chỉ các bảng mới cần kính mờ.
        let clear = view.glass_active && view.config.theme == ThemeMode::Clear;
        self.sync_glass(view.glass_active, (!clear).then_some(view.config.glass_blur * scale));
        self.sync_halo(if clear { HALO_BLUR * scale } else { 0.0 });

        if (move_window && rect_changed) || size_changed {
            let z = if view.fullscreen {
                HWND_BOTTOM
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
            self.phys_rect.set(rect);
            let sz = Vector2 {
                x: phys_w as f32,
                y: phys_h as f32,
            };
            self.root.SetSize(sz)?;
            self.content_visual.SetSize(sz)?;
        }

        if size_changed || self.surface.borrow().is_none() {
            let new_surface = self.painter.create_surface(phys_w, phys_h)?;
            self.brush.SetSurface(&new_surface)?;
            if let Some(old) = self.surface.borrow_mut().replace(new_surface) {
                let _ = old.Close();
            }
            self.phys_size.set((phys_w, phys_h));
        }

        if move_window || size_changed {
            // Đổi kích thước hay cấu hình thanh thì vào chỗ ngay, không trượt.
            *self.shown.borrow_mut() = None;
        }
        let layout = BarLayout::compute(view.spec(logical_w, x, scale));
        self.sync_region(&layout);
        *self.layout.borrow_mut() = layout;
        self.render()
    }

    /// Vùng cắt cửa sổ, để khe giữa các cụm click xuyên qua được. Đang trượt thì chừa đủ cả chỗ cũ lẫn mới.
    fn sync_region(&self, target: &BarLayout) {
        let view = self.view.borrow();
        let scale = valid_scale(self.placement.get().scale);
        let (phys_w, phys_h) = self.phys_size.get();
        let mut area = target.clone();
        if let Some(old) = self.shown.borrow().as_ref() {
            area.center_cluster = area.center_cluster.union(old.layout.center_cluster);
            area.right_cluster = area.right_cluster.union(old.layout.right_cluster);
        }
        let px = |v: f32| (v * scale).round() as i32;
        let key = (
            view.config.clustered,
            phys_w,
            phys_h,
            area.left_cluster.map_or(0, |r| px(r.w)),
            px(area.center_cluster.x),
            px(area.center_cluster.w),
            px(area.right_cluster.x),
        );
        if self.last_rgn_key.get() != Some(key) {
            apply_bar_region(self.hwnd.get(), &area, scale);
            self.last_rgn_key.set(Some(key));
        }
    }

    /// Bố cục đang thấy, khớp lại theo thứ tự nút hiện tại rồi tiến `dt` giây tới `target`.
    fn glide(&self, view: &BarView, target: &BarLayout, dt: f32) -> BarLayout {
        let shown = self.shown.borrow();
        let Some(old) = shown.as_ref() else {
            return target.clone();
        };
        let mut from = old.layout.clone();
        from.apps = (target.apps.iter().zip(&view.apps))
            .map(|(&to, g)| old.apps.iter().position(|&k| g.contains(k)).map_or(to, |i| old.layout.apps[i]))
            .collect();
        from.tray = (target.tray.iter().zip(&view.tray))
            .map(|(&to, t)| old.tray.iter().position(|&k| k == t.id).map_or(to, |i| old.layout.tray[i]))
            .collect();
        from.toward(target, motion::progress(dt, motion::TAU_MOVE))
    }

    /// Vẽ một khung hình, và hẹn khung kế tiếp nếu còn gì đang chuyển động.
    fn render(&self) -> windows::core::Result<()> {
        let view = self.view.borrow();
        let target = self.layout.borrow();
        let scale = valid_scale(self.placement.get().scale);
        let dt = self.lap.next();
        let mut layout = self.glide(&view, &target, dt);

        // Nút đang kéo được vẽ theo con trỏ; vùng bấm vẫn theo vị trí thật.
        let lifted = self.drag.get().filter(|d| d.moved).and_then(|d| {
            let i = view.apps.iter().position(|g| g.contains(d.hwnd)).filter(|&i| i < target.apps.len())?;
            layout.apps[i] = target.apps[i];
            Some((i, d))
        });
        let gliding = layout != *target;
        if let Some((i, d)) = lifted {
            let (first, last) = (target.apps[0].x, target.apps[target.apps.len() - 1].x);
            layout.apps[i].x = (d.x as f32 / scale - d.grab).clamp(first, last);
        }
        let hot = view.hover.filter(|_| lifted.is_none()).map(glow_key);
        let feeling = {
            let shown = self.shown.borrow();
            self.feel.step(&view, shown.as_ref().map(|s| &*s.apps), hot, dt)
        };

        self.sync_islands(&view, &layout, scale);
        self.sync_indicator(&target, &view, lifted.map(|(i, _)| (i, layout.apps[i])), scale);
        if let Some(surface) = self.surface.borrow().as_ref() {
            self.painter.repaint(surface, scale, |rt| {
                draw_bar(rt, &self.text, &view, &layout, lifted.map(|(i, _)| i), &self.feel, scale);
            })?;
        }
        *self.shown.borrow_mut() = Some(Shown {
            layout,
            apps: view.apps.iter().take(target.apps.len()).map(|g| g.main().hwnd).collect(),
            tray: view.tray.iter().map(|t| t.id).collect(),
        });
        self.lap.finish(self.hwnd.get(), gliding || feeling);
        if !gliding && lifted.is_none() {
            self.sync_region(&target);
        }
        Ok(())
    }

    /// Đặt 3 đảo kính mờ dưới các cụm.
    fn sync_islands(&self, view: &BarView, layout: &BarLayout, scale: f32) {
        let radius_px = view.config.radius * scale;
        let rects = if view.config.clustered {
            [layout.left_cluster, Some(layout.center_cluster), Some(layout.right_cluster)]
        } else {
            [Some(RectF { x: 0.0, y: 0.0, w: layout.width, h: layout.height }), None, None]
        };
        let glass_on = self.glass_applied.get();
        for (island, rect) in self.islands.iter().zip(rects) {
            island.set_rect(rect.filter(|_| glass_on), scale, radius_px);
        }
    }

    fn hit(&self, x_px: i32, y_px: i32) -> HitTarget {
        let scale = valid_scale(self.placement.get().scale);
        self.layout
            .borrow()
            .hit_test(x_px as f32 / scale, y_px as f32 / scale)
    }

    /// Nút dưới con trỏ lún xuống cho tới khi nhả chuột hoặc con trỏ rời đi.
    fn press(&self, x: i32, y: i32) {
        let target = self.hit(x, y);
        if target != HitTarget::Empty {
            self.feel.glow.press(glow_key(target));
            motion::request_frame(self.hwnd.get());
        }
    }

    fn release(&self) {
        if self.feel.glow.release() {
            motion::request_frame(self.hwnd.get());
        }
    }

    fn begin_drag(&self, x: i32, y: i32) {
        let HitTarget::App(i) = self.hit(x, y) else {
            return;
        };
        let scale = valid_scale(self.placement.get().scale);
        let left = self.layout.borrow().apps.get(i).map(|r| r.x);
        let hwnd = self.view.borrow().apps.get(i).map(|g| g.main().hwnd);
        if let (Some(left), Some(hwnd)) = (left, hwnd) {
            let grab = x as f32 / scale - left;
            self.drag.set(Some(Drag { hwnd, start_x: x, grab, x, moved: false }));
            // SAFETY: Giữ chuột để theo dõi tiếp khi con trỏ trượt ra ngoài thanh.
            unsafe { SetCapture(self.hwnd.get()) };
        }
    }

    /// Trả về `true` khi đang kéo nút, tức là không xử lý hover.
    fn drag_to(&self, x: i32) -> bool {
        let Some(mut d) = self.drag.get() else {
            return false;
        };
        let scale = valid_scale(self.placement.get().scale);
        d.moved |= (x - d.start_x).abs() as f32 >= DRAG_THRESHOLD * scale;
        d.x = x;
        self.drag.set(Some(d));
        if !d.moved {
            return false;
        }
        self.hide_tip();
        self.hide_preview();
        let nearest = {
            let layout = self.layout.borrow();
            let left = x as f32 / scale - d.grab;
            let gap = |r: &RectF| (r.x - left).abs();
            (0..layout.apps.len()).min_by(|&a, &b| gap(&layout.apps[a]).total_cmp(&gap(&layout.apps[b])))
        };
        let current = self.view.borrow().apps.iter().position(|g| g.contains(d.hwnd));
        if let Some(to) = nearest
            && current.is_some_and(|c| c != to)
        {
            self.dispatch(BarEvent::Reorder { hwnd: d.hwnd, to });
        }
        // Chuột báo về dày hơn màn hình quét: chỉ vẽ một lần cho mỗi khung hình.
        motion::request_frame(self.hwnd.get());
        true
    }

    /// Kết thúc nhấn giữ. Trả về `true` nếu đó là một lần kéo, không phải bấm.
    fn end_drag(&self) -> bool {
        let Some(d) = self.drag.take() else {
            return false;
        };
        // SAFETY: Nhả quyền giữ chuột đã xin trong `begin_drag`.
        unsafe {
            let _ = ReleaseCapture();
        }
        if d.moved {
            let _ = self.apply_layout_and_paint(false);
            self.dispatch(BarEvent::ReorderDone);
        }
        d.moved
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

/// Vùng cửa sổ chỉ gồm hình chữ nhật của từng cụm: vùng cắt của Windows không khử răng cưa, nên góc bo để
/// lớp vẽ tự làm.
fn apply_bar_region(hwnd: HWND, layout: &BarLayout, scale: f32) {
    // SAFETY: Tạo vùng gộp các cụm rồi chuyển quyền sở hữu cho Windows qua `SetWindowRgn`.
    unsafe {
        if !layout.clustered {
            let _ = SetWindowRgn(hwnd, None, false);
            return;
        }
        let make = |r: RectF| {
            CreateRectRgn(
                (r.x * scale).floor() as i32,
                (r.y * scale).floor() as i32,
                ((r.x + r.w) * scale).ceil() as i32,
                ((r.y + r.h) * scale).ceil() as i32,
            )
        };
        let combined = make(layout.center_cluster);
        if combined.is_invalid() {
            return;
        }
        for cluster in layout.left_cluster.into_iter().chain([layout.right_cluster]) {
            let part = make(cluster);
            if !part.is_invalid() {
                let _ = CombineRgn(Some(combined), Some(combined), Some(part), RGN_OR);
                let _ = DeleteObject(part.into());
            }
        }
        if SetWindowRgn(hwnd, Some(combined), false) == 0 {
            let _ = DeleteObject(combined.into());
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
    lifted: Option<usize>,
    feel: &Feel,
    scale: f32,
) {
    let h = layout.height;
    let glow = &feel.glow;
    let pal = view.palette;
    let rad = view.config.radius;
    let b = 1.0 / valid_scale(scale);

    let (Some(bg_b), Some(hov_b), Some(act_b), Some(acc_b), Some(txt_b), Some(mut_b), Some(dark_b)) = (
        solid(rt, pal.background),
        solid(rt, pal.hover),
        solid(rt, pal.active_bg),
        solid(rt, pal.accent),
        solid(rt, pal.text),
        solid(rt, pal.muted),
        solid(rt, Color::rgb(0x0E1116)),
    ) else {
        return;
    };

    // SAFETY: Mọi brush, rect và layout hợp lệ trong phiên `BeginDraw`.
    unsafe {
        let border_b = if view.config.show_border {
            solid(rt, pal.border)
        } else {
            None
        };
        let draw_island = |r: RectF| {
            rt.FillRoundedRectangle(&rrect(r.x, r.y, r.w, r.h, rad), &bg_b);
            if let Some(bb) = border_b.as_ref() {
                rt.DrawRoundedRectangle(&rrect(r.x + b * 0.5, r.y + b * 0.5, r.w - b, r.h - b, rad), bb, b, None);
            }
        };

        let hover = |r: RectF, level: f32| {
            if level > 0.0 {
                hov_b.SetOpacity(level);
                rt.FillRoundedRectangle(&rrect(r.x, r.y, r.w, r.h, rad), &hov_b);
            }
        };

        // Vẽ nội dung của nút `r` theo mức nhấn; biểu tượng (`icon`) còn nhấc nhẹ lên khi được trỏ tới.
        let feel_icon = |r: RectF, touch: Touch, size: f32, draw: &dyn Fn()| {
            let center = (r.x + r.w * 0.5, r.y + r.h * 0.5);
            placed(rt, center, (touch.scale(size), 0.0, touch.rise(b)), draw);
        };
        let feel_text = |r: RectF, touch: Touch, draw: &dyn Fn()| {
            placed(rt, (r.x + r.w * 0.5, r.y + r.h * 0.5), (touch.scale(r.w), 0.0, 0.0), draw);
        };

        // 1. Nền 3 đảo nổi (hoặc thanh liền) — giữ đúng theme Translucent #0e1116, bo góc 4 px, mặc định không viền.
        if layout.clustered {
            if let Some(c) = layout.left_cluster {
                draw_island(c);
            }
            draw_island(layout.center_cluster);
            draw_island(layout.right_cluster);
        } else {
            draw_island(RectF {
                x: 0.0,
                y: 0.0,
                w: layout.width,
                h,
            });
        }

        // 2. Nút Start (icon vector 4 ô vuông accent).
        hover(layout.start, glow.of(HitTarget::Start));
        let (cx, cy) = (layout.start.x + layout.start.w * 0.5, layout.start.y + layout.start.h * 0.5);
        feel_icon(layout.start, glow.touch(HitTarget::Start), 20.0, &|| icons::draw_start(rt, cx, cy, 20.0, &acc_b));

        // Nút Tìm kiếm và Thông báo.
        for (rect, target, icon, fmt) in [
            (layout.search, HitTarget::Search, glyph::SEARCH, &text.icon_dock_fmt),
            (layout.notifications, HitTarget::Notifications, glyph::NOTIFICATIONS, &text.icon_fmt),
        ] {
            // Ô Search gốc đang mở tự vẽ kính lúp của nó trong khoảng trống này.
            if let Some(r) = rect.filter(|r| r.w <= 60.0) {
                hover(r, glow.of(target));
                let turn = if target == HitTarget::Notifications { feel.ring().0 } else { 0.0 };
                feel_icon(r, glow.touch(target), 20.0, &|| {
                    // Chuông treo ở đỉnh nên rung quanh đó.
                    placed(rt, (r.x + r.w * 0.5, r.y + r.h * 0.5 - 8.0), (1.0, turn, 0.0), || {
                        text.draw(rt, icon, fmt, (r.x, r.y, r.w, r.h), &txt_b);
                    });
                });
            }
        }

        // Số thông báo chưa xem, ở góc trên bên phải của chuông.
        if let Some(r) = layout.notifications.filter(|_| view.unread > 0) {
            let label = if view.unread > 9 { "9+".to_string() } else { view.unread.to_string() };
            let (w, h) = (if view.unread > 9 { 17.0 } else { 13.0 }, 13.0);
            let (x, y) = (r.x + r.w * 0.5 + 1.0, r.y + r.h * 0.5 - 14.0);
            let touch = glow.touch(HitTarget::Notifications);
            placed(rt, (x + w * 0.5, y + h * 0.5), (feel.ring().1 * touch.scale(20.0), 0.0, touch.rise(b)), || {
                rt.FillRoundedRectangle(&rrect(x, y, w, h, h * 0.5), &acc_b);
                text.draw(rt, &label, &text.badge_fmt, (x, y, w, h), &dark_b);
            });
        }

        // 3. Chip CPU / RAM live (bấm mở Task Manager).
        if let Some(sr) = layout.sys_chip {
            hover(sr, glow.of(HitTarget::SysChip));
            let stat = |x: f32, name: &str, pct: u8| {
                let cells = [(name, x, 26.0, &mut_b), (&*format!("{pct}%"), x + 27.0, 32.0, &txt_b)];
                for (label, cx, cw, fg) in cells {
                    if let Ok(tl) = text.layout(label, &text.status_fmt, cw, sr.h, true) {
                        let at = Vector2 { x: cx, y: sr.y };
                        rt.DrawTextLayout(at, &tl, fg, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
                    }
                }
            };
            feel_text(sr, glow.touch(HitTarget::SysChip), &|| {
                stat(sr.x + 8.0, "CPU", view.metrics.cpu_pct);
                stat(sr.x + 70.0, "RAM", view.metrics.ram_pct);
            });
        }

        // Pin thiết bị không dây: xanh khi đang sạc, đỏ khi yếu, mờ khi thiết bị ngủ.
        if !layout.gadgets.is_empty()
            && let (Some(green), Some(red)) = (solid(rt, Color::rgb(0x6CCB5F)), solid(rt, Color::rgb(0xFF7B72)))
        {
            for (i, (r, dev)) in layout.gadgets.iter().zip(&view.gadgets).enumerate() {
                hover(*r, glow.of(HitTarget::Gadget(i)));
                let fg = match dev {
                    d if d.charging => &green,
                    d if d.low => &red,
                    d if !d.live => &mut_b,
                    _ => &txt_b,
                };
                feel_text(*r, glow.touch(HitTarget::Gadget(i)), &|| {
                    text.draw(rt, glyph::gadget(dev.kind), &text.icon_fmt, (r.x + 4.0, r.y, 18.0, r.h), &mut_b);
                    let label = format!("{}%", dev.percent);
                    text.draw(rt, &label, &text.status_fmt, (r.x + 24.0, r.y, r.w - 25.0, r.h), fg);
                });
            }
        }

        // 4. Dock ứng dụng đang mở: icon kèm tên khi đủ chỗ, số cửa sổ khi nhóm có nhiều hơn một.
        let mut slots: Vec<_> = layout.apps.iter().zip(&view.apps).enumerate().collect();
        // Nút đang kéo nằm trên các nút khác.
        slots.sort_by_key(|&(i, _)| Some(i) == lifted);
        for (i, (r, group)) in slots {
            let app = group.main();
            let active = group.is_active();
            let level = if lifted == Some(i) { 1.0 } else { glow.of(HitTarget::App(i)) };
            let lit = feel.active(group);
            if lit > 0.0 {
                act_b.SetOpacity(lit);
                rt.FillRoundedRectangle(&rrect(r.x, r.y, r.w, r.h, rad), &act_b);
                act_b.SetOpacity(1.0);
            }
            hover(*r, level * (1.0 - lit));
            let labeled = r.w >= APP_SLOT_LABEL_MIN;
            let icon_sz = APP_ICON;
            let ix = if labeled { r.x + 9.0 } else { r.x + (r.w - icon_sz) * 0.5 };
            let iy = r.y + (r.h - icon_sz) * 0.5;
            let touch = glow.touch(HitTarget::App(i));
            let center = (ix + icon_sz * 0.5, iy + icon_sz * 0.5);
            placed(rt, center, (touch.scale(icon_sz) * feel.pop(group), 0.0, touch.rise(b)), || match &app.icon {
                Some(pic) => draw_pic(rt, pic, ix, iy, icon_sz, icon_sz, 1.0),
                None => icons::draw_app_fallback(rt, center.0, center.1, icon_sz - 3.0, &mut_b),
            });

            let count = group.windows.len();
            let badge_h = if labeled { 16.0 } else { 13.0 };
            let badge_w = if count > 9 { badge_h + 5.0 } else { badge_h };
            if count > 1 {
                let (bx, by, fill, fg) = if labeled {
                    (r.x + r.w - badge_w - 7.0, r.y + (r.h - badge_h) * 0.5, &act_b, &txt_b)
                } else {
                    (r.x + r.w - badge_w - 1.0, r.y, &acc_b, &dark_b)
                };
                rt.FillRoundedRectangle(&rrect(bx, by, badge_w, badge_h, rad.min(badge_h * 0.5)), fill);
                if let Ok(tl) = text.layout(&count.to_string(), &text.small_fmt, badge_w, badge_h, true) {
                    let at = Vector2 { x: bx, y: by };
                    rt.DrawTextLayout(at, &tl, fg, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
                }
            }

            if labeled {
                let tx = ix + icon_sz + 8.0;
                let end = r.x + r.w - if count > 1 { badge_w + 13.0 } else { 9.0 };
                let fg = if active || level > 0.5 { &txt_b } else { &mut_b };
                if let Ok(tl) = text.layout(&app.title, &text.app_fmt, (end - tx).max(8.0), r.h, false) {
                    let at = Vector2 { x: tx, y: r.y - 0.5 };
                    rt.DrawTextLayout(at, &tl, fg, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
                }
            }
        }

        // Nút `+N` gom các ứng dụng không đủ chỗ hiển thị.
        if let Some(r) = layout.overflow {
            let hidden = view.apps.len() - layout.apps.len();
            hover(r, glow.of(HitTarget::Overflow(0)));
            feel_text(r, glow.touch(HitTarget::Overflow(0)), &|| {
                if let Ok(tl) = text.layout(&format!("+{hidden}"), &text.clock_fmt, r.w, r.h, true) {
                    let at = Vector2 { x: r.x, y: r.y };
                    rt.DrawTextLayout(at, &tl, &txt_b, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
                }
            });
        }

        // Khay hệ thống: mũi tên mở bảng còn lại và icon của ứng dụng chạy nền.
        if let Some(r) = layout.tray_more {
            hover(r, if view.tray_open { 1.0 } else { glow.of(HitTarget::TrayMore) });
            let turn = feel.arrow.get().x;
            // Lật xong thì dùng đúng ký hiệu mũi tên xuống để khỏi lệch nửa điểm ảnh.
            let (arrow, turn) = if turn == 1.0 { (glyph::CHEVRON_DOWN, 0.0) } else { (glyph::CHEVRON_UP, turn) };
            let center = (r.x + r.w * 0.5, r.y + r.h * 0.5);
            placed(rt, center, (glow.touch(HitTarget::TrayMore).scale(16.0), turn, 0.0), || {
                text.draw(rt, arrow, &text.icon_small_fmt, (r.x, r.y, r.w, r.h), &txt_b);
            });
        }
        for (i, (r, item)) in layout.tray.iter().zip(&view.tray).enumerate().filter(|(_, (r, _))| r.w > 0.0) {
            hover(*r, glow.of(HitTarget::Tray(i)));
            if let Some(pic) = &item.icon {
                let (x, y) = (r.x + (r.w - TRAY_ICON) * 0.5, r.y + (r.h - TRAY_ICON) * 0.5);
                let touch = glow.touch(HitTarget::Tray(i));
                feel_icon(*r, touch, TRAY_ICON, &|| draw_pic(rt, pic, x, y, TRAY_ICON, TRAY_ICON, 1.0));
            }
        }

        // 5. Mạng + Âm lượng + Pin là một nút, mở bảng điều khiển nhanh (lăn chuột chỉnh âm lượng).
        let quick = layout.quick();
        hover(quick, glow.of(HitTarget::Net));
        let cell = |r: RectF| (r.x, r.y, r.w, r.h);
        feel_text(quick, glow.touch(HitTarget::Net), &|| {
            text.draw(rt, glyph::network(view.status.net), &text.icon_fmt, cell(layout.net), &txt_b);
            text.draw(rt, glyph::volume(view.status.audio), &text.icon_fmt, cell(layout.audio), &txt_b);
            if let (Some(br), Some(bat)) = (layout.battery, view.status.battery) {
                let accent = d2d_color(pal.accent);
                icons::draw_battery(rt, br.x + 11.0, br.y + br.h * 0.5, 14.5, bat, accent, &txt_b);
                let label = format!("{}%", bat.percent);
                text.draw(rt, &label, &text.status_fmt, (br.x + 22.0, br.y, br.w - 22.0, br.h), &txt_b);
            }
        });

        // 6. Đồng hồ hai dòng, bấm mở lịch.
        let clock = layout.clock;
        hover(clock, glow.of(HitTarget::Clock));
        let mid = clock.y + clock.h * 0.5;
        feel_text(clock, glow.touch(HitTarget::Clock), &|| {
            text.draw(rt, &view.time, &text.clock_fmt, (clock.x, mid - 15.0, clock.w, 16.0), &txt_b);
            text.draw(rt, &view.date, &text.small_fmt, (clock.x, mid, clock.w, 14.0), &mut_b);
        });

        // 7. Dải "Hiện desktop" ở mép phải.
        hover(layout.show_desktop, glow.of(HitTarget::ShowDesktop));
    }
}

/// Nút dùng chung một nền hover: cụm mạng/âm lượng/pin là một, nút `+N` không phân biệt vị trí.
fn glow_key(target: HitTarget) -> HitTarget {
    match target {
        HitTarget::Net | HitTarget::Audio | HitTarget::Battery => HitTarget::Net,
        HitTarget::Overflow(_) => HitTarget::Overflow(0),
        other => other,
    }
}

fn target_rect(layout: &BarLayout, target: HitTarget) -> Option<RectF> {
    match target {
        HitTarget::Start => Some(layout.start),
        HitTarget::Search => layout.search,
        HitTarget::Notifications => layout.notifications,
        HitTarget::SysChip => layout.sys_chip,
        HitTarget::Gadget(i) => layout.gadgets.get(i).copied(),
        HitTarget::App(i) => layout.apps.get(i).copied(),
        HitTarget::Overflow(_) => layout.overflow,
        HitTarget::Tray(i) => layout.tray.get(i).copied(),
        HitTarget::TrayMore => layout.tray_more,
        HitTarget::Net => Some(layout.net),
        HitTarget::Audio => Some(layout.audio),
        HitTarget::Battery => layout.battery,
        HitTarget::Clock => Some(layout.clock),
        HitTarget::ShowDesktop => Some(layout.show_desktop),
        HitTarget::Empty => None,
    }
}

fn tip_text(view: &BarView, target: HitTarget) -> Option<String> {
    let m = view.metrics;
    Some(match target {
        HitTarget::App(i) => {
            let group = view.apps.get(i)?;
            let title = &group.main().title;
            match group.windows.len() {
                1 => title.clone(),
                n => format!("{n} cửa sổ · {title}"),
            }
        }
        HitTarget::Overflow(first) => format!("{} ứng dụng khác", view.apps.len().checked_sub(first)?),
        HitTarget::Start => "Start".into(),
        HitTarget::Search => "Tìm kiếm".into(),
        HitTarget::Notifications => "Thông báo".into(),
        HitTarget::SysChip => format!(
            "CPU {}% · RAM {:.1}/{:.1} GB · Mở Task Manager",
            m.cpu_pct, m.ram_used_gb, m.ram_total_gb
        ),
        HitTarget::Gadget(i) => view.gadgets.get(i)?.describe(),
        HitTarget::Tray(i) => view.tray.get(i)?.label(),
        HitTarget::TrayMore if view.tray_open => return None,
        HitTarget::TrayMore => "Hiện các icon ẩn".into(),
        HitTarget::Net => match view.status.net {
            NetKind::Wifi => "Wi-Fi đã kết nối".into(),
            NetKind::Ethernet => "Mạng dây đã kết nối".into(),
            NetKind::Offline => "Không có mạng".into(),
        },
        HitTarget::Audio => {
            let audio = view.status.audio;
            let level = if audio.muted { "đang tắt".into() } else { format!("{}%", audio.level) };
            format!("Âm lượng {level} · Lăn để chỉnh, bấm giữa để tắt/mở")
        }
        HitTarget::Battery => {
            let bat = view.status.battery?;
            let note = match bat {
                b if b.charging => " · Đang sạc",
                b if b.plugged => " · Đang cắm điện",
                _ => "",
            };
            format!("Pin {}%{note}", bat.percent)
        }
        HitTarget::Clock => view.now.format_full_date(),
        HitTarget::ShowDesktop => "Hiện desktop".into(),
        HitTarget::Empty => return None,
    })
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
        WM_APP_FRAME => {
            let _ = state.render();
            LRESULT(0)
        }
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
        WM_TIMER if wparam.0 == TIMER_PREVIEW => {
            state.check_preview();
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
            if wparam.0 & MK_LBUTTON == 0 {
                state.release();
                state.end_drag();
            } else if state.drag_to(x) {
                state.release();
                return LRESULT(0);
            }
            let hit = state.hit(x, y);
            let menu_open = state.menu.borrow().as_ref().is_some_and(PopupMenu::is_visible);
            if state.tip_muted.get() != Some(hit) {
                state.tip_muted.set(None);
            }
            let quiet = menu_open || state.tip_muted.get().is_some();
            let previewing = state.preview_open();
            let own = previewing && state.preview_shows(hit);
            let want_tip = (hit != HitTarget::Empty && !quiet && !own).then_some(hit);
            if want_tip != state.tip_target.get() {
                state.hide_tip();
                if want_tip.is_some() {
                    state.tip_target.set(want_tip);
                    // SAFETY: Hẹn tooltip sau 420 ms đứng yên trên một nút.
                    unsafe {
                        let delay = if previewing { PREVIEW_SWITCH_MS } else { TOOLTIP_DELAY_MS };
                        let _ = SetTimer(Some(hwnd), TIMER_TOOLTIP, delay, None);
                    }
                }
            }
            state.dispatch(BarEvent::Hover(Some(hit)));
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            state.tracking_mouse.set(false);
            state.release();
            state.tip_muted.set(None);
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
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            state.press(x, y);
            state.begin_drag(x, y);
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            state.release();
            state.end_drag();
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            state.hide_tip();
            state.release();
            if state.end_drag() {
                return LRESULT(0);
            }
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let target = state.hit(x, y);
            state.tip_muted.set(Some(target));
            state.close_menu();
            // Nút của chính bảng ảnh có nhiều cửa sổ thì để `toggle_preview` quyết định.
            if !(state.preview_shows(target) && state.window_count(target) > 1) {
                state.hide_preview();
            }
            state.dispatch(BarEvent::Click(target));
            state.menu_owner_settled();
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
            let target = state.hit(x, y);
            state.tip_muted.set(Some(target));
            state.hide_preview();
            state.dispatch(BarEvent::RightClick {
                target,
                screen_x: bar_r.0 + x,
            });
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            // Bàn di chuột gửi nhiều bước nhỏ nên cộng dồn cho đủ một nấc.
            let sum = state.wheel.get() + ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let steps = sum / 120;
            state.wheel.set(sum % 120);
            if steps != 0 {
                state.dispatch(BarEvent::WheelAudio(steps));
            }
            LRESULT(0)
        }
        // Tắt máy, đăng xuất: Windows sẽ dừng tiến trình ngay sau đây mà không đóng cửa sổ.
        WM_ENDSESSION if wparam.0 != 0 => {
            // Trình cài đặt cũng dùng tin này để đóng ứng dụng, lúc đó phiên làm việc vẫn tiếp tục.
            let app_only = lparam.0 as u32 & ENDSESSION_CLOSEAPP != 0;
            state.dispatch(if app_only { BarEvent::Closing } else { BarEvent::SessionEnding });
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
