//! Điểm khởi chạy đầy đủ (Mốc 1 → Mốc 6):
//! - Thanh nổi toàn chiều ngang, bo góc 4 px, không viền, theme Translucent (`HostBackdropBrush`).
//! - AppBar chừa vùng làm việc, liệt kê app thật + icon thật theo sự kiện, chỉ báo lò xo GPU.
//! - Status area (Mạng, Âm lượng ±2% bằng con lăn, Pin, Ngày & Đồng hồ `tnum`), Tooltip, Menu chuột phải.
//! - Ẩn taskbar Windows an toàn kèm `guard.state`, tiến trình canh chừng `--guard <pid>` và lệnh `--restore`.
//! - Cấu hình nóng `%APPDATA%\TaskbarUI\config.toml`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use taskbar_core::data::{MenuAction, QuickStatus, RadioKind, RadioStatus, TrayMouse};
use taskbar_core::layout::{APP_ICON, DETAIL_ICON, HitTarget, TRAY_ICON};
use taskbar_core::pages::PageData;
use taskbar_core::start::{StartAction, StartApp};
use taskbar_core::state::{Action, AppState, Update};
use taskbar_platform::appbar::{AppBar, Band};
use taskbar_platform::apps::{self, AppWatcher};
use taskbar_platform::display::MonitorRect;
use taskbar_platform::hotkeys::{self, Hotkeys};
use taskbar_platform::icons::IconCache;
use taskbar_platform::pages::PageWorker;
use taskbar_platform::tray::{self, TrayHost};
use taskbar_platform::taskbar::{self, TaskbarHider};
use taskbar_platform::{autostart, clock, config_file, quick, start_apps, status, sysinfo, wallpaper};
use taskbar_ui::{BarEvent, BarView, BarWindow, ControlAction, Panel, Placement};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

const WM_APP_START_APPS_READY: u32 = WM_APP + 6;
const WM_APP_QUICK_READY: u32 = WM_APP + 7;
const WM_APP_RESYNC: u32 = WM_APP + 8;
const WM_APP_PAGE_READY: u32 = WM_APP + 11;

/// Windows nhả chỗ của taskbar gốc chậm hơn lúc thanh khởi động, nên xin lại vị trí sau đó để
/// thanh không bị đẩy lên một nấc.
fn resync_after_startup(notify: isize) {
    std::thread::spawn(move || {
        for wait_ms in [800, 2200] {
            std::thread::sleep(std::time::Duration::from_millis(wait_ms));
            // SAFETY: `PostMessageW` an toàn từ luồng khác; cửa sổ đã đóng thì Windows bỏ qua.
            unsafe {
                let hwnd = windows::Win32::Foundation::HWND(notify as *mut _);
                let _ = PostMessageW(Some(hwnd), WM_APP_RESYNC, WPARAM(0), LPARAM(0));
            }
        }
    });
}

type QuickSlot = Arc<Mutex<Option<QuickStatus>>>;
/// Trả lời của các trang con chờ luồng UI nhận.
type PageSlot = Arc<Mutex<Vec<PageData>>>;

/// Việc với bộ thu phát cần làm trước khi đọc lại trạng thái.
enum RadioTask {
    Set(RadioKind, bool),
    Airplane(bool),
}

fn start_page_worker(slot: &PageSlot, notify: isize) -> PageWorker {
    let slot = Arc::clone(slot);
    PageWorker::start(move |data| {
        if let Ok(mut list) = slot.lock() {
            list.push(data);
        }
        // SAFETY: `PostMessageW` an toàn từ luồng khác; cửa sổ đã đóng thì Windows bỏ qua.
        unsafe {
            let hwnd = windows::Win32::Foundation::HWND(notify as *mut _);
            let _ = PostMessageW(Some(hwnd), WM_APP_PAGE_READY, WPARAM(0), LPARAM(0));
        }
    })
}

/// Số điểm ảnh trên màn hình chính của icon cỡ `dip`.
fn icon_px(dip: f32) -> u32 {
    (dip * taskbar_platform::display::primary_monitor().scale).round() as u32
}

type AppsSlot = Arc<Mutex<Option<Vec<StartApp>>>>;

/// Quét ứng dụng cho Start Menu ở luồng nền rồi báo về luồng UI.
fn scan_start_apps(slot: &AppsSlot, notify: isize, all: bool) {
    let slot = Arc::clone(slot);
    std::thread::spawn(move || {
        start_apps::scan_start_apps(all, (icon_px(APP_ICON), icon_px(DETAIL_ICON)), |list| {
            if let Ok(mut g) = slot.lock() {
                *g = Some(list);
            }
            // SAFETY: `PostMessageW` an toàn từ luồng khác; cửa sổ đã đóng thì Windows bỏ qua.
            unsafe {
                let hwnd = windows::Win32::Foundation::HWND(notify as *mut _);
                let _ = PostMessageW(Some(hwnd), WM_APP_START_APPS_READY, WPARAM(0), LPARAM(0));
            }
        });
    });
}

/// Đọc Wi-Fi/Bluetooth/độ sáng ở luồng nền (làm `task` trước nếu có) rồi báo về luồng UI.
fn refresh_quick(slot: &QuickSlot, notify: isize, task: Option<RadioTask>) {
    let slot = Arc::clone(slot);
    std::thread::spawn(move || {
        match task {
            Some(RadioTask::Set(kind, on)) => quick::set_radio(kind, on),
            Some(RadioTask::Airplane(on)) => {
                quick::set_airplane(on);
            }
            None => {}
        }
        let snap = quick::snapshot();
        if let Ok(mut g) = slot.lock() {
            *g = Some(snap);
        }
        // SAFETY: `PostMessageW` an toàn từ luồng khác; cửa sổ đã đóng thì Windows bỏ qua.
        unsafe {
            let hwnd = windows::Win32::Foundation::HWND(notify as *mut _);
            let _ = PostMessageW(Some(hwnd), WM_APP_QUICK_READY, WPARAM(0), LPARAM(0));
        }
    });
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--guard") {
        let pid = args.get(pos + 1).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
        std::process::exit(taskbar::run_guard(pid));
    }
    if args.iter().any(|a| a == "--restore") {
        taskbar::restore_now();
        return;
    }

    // Mở lần hai (hoặc mở tay khi đã khởi động cùng Windows) thì để thanh đang chạy tiếp tục.
    if !autostart::claim_single_instance() {
        return;
    }
    if let Err(err) = start() {
        taskbar::restore_now();
        eprintln!("TaskbarUI lỗi khởi chạy: {err}");
        std::process::exit(1);
    }
}

fn to_placement(m: MonitorRect, band: Option<Band>) -> Placement {
    Placement {
        mon_x: m.x,
        mon_y: m.y,
        mon_w: m.w,
        mon_h: m.h,
        scale: m.scale,
        band: band.map(|b| (b.top, b.bottom)),
    }
}

fn to_view(st: &AppState) -> BarView {
    BarView {
        config: st.config.clone(),
        palette: st.palette,
        glass_active: st.glass_active,
        fullscreen: st.fullscreen,
        now: st.now,
        time: st.time_text.clone(),
        date: st.date_text.clone(),
        apps: st.apps.clone(),
        status: st.status,
        metrics: st.metrics,
        quick: st.quick,
        tray: st.tray_icons(true),
        tray_rest: st.tray_icons(false),
        tray_open: st.tray_open,
        hover: st.hover,
    }
}

fn start() -> windows::core::Result<()> {
    taskbar_platform::display::enable_dpi_aware();
    let monitor = taskbar_platform::display::primary_monitor();
    let now = clock::now();
    let config = config_file::load_or_create();
    let glass_ok = taskbar_ui::glass::is_supported();
    let first_delay = now.ms_until_next_tick(config.show_seconds);

    let state = Rc::new(RefCell::new(AppState::new(config, now, glass_ok)));
    state.borrow_mut().arranger.restore(config_file::load_dock_order());
    let sys_mon = Rc::new(RefCell::new(sysinfo::SysMonitor::default()));
    let icons = Rc::new(RefCell::new(IconCache::default()));
    let window_slot: Rc<RefCell<Option<Rc<BarWindow>>>> = Rc::new(RefCell::new(None));
    let appbar_slot: Rc<RefCell<Option<Rc<RefCell<AppBar>>>>> = Rc::new(RefCell::new(None));
    let hider_slot: Rc<RefCell<Option<Rc<RefCell<TaskbarHider>>>>> = Rc::new(RefCell::new(None));
    let hotkeys_slot: Rc<RefCell<Option<Rc<Hotkeys>>>> = Rc::new(RefCell::new(None));
    let own_hwnd = Rc::new(Cell::new(0isize));
    let current_placement = Rc::new(Cell::new(to_placement(monitor, None)));
    let syncing = Rc::new(Cell::new(false));

    let repaint_bar = {
        let state = Rc::clone(&state);
        let window_slot = Rc::clone(&window_slot);
        let current_placement = Rc::clone(&current_placement);
        Rc::new(move || {
            if let Some(win) = window_slot.borrow().as_ref() {
                let view = to_view(&state.borrow());
                let _ = win.update(current_placement.get(), view);
            }
        })
    };

    let sync_appbar = {
        let state = Rc::clone(&state);
        let window_slot = Rc::clone(&window_slot);
        let appbar_slot = Rc::clone(&appbar_slot);
        let current_placement = Rc::clone(&current_placement);
        let syncing = Rc::clone(&syncing);
        Rc::new(move |reregister: bool| {
            if syncing.replace(true) {
                return;
            }
            let monitor = taskbar_platform::display::primary_monitor();
            let (edge, reserve_space, reserved_px) = {
                let cfg = &state.borrow().config;
                (cfg.edge, cfg.reserve_space, cfg.reserved_height_px(monitor.scale))
            };
            let band = if reserve_space {
                appbar_slot.borrow().as_ref().and_then(|ab| {
                    let mut ab = ab.borrow_mut();
                    if reregister {
                        ab.reregister(monitor, edge, reserved_px)
                    } else {
                        ab.reserve(monitor, edge, reserved_px)
                    }
                })
            } else {
                if let Some(ab) = appbar_slot.borrow().as_ref() {
                    ab.borrow_mut().release();
                }
                None
            };
            let next = to_placement(monitor, band);
            if current_placement.get() != next {
                current_placement.set(next);
                if let Some(win) = window_slot.borrow().as_ref() {
                    let view = to_view(&state.borrow());
                    let _ = win.update(next, view);
                }
            }
            syncing.set(false);
        })
    };

    let refresh_apps = {
        let state = Rc::clone(&state);
        let icons = Rc::clone(&icons);
        let own_hwnd = Rc::clone(&own_hwnd);
        let repaint_bar = Rc::clone(&repaint_bar);
        Rc::new(move || {
            let own = [own_hwnd.get()];
            icons.borrow_mut().set_size(icon_px(APP_ICON));
            let list = apps::enumerate(&mut icons.borrow_mut(), &own);
            let mon = taskbar_platform::display::primary_monitor();
            let fs = apps::is_foreground_fullscreen(mon, &own);
            let glass_ok = taskbar_ui::glass::is_supported();
            let mut need_repaint = false;
            {
                let mut st = state.borrow_mut();
                need_repaint |= st.on(Action::SetApps(list), glass_ok).repaint;
                need_repaint |= st.on(Action::SetFullscreen(fs), glass_ok).repaint;
            }
            if need_repaint {
                repaint_bar();
            }
        })
    };

    // Taskbar Windows luôn bị ẩn nên khay hệ thống của nó phải hiện lại ở đây.
    let tray_slot: Rc<RefCell<Option<TrayHost>>> = Rc::new(RefCell::new(None));
    let sync_tray = {
        let state = Rc::clone(&state);
        let tray_slot = Rc::clone(&tray_slot);
        let own_hwnd = Rc::clone(&own_hwnd);
        Rc::new(move || {
            let want = state.borrow().config.show_tray;
            if want == tray_slot.borrow().is_some() {
                return;
            }
            let host = want.then(|| TrayHost::start(own_hwnd.get(), icon_px(TRAY_ICON))).flatten();
            if host.is_none() {
                let _ = state.borrow_mut().on(Action::SetTray(Vec::new()), true);
            }
            let old = std::mem::replace(&mut *tray_slot.borrow_mut(), host);
            drop(old);
        })
    };

    let apply_update = {
        let state = Rc::clone(&state);
        let hider_slot = Rc::clone(&hider_slot);
        let hotkeys_slot = Rc::clone(&hotkeys_slot);
        let sync_appbar = Rc::clone(&sync_appbar);
        let repaint_bar = Rc::clone(&repaint_bar);
        let window_slot = Rc::clone(&window_slot);
        let appbar_slot = Rc::clone(&appbar_slot);
        let sync_tray = Rc::clone(&sync_tray);
        Rc::new(move |upd: Update| {
            if upd.exit {
                if let Some(ab) = appbar_slot.borrow().as_ref() {
                    ab.borrow_mut().release();
                }
                if let Some(h) = hider_slot.borrow().as_ref() {
                    h.borrow_mut().restore();
                }
                if let Some(win) = window_slot.borrow().as_ref() {
                    win.close();
                }
                return;
            }
            if upd.save_config {
                let _ = config_file::save(&state.borrow().config);
            }
            if upd.sync_shell {
                let (hk_on, custom_start) = {
                    let c = &state.borrow().config;
                    (c.enable_hotkeys, c.custom_start_menu)
                };
                if let Some(hk) = hotkeys_slot.borrow().as_ref() {
                    hk.set_enabled(hk_on);
                    hk.set_start_key(custom_start);
                }
                sync_tray();
            }
            if upd.sync_appbar {
                sync_appbar(false);
            }
            if upd.repaint || upd.relayout || upd.sync_glass {
                repaint_bar();
            }
        })
    };

    let st_cb = Rc::clone(&state);
    let sys_cb = Rc::clone(&sys_mon);
    let win_cb = Rc::clone(&window_slot);
    let ab_cb = Rc::clone(&appbar_slot);
    let hider_cb = Rc::clone(&hider_slot);
    let sync_cb = Rc::clone(&sync_appbar);
    let repaint_cb = Rc::clone(&repaint_bar);
    let apply_cb = Rc::clone(&apply_update);
    let initial_view = to_view(&state.borrow());
    let quick_slot = QuickSlot::default();
    let page_slot = PageSlot::default();
    let scanned_apps = AppsSlot::default();
    let scanned_cb = Arc::clone(&scanned_apps);
    let quick_cb = Arc::clone(&quick_slot);
    let hwnd_cb = Rc::clone(&own_hwnd);
    let tray_cb = Rc::clone(&tray_slot);
    let press_tray = {
        let state = Rc::clone(&state);
        let window_slot = Rc::clone(&window_slot);
        move |target: HitTarget, button: TrayMouse| {
            let HitTarget::Tray(i) = target else {
                return;
            };
            let id = state.borrow().tray_icons(true).get(i).map(|t| t.id);
            let rect = window_slot.borrow().as_ref().and_then(|w| w.screen_rect(target));
            if let (Some(id), Some(rect), Some(tray)) = (id, rect, tray_cb.borrow().as_ref()) {
                tray.click(id, button, rect);
            }
        }
    };

    let bar = Rc::new(BarWindow::new(current_placement.get(), initial_view, move |event| {
        let glass_ok = taskbar_ui::glass::is_supported();
        match event {
            BarEvent::Tick => {
                let now = clock::now();
                let (next_ms, upd) = {
                    let mut st = st_cb.borrow_mut();
                    let next = now.ms_until_next_tick(st.config.show_seconds);
                    (next, st.on(Action::Tick(now), glass_ok))
                };
                if upd.repaint {
                    repaint_cb();
                }
                Some(next_ms)
            }
            BarEvent::StatusPoll => {
                let snap = status::snapshot();
                let metrics = sys_cb.borrow_mut().sample();
                let upd = {
                    let mut st = st_cb.borrow_mut();
                    let mut u = st.on(Action::SetStatus(snap), glass_ok);
                    let u2 = st.on(Action::SetMetrics(metrics), glass_ok);
                    let u3 = st.on(Action::SetGlassAvailable(glass_ok), glass_ok);
                    u.repaint |= u2.repaint || u3.repaint;
                    u.sync_glass |= u3.sync_glass;
                    u
                };
                if upd.repaint || upd.sync_glass {
                    repaint_cb();
                }
                None
            }
            BarEvent::DisplayChanged => {
                sync_cb(false);
                None
            }
            BarEvent::Reorder { hwnd, to } => {
                if st_cb.borrow_mut().on(Action::MoveApp { hwnd, to }, glass_ok).repaint {
                    repaint_cb();
                }
                None
            }
            BarEvent::ReorderDone => {
                config_file::save_dock_order(st_cb.borrow().arranger.order());
                None
            }
            BarEvent::Hover(target) => {
                let upd = st_cb.borrow_mut().on(Action::Hover(target), glass_ok);
                if upd.repaint {
                    repaint_cb();
                }
                None
            }
            BarEvent::Click(target) => {
                match target {
                    HitTarget::Start => {
                        if st_cb.borrow().config.custom_start_menu {
                            if let Some(win) = win_cb.borrow().as_ref()
                                && win.toggle_start()
                            {
                                // Mở menu thì quét lại để thấy ngay ứng dụng vừa cài hay vừa gỡ.
                                scan_start_apps(&scanned_cb, hwnd_cb.get(), st_cb.borrow().config.start_all_apps);
                            }
                        } else {
                            apps::open_start();
                        }
                    }
                    HitTarget::SysChip => start_apps::open_task_manager(),
                    HitTarget::Tray(_) => press_tray(target, TrayMouse::Left),
                    HitTarget::TrayMore => {
                        let mut open = false;
                        if let Some(win) = win_cb.borrow().as_ref() {
                            win.toggle_control(Panel::Tray);
                            open = win.is_panel_open(Panel::Tray);
                        }
                        if st_cb.borrow_mut().on(Action::SetTrayOpen(open), glass_ok).repaint {
                            repaint_cb();
                        }
                    }
                    HitTarget::Net | HitTarget::Audio | HitTarget::Battery => {
                        refresh_quick(&quick_cb, hwnd_cb.get(), None);
                        if let Some(win) = win_cb.borrow().as_ref() {
                            win.toggle_control(Panel::Quick);
                        }
                    }
                    HitTarget::Clock => {
                        if let Some(win) = win_cb.borrow().as_ref() {
                            win.toggle_control(Panel::Calendar);
                        }
                    }
                    HitTarget::App(i) => {
                        let group = st_cb.borrow().apps.get(i).cloned();
                        match group {
                            Some(g) if g.windows.len() > 1 => {
                                if let Some(win) = win_cb.borrow().as_ref() {
                                    win.show_menu_for(target, AppState::window_menu(&[g]));
                                }
                            }
                            Some(g) => apps::activate_or_toggle(g.main().hwnd),
                            None => {}
                        }
                    }
                    HitTarget::Overflow(first) => {
                        let items = AppState::window_menu(st_cb.borrow().apps.get(first..).unwrap_or_default());
                        if let Some(win) = win_cb.borrow().as_ref() {
                            win.show_menu_for(target, items);
                        }
                    }
                    HitTarget::ShowDesktop => apps::show_desktop(),
                    HitTarget::Empty => {}
                }
                None
            }
            BarEvent::MiddleClick(HitTarget::App(i)) => {
                // Nhóm nhiều cửa sổ: không đoán cửa sổ cần đóng, dùng menu chuột phải.
                let hwnd = match st_cb.borrow().apps.get(i) {
                    Some(g) if g.windows.len() == 1 => Some(g.main().hwnd),
                    _ => None,
                };
                if let Some(h) = hwnd {
                    apps::close_window(h);
                }
                None
            }
            BarEvent::MiddleClick(HitTarget::Audio) => {
                let snap = taskbar_core::data::StatusSnapshot {
                    audio: status::toggle_mute(),
                    ..st_cb.borrow().status
                };
                if st_cb.borrow_mut().on(Action::SetStatus(snap), glass_ok).repaint {
                    repaint_cb();
                }
                None
            }
            BarEvent::MiddleClick(target) => {
                press_tray(target, TrayMouse::Middle);
                None
            }
            BarEvent::RightClick { target: target @ HitTarget::Tray(_), .. } => {
                press_tray(target, TrayMouse::Right);
                None
            }
            BarEvent::RightClick {
                target,
                screen_x,
            } => {
                let items = match target {
                    HitTarget::App(i) => st_cb
                        .borrow()
                        .apps
                        .get(i)
                        .map(|g| st_cb.borrow().app_menu(g))
                        .unwrap_or_else(|| st_cb.borrow().bar_menu(autostart::is_enabled())),
                    _ => st_cb.borrow().bar_menu(autostart::is_enabled()),
                };
                if let Some(win) = win_cb.borrow().as_ref() {
                    win.show_menu(items, screen_x);
                }
                None
            }
            BarEvent::WheelAudio(steps) => {
                let snap = taskbar_core::data::StatusSnapshot {
                    audio: status::step_volume(steps),
                    ..st_cb.borrow().status
                };
                if st_cb.borrow_mut().on(Action::SetStatus(snap), glass_ok).repaint {
                    repaint_cb();
                }
                None
            }
            BarEvent::MenuPick(cmd) => {
                match cmd {
                    MenuAction::AppActivate(h) => apps::activate(h),
                    MenuAction::AppToggleMinMax(h) => apps::toggle_min_max(h),
                    MenuAction::AppMaximize(h) => apps::maximize(h),
                    MenuAction::AppNewInstance(h) => apps::launch_new_instance(h),
                    MenuAction::AppClose(h) => apps::close_window(h),
                    MenuAction::AppCloseGroup(h) => {
                        let hwnds: Vec<isize> = st_cb
                            .borrow()
                            .apps
                            .iter()
                            .find(|g| g.contains(h))
                            .map(|g| g.windows.iter().map(|w| w.hwnd).collect())
                            .unwrap_or_default();
                        for h in hwnds {
                            apps::close_window(h);
                        }
                    }
                    MenuAction::ToggleAutostart => {
                        let _ = autostart::set_enabled(!autostart::is_enabled());
                    }
                    MenuAction::OpenConfig => config_file::open_in_editor(),
                    MenuAction::ReloadConfig => {
                        let cfg = config_file::load_or_create();
                        scan_start_apps(&scanned_cb, hwnd_cb.get(), cfg.start_all_apps);
                        let upd = st_cb.borrow_mut().on(Action::ApplyConfig(cfg), glass_ok);
                        let tint = wallpaper::primary_wallpaper_tint();
                        let _ = st_cb.borrow_mut().on(Action::SetWallpaperTint(tint), glass_ok);
                        apply_cb(upd);
                    }
                    other => {
                        let upd = st_cb.borrow_mut().on(Action::MenuCommand(other), glass_ok);
                        apply_cb(upd);
                    }
                }
                None
            }
            BarEvent::RehideTaskbar => {
                if let Some(h) = hider_cb.borrow().as_ref()
                    && let Some(wait_ms) = h.borrow_mut().ensure_hidden()
                    && let Some(win) = win_cb.borrow().as_ref()
                {
                    win.schedule_rehide(wait_ms);
                }
                None
            }
            BarEvent::Closing => {
                if let Some(ab) = ab_cb.borrow().as_ref() {
                    ab.borrow_mut().release();
                }
                if let Some(h) = hider_cb.borrow().as_ref() {
                    h.borrow_mut().restore();
                }
                None
            }
        }
    })?);

    own_hwnd.set(bar.hwnd().0 as isize);
    *window_slot.borrow_mut() = Some(Rc::clone(&bar));

    // Gắn Start Menu riêng (bo góc 4 px, không viền, Translucent) và quét app ở luồng nền.
    bar.attach_start(start_apps::username(), |action, path| match action {
        StartAction::Launch(_) => {
            if let Some(p) = path {
                start_apps::launch(&p);
            }
        }
        StartAction::RunAsAdmin(_) => {
            if let Some(p) = path {
                start_apps::run_as_admin(&p);
            }
        }
        StartAction::OpenLocation(_) => {
            if let Some(p) = path {
                start_apps::open_location(&p);
            }
        }
        StartAction::OpenSettings => start_apps::open_settings("ms-settings:"),
        StartAction::Lock => start_apps::lock_pc(),
        StartAction::Power(kind) => start_apps::run_power(kind),
        StartAction::Close => {}
    });
    scan_start_apps(&scanned_apps, own_hwnd.get(), state.borrow().config.start_all_apps);

    // Khởi tạo AppBar, Watcher cửa sổ, Phím tắt và Bộ ẩn taskbar an toàn (kèm guard).
    let appbar = Rc::new(RefCell::new(AppBar::new(bar.hwnd())));
    let created_msg = appbar.borrow().taskbar_created_msg();
    *appbar_slot.borrow_mut() = Some(Rc::clone(&appbar));

    let watcher = AppWatcher::start(bar.hwnd());
    let hotkeys = Rc::new(Hotkeys::start(bar.hwnd()));
    *hotkeys_slot.borrow_mut() = Some(Rc::clone(&hotkeys));

    let hider = Rc::new(RefCell::new(TaskbarHider::new(bar.hwnd())));
    *hider_slot.borrow_mut() = Some(Rc::clone(&hider));

    let raw_sync = Rc::clone(&sync_appbar);
    let raw_apps = Rc::clone(&refresh_apps);
    let raw_state = Rc::clone(&state);
    let raw_repaint = Rc::clone(&repaint_bar);
    let raw_hider = Rc::clone(&hider_slot);
    let raw_win = Rc::clone(&window_slot);
    let raw_scanned = Arc::clone(&scanned_apps);
    let raw_quick = Arc::clone(&quick_slot);
    let raw_pages = Arc::clone(&page_slot);
    let raw_tray = Rc::clone(&tray_slot);
    bar.set_raw_handler(move |msg, wp, lp| {
        if AppBar::is_pos_changed(msg, wp) || msg == WM_APP_RESYNC {
            raw_sync(false);
            true
        } else if let Some(fs) = AppBar::fullscreen_event(msg, wp, lp) {
            let glass_ok = taskbar_ui::glass::is_supported();
            if raw_state.borrow_mut().on(Action::SetFullscreen(fs), glass_ok).repaint {
                raw_repaint();
            }
            true
        } else if msg == tray::WM_APP_TRAY_CHANGED {
            let icons = raw_tray.borrow().as_ref().map(TrayHost::icons).unwrap_or_default();
            if raw_state.borrow_mut().on(Action::SetTray(icons), true).repaint {
                raw_repaint();
            }
            true
        } else if created_msg != 0 && msg == created_msg && wp != tray::REFRESH_MARK {
            if let Some(h) = raw_hider.borrow().as_ref()
            {
                h.borrow_mut().set_hidden(false);
                h.borrow_mut().set_hidden(true);
            }
            raw_sync(true);
            true
        } else if msg == taskbar::WM_APP_TRAY_SHOWN {
            if let Some(h) = raw_hider.borrow().as_ref()
                && let Some(wait_ms) = h.borrow_mut().ensure_hidden()
                && let Some(win) = raw_win.borrow().as_ref()
            {
                win.schedule_rehide(wait_ms);
            }
            true
        } else if msg == apps::WM_APP_APPS_CHANGED {
            // Windows 11 có thể tự hiện lại `Shell_TrayWnd` khi mở Start menu.
            if let Some(h) = raw_hider.borrow().as_ref()
                && let Some(wait_ms) = h.borrow_mut().ensure_hidden()
                && let Some(win) = raw_win.borrow().as_ref()
            {
                win.schedule_rehide(wait_ms);
            }
            raw_apps();
            true
        } else if msg == hotkeys::WM_APP_START_KEY {
            if raw_state.borrow().config.custom_start_menu
                && let Some(win) = raw_win.borrow().as_ref()
                && win.toggle_start()
            {
                scan_start_apps(&raw_scanned, win.hwnd().0 as isize, raw_state.borrow().config.start_all_apps);
            }
            true
        } else if msg == WM_APP_START_APPS_READY {
            let ready = raw_scanned.lock().ok().and_then(|mut g| g.take());
            if let Some(list) = ready
                && let Some(win) = raw_win.borrow().as_ref()
            {
                win.set_start_apps(list);
            }
            true
        } else if msg == WM_APP_QUICK_READY {
            let ready = raw_quick.lock().ok().and_then(|mut g| g.take());
            if let Some(snap) = ready
                && raw_state.borrow_mut().on(Action::SetQuick(snap), true).repaint
            {
                raw_repaint();
            }
            true
        } else if msg == WM_APP_PAGE_READY {
            let ready = raw_pages.lock().map(|mut list| std::mem::take(&mut *list)).unwrap_or_default();
            if let Some(win) = raw_win.borrow().as_ref() {
                ready.into_iter().for_each(|data| win.set_page_data(data));
            }
            true
        } else if msg == hotkeys::WM_APP_HOTKEY {
            let idx = wp.saturating_sub(1);
            let hwnd = raw_state.borrow().apps.get(idx).map(|g| g.next_window());
            if let Some(h) = hwnd {
                apps::activate_or_toggle(h);
            }
            true
        } else {
            false
        }
    });

    // Gắn bảng điều khiển nhanh và lịch.
    {
        let cc_state = Rc::clone(&state);
        let cc_repaint = Rc::clone(&repaint_bar);
        let cc_win = Rc::clone(&window_slot);
        let cc_quick = Arc::clone(&quick_slot);
        let cc_hwnd = own_hwnd.get();
        let cc_pages = Arc::clone(&page_slot);
        let cc_worker = std::cell::OnceCell::new();
        let cc_tray = Rc::clone(&tray_slot);
        bar.attach_control(move |action| {
            let glass_ok = taskbar_ui::glass::is_supported();
            match action {
                ControlAction::ToggleMute => {
                    let snap = taskbar_core::data::StatusSnapshot {
                        audio: status::toggle_mute(),
                        ..cc_state.borrow().status
                    };
                    if cc_state.borrow_mut().on(Action::SetStatus(snap), glass_ok).repaint {
                        cc_repaint();
                    }
                }
                ControlAction::SetVolume(ratio) => {
                    let snap = taskbar_core::data::StatusSnapshot {
                        audio: status::set_volume(ratio),
                        ..cc_state.borrow().status
                    };
                    if cc_state.borrow_mut().on(Action::SetStatus(snap), glass_ok).repaint {
                        cc_repaint();
                    }
                }
                ControlAction::SetBrightness(level) => {
                    quick::set_brightness(level);
                    let snap = QuickStatus { brightness: Some(level), ..cc_state.borrow().quick };
                    if cc_state.borrow_mut().on(Action::SetQuick(snap), glass_ok).repaint {
                        cc_repaint();
                    }
                }
                ControlAction::SetRadio(kind, on) => {
                    // Đổi màu ô ngay; kết quả thật từ Windows sẽ ghi đè khi đọc xong.
                    let mut snap = cc_state.borrow().quick;
                    let target = if on { RadioStatus::On } else { RadioStatus::Off };
                    match kind {
                        RadioKind::Wifi => snap.wifi = target,
                        RadioKind::Bluetooth => snap.bluetooth = target,
                    }
                    if cc_state.borrow_mut().on(Action::SetQuick(snap), glass_ok).repaint {
                        cc_repaint();
                    }
                    refresh_quick(&cc_quick, cc_hwnd, Some(RadioTask::Set(kind, on)));
                }
                ControlAction::SetAirplane(on) => {
                    let airplane = if on { RadioStatus::On } else { RadioStatus::Off };
                    let snap = QuickStatus { airplane, ..cc_state.borrow().quick };
                    if cc_state.borrow_mut().on(Action::SetQuick(snap), glass_ok).repaint {
                        cc_repaint();
                    }
                    refresh_quick(&cc_quick, cc_hwnd, Some(RadioTask::Airplane(on)));
                }
                ControlAction::Page(page, command) => {
                    cc_worker.get_or_init(|| start_page_worker(&cc_pages, cc_hwnd)).send(page, command);
                }
                ControlAction::Tray { id, button, rect } => {
                    if let Some(tray) = cc_tray.borrow().as_ref() {
                        tray.click(id, button, rect);
                    }
                }
                ControlAction::Closed => {
                    if cc_state.borrow_mut().on(Action::SetTrayOpen(false), glass_ok).repaint {
                        cc_repaint();
                    }
                }
                ControlAction::ToggleLiveCaptions => apps::toggle_live_captions(),
                ControlAction::OpenSettings(page) => start_apps::open_settings(page),
                ControlAction::OpenBarMenu => {
                    let items = cc_state.borrow().bar_menu(autostart::is_enabled());
                    if let Some(win) = cc_win.borrow().as_ref() {
                        win.show_menu_for(HitTarget::Clock, items);
                    }
                }
            }
        });
    }

    // Nạp màu hình nền, trạng thái hệ thống, CPU/RAM và danh sách cửa sổ lần đầu.
    {
        let tint = wallpaper::primary_wallpaper_tint();
        let snap = status::snapshot();
        let metrics = sys_mon.borrow_mut().sample();
        let mut st = state.borrow_mut();
        let _ = st.on(Action::SetWallpaperTint(tint), glass_ok);
        let _ = st.on(Action::SetStatus(snap), glass_ok);
        let _ = st.on(Action::SetMetrics(metrics), glass_ok);
    }

    let (hk_on, custom_start) = {
        let c = &state.borrow().config;
        (c.enable_hotkeys, c.custom_start_menu)
    };
    hider.borrow_mut().set_hidden(true);
    hotkeys.set_enabled(hk_on);
    hotkeys.set_start_key(custom_start);

    refresh_quick(&quick_slot, own_hwnd.get(), None);
    sync_appbar(false);
    sync_tray();
    resync_after_startup(own_hwnd.get());
    refresh_apps();
    repaint_bar();
    bar.schedule_tick(first_delay);

    taskbar_ui::run();
    tray_slot.borrow_mut().take();

    // Đảm bảo luôn gỡ AppBar, trả lại taskbar Windows và phá vòng tham chiếu `Rc`.
    appbar.borrow_mut().release();
    hider.borrow_mut().restore();
    drop(watcher);
    hotkeys_slot.borrow_mut().take();
    drop(hotkeys);
    hider_slot.borrow_mut().take();
    appbar_slot.borrow_mut().take();
    window_slot.borrow_mut().take();
    drop(hider);
    drop(appbar);
    drop(bar);
    Ok(())
}
