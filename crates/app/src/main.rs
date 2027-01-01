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
use std::time::{Duration, Instant};

use taskbar_core::config::{Config, Edge};
use taskbar_core::data::{MenuAction, QuickStatus, RadioKind, RadioStatus, TrayMouse};
use taskbar_core::layout::{ACCOUNT_PIC, APP_ICON, DETAIL_ICON, HitTarget, TRAY_ICON};
use taskbar_core::notices::{self, Notice, NoticeCommand, NoticeList};
use taskbar_core::pages::PageData;
use taskbar_core::start::{Account, StartAction, StartApp};
use taskbar_core::state::{Action, AppState, Update};
use taskbar_platform::appbar::{AppBar, Band};
use taskbar_platform::apps::{self, AppWatcher};
use taskbar_platform::batteryhub::BatteryHub;
use taskbar_platform::display::MonitorRect;
use taskbar_platform::file_search::FileSearch;
use taskbar_platform::hotkeys::{self, Hotkeys};
use taskbar_platform::notices::{Answer, NoticeWorker};
use taskbar_platform::icons::IconCache;
use taskbar_platform::pages::PageWorker;
use taskbar_platform::tray::{self, TrayHost};
use taskbar_platform::taskbar::{self, TaskbarHider};
use taskbar_platform::{account, autostart, clock, config_file, quick, shell_ui, start_apps, status, sysinfo, wallpaper};
use taskbar_ui::{BarEvent, BarView, BarWindow, ControlAction, Panel, Placement};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    PBT_APMRESUMEAUTOMATIC, PostMessageW, SPI_SETDESKWALLPAPER, WM_APP, WM_POWERBROADCAST, WM_SETTINGCHANGE,
};

/// Start và Search gốc dùng chung một cửa sổ và đổi hình ngay sau khi hiện. Search có ô gõ ở chỗ dock,
/// Start thì không; hình phải đứng yên đủ lâu mới chắc là bảng nào.
const SEARCH_SETTLE: Duration = Duration::from_millis(80);
const START_SETTLE: Duration = Duration::from_millis(150);
const SEARCH_WATCH: Duration = Duration::from_millis(1000);
const SEARCH_POLL_MS: u32 = 15;

#[derive(Clone, Copy)]
enum SearchSeen {
    Gone,
    /// Có phải hình của Search không, và từ lúc nào.
    Watching(bool, Instant),
    /// Đã bảo bảng gốc đóng, chờ mở bảng của thanh thế chỗ (`true` là bảng tìm kiếm).
    Replacing(bool, Instant),
    Judged,
}

fn wants_search_key(c: &Config) -> bool {
    c.enable_hotkeys && c.shell_buttons
}

const WM_APP_START_APPS_READY: u32 = WM_APP + 6;
const WM_APP_QUICK_READY: u32 = WM_APP + 7;
const WM_APP_RESYNC: u32 = WM_APP + 8;
const WM_APP_PAGE_READY: u32 = WM_APP + 11;
const WM_APP_FILES_READY: u32 = WM_APP + 12;
const WM_APP_NOTICES_READY: u32 = WM_APP + 14;
/// Việc cần làm sau khi xử lý xong một thông điệp gửi đồng bộ: lúc đó chưa được gọi COM hay mượn lại trạng thái.
const WM_APP_LATER: u32 = WM_APP + 15;
const LATER_EXPLORER: usize = 0;
const LATER_WALLPAPER: usize = 1;
const LATER_SCAN: usize = 2;
/// Lúc đăng nhập mọi ứng dụng khởi động cùng tranh CPU, nên quét ứng dụng cho Start sau chừng này. Người dùng mở
/// Start sớm hơn thì quét ngay lúc đó.
const SCAN_DELAY: Duration = Duration::from_secs(30);

/// Windows nhả chỗ của taskbar gốc chậm hơn lúc thanh khởi động, nên xin lại vị trí sau đó để
/// thanh không bị đẩy lên một nấc. Đổi màn hình hay thức dậy cũng cần, vì Explorer dựng lại taskbar của nó.
fn resync_soon(notify: isize) {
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

/// Thông báo của Windows: luồng đọc, danh sách mới nhất và mốc đã xem.
#[derive(Default)]
struct NoticeHub {
    slot: Arc<Mutex<Option<Answer>>>,
    worker: std::cell::OnceCell<NoticeWorker>,
    list: RefCell<Vec<Notice>>,
    denied: Cell<bool>,
    seen: Cell<i64>,
}

impl NoticeHub {
    fn start(&self, notify: isize) {
        self.seen.set(config_file::load_notices_seen());
        let slot = Arc::clone(&self.slot);
        self.worker.get_or_init(|| {
            NoticeWorker::start(icon_px(16.0), move |answer| {
                if let Ok(mut g) = slot.lock() {
                    *g = Some(answer);
                }
                // SAFETY: `PostMessageW` an toàn từ luồng khác; cửa sổ đã đóng thì Windows bỏ qua.
                unsafe {
                    let hwnd = windows::Win32::Foundation::HWND(notify as *mut _);
                    let _ = PostMessageW(Some(hwnd), WM_APP_NOTICES_READY, WPARAM(0), LPARAM(0));
                }
            })
        });
    }

    /// Nhận danh sách vừa đọc xong, trả về để đưa lên bảng.
    fn take(&self) -> Option<NoticeList> {
        let answer = self.slot.lock().ok()?.take()?;
        // Đọc trước khi người dùng bấm xoá: đưa lên bảng thì thông báo vừa xoá hiện lại.
        if !self.worker.get().is_some_and(|w| w.is_current(&answer)) {
            return None;
        }
        let list = answer.list;
        self.denied.set(list.is_none());
        self.list.replace(list.clone().unwrap_or_default());
        Some(list)
    }

    /// Số chưa xem; bảng đang mở thì mọi thứ coi như đã xem.
    fn unread(&self, open: bool) -> usize {
        let list = self.list.borrow();
        if open {
            let newest = list.iter().map(|n| n.at).max().unwrap_or(0).max(self.seen.get());
            if self.seen.replace(newest) != newest {
                config_file::save_notices_seen(newest);
            }
        }
        notices::unread(&list, self.seen.get())
    }

    fn look(&self) {
        if let Some(worker) = self.worker.get() {
            worker.look();
        }
    }

    fn run(&self, command: NoticeCommand) {
        if let NoticeCommand::Open { app_id, .. } = &command
            && !app_id.is_empty()
        {
            start_apps::launch(&format!(r"shell:AppsFolder\{app_id}"));
        }
        if let Some(worker) = self.worker.get() {
            worker.send(command);
        }
    }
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

/// Nội dung Start vừa quét xong, chờ luồng UI nhận.
#[derive(Default)]
struct Scanned {
    apps: Option<Vec<StartApp>>,
    account: Option<Account>,
    last: Option<LastScan>,
}

/// Lần quét gần nhất: tham số của nó, lúc bắt đầu (xong rồi thì là lúc xong), và đã xong chưa.
type LastScan = ((bool, u32, u32), Instant, bool);

/// Mở Start lại trong khoảng này thì dùng luôn danh sách cũ: một lần quét tốn khoảng nửa giây.
const RESCAN_AFTER: Duration = Duration::from_secs(15);
/// Quá lâu mà chưa xong thì coi như lần quét đó đã hỏng.
const SCAN_LIMIT: Duration = Duration::from_secs(60);

type AppsSlot = Arc<Mutex<Scanned>>;
/// Tệp tìm được mới nhất cùng đoạn gõ của nó.
type FilesSlot = Arc<Mutex<Option<(String, Vec<StartApp>)>>>;

fn start_file_search(slot: &FilesSlot, notify: isize) -> FileSearch {
    let slot = Arc::clone(slot);
    FileSearch::start(move |query, items| {
        if let Ok(mut g) = slot.lock() {
            *g = Some((query, items));
        }
        // SAFETY: `PostMessageW` an toàn từ luồng khác; cửa sổ đã đóng thì Windows bỏ qua.
        unsafe {
            let hwnd = windows::Win32::Foundation::HWND(notify as *mut _);
            let _ = PostMessageW(Some(hwnd), WM_APP_FILES_READY, WPARAM(0), LPARAM(0));
        }
    })
}

/// Đọc tài khoản và quét ứng dụng cho Start Menu ở luồng nền rồi báo về luồng UI.
fn scan_start_apps(slot: &AppsSlot, notify: isize, all: bool) {
    let sizes = (icon_px(APP_ICON), icon_px(DETAIL_ICON));
    let key = (all, sizes.0, sizes.1);
    if let Ok(mut g) = slot.lock() {
        let fresh = |(k, at, done): LastScan| k == key && at.elapsed() < if done { RESCAN_AFTER } else { SCAN_LIMIT };
        if g.last.is_some_and(fresh) {
            return;
        }
        g.last = Some((key, Instant::now(), false));
    }
    let slot = Arc::clone(slot);
    std::thread::spawn(move || {
        let account = account::load(icon_px(ACCOUNT_PIC));
        if let Ok(mut g) = slot.lock() {
            g.account = Some(account);
        }
        start_apps::scan_start_apps(all, sizes, |list| {
            if let Ok(mut g) = slot.lock() {
                // Cấu hình vừa đổi nên đã có lần quét khác thay thế.
                if g.last.is_some_and(|(k, ..)| k != key) {
                    return;
                }
                g.apps = Some(list);
            }
            // SAFETY: `PostMessageW` an toàn từ luồng khác; cửa sổ đã đóng thì Windows bỏ qua.
            unsafe {
                let hwnd = windows::Win32::Foundation::HWND(notify as *mut _);
                let _ = PostMessageW(Some(hwnd), WM_APP_START_APPS_READY, WPARAM(0), LPARAM(0));
            }
        });
        if let Ok(mut g) = slot.lock()
            && let Some((k, at, done)) = g.last.as_mut()
            && *k == key
        {
            (*at, *done) = (Instant::now(), true);
        }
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
    // Các số đứng sau cờ `flag`, `None` nếu không có cờ đó.
    let numbers = |flag: &str| {
        let pos = args.iter().position(|a| a == flag)?;
        let at = |i: usize| args.get(pos + i).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
        Some((at(1), at(2)))
    };
    if let Some((pid, retries)) = numbers("--guard") {
        std::process::exit(taskbar::run_guard(pid, retries));
    }
    if let Some((pid, retries)) = numbers("--watch") {
        std::process::exit(taskbar::watch_bar(pid, retries));
    }
    if args.iter().any(|a| a == autostart::LOGON_ARG) {
        // Người dùng đã tắt khởi động cùng Windows (cả trong Task Manager) thì gỡ luôn tác vụ.
        if autostart::is_enabled() {
            taskbar::open_at_logon();
        } else {
            let _ = autostart::sync_logon_task();
        }
        return;
    }
    if args.iter().any(|a| a == "--restore") {
        taskbar::restore_command(taskbar_ui::bar::CLASS_NAME);
        return;
    }

    // Mở lần hai (hoặc mở tay khi đã khởi động cùng Windows) thì để thanh đang chạy tiếp tục.
    if !autostart::claim_single_instance() {
        return;
    }
    let _ = autostart::adopt_old_entry();
    taskbar::wait_for_explorer();
    let early = args.iter().any(|a| a == taskbar::EARLY_ARG);
    if let Err(err) = start(numbers("--retry").map_or(0, |n| n.0), early) {
        taskbar::restore_now();
        eprintln!("SmallTaskbar lỗi khởi chạy: {err}");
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
        snaps: st.snaps.groups.clone(),
        status: st.status,
        metrics: st.metrics,
        quick: st.quick,
        gadgets: st.gadgets.clone(),
        unread: st.unread,
        tray: st.tray_icons(true),
        tray_rest: st.tray_icons(false),
        tray_open: st.tray_open,
        search_box: st.search_box,
        hover: st.hover,
    }
}

fn start(retries: u32, early: bool) -> windows::core::Result<()> {
    taskbar_platform::display::enable_dpi_aware();
    let monitor = taskbar_platform::display::primary_monitor();
    let now = clock::now();
    let config = config_file::load_or_create().unwrap_or_default();
    let glass_ok = taskbar_ui::glass::is_supported();
    let first_delay = now.ms_until_next_tick(config.show_seconds);

    let state = Rc::new(RefCell::new(AppState::new(config, now, glass_ok)));
    state.borrow_mut().arranger.restore(config_file::load_dock_order());
    let hub = Rc::new(RefCell::new(BatteryHub::default()));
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
            let fs = apps::is_fullscreen(mon, &own);
            // Ô Search gốc nằm ở mép dưới, chỉ đè lên dock khi thanh cũng ở mép dưới.
            let at_bottom = state.borrow().config.edge == Edge::Bottom;
            // Search tự bật lên thì sắp bị thay bằng bảng của thanh, dock không cần nhường chỗ.
            let stays = !(wants_search_key(&state.borrow().config) && shell_ui::search_uninvited());
            let search_box = (at_bottom && stays).then(|| shell_ui::search_box(mon)).flatten();
            let glass_ok = taskbar_ui::glass::is_supported();
            let mut need_repaint = false;
            {
                let mut st = state.borrow_mut();
                // Cửa sổ ở desktop ảo khác vắng mặt trong danh sách nhưng chưa đóng.
                let away = st.snaps.tracked().filter(|&h| list.iter().all(|w| w.hwnd != h));
                let away = away.filter(|&h| apps::is_on_other_desktop(h)).collect();
                st.snaps.set_away(away);
                need_repaint |= st.on(Action::SetApps(list), glass_ok).repaint;
                need_repaint |= st.on(Action::SetFullscreen(fs), glass_ok).repaint;
                need_repaint |= st.on(Action::SetSearchBox(search_box), glass_ok).repaint;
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
                let (hk_on, custom_start, search_key) = {
                    let c = &state.borrow().config;
                    (c.enable_hotkeys, c.custom_start_menu, wants_search_key(c))
                };
                if let Some(hk) = hotkeys_slot.borrow().as_ref() {
                    hk.set_enabled(hk_on);
                    hk.set_start_key(custom_start);
                    hk.set_search_key(search_key);
                }
                sync_tray();
            }
            if upd.sync_appbar {
                sync_appbar(false);
            }
            if upd.repaint || upd.relayout || upd.sync_glass {
                repaint_bar();
            }
            // Vừa bật hay tắt giây thì đồng hồ phải đổi ngay, không chờ nhịp cũ (có thể gần một phút).
            if let Some(win) = window_slot.borrow().as_ref() {
                win.schedule_tick(16);
            }
        })
    };

    let refresh_tint = {
        let state = Rc::clone(&state);
        let repaint_bar = Rc::clone(&repaint_bar);
        Rc::new(move || {
            let tint = wallpaper::primary_wallpaper_tint();
            if state.borrow_mut().on(Action::SetWallpaperTint(tint), taskbar_ui::glass::is_supported()).repaint {
                repaint_bar();
            }
        })
    };
    let tint_cb = Rc::clone(&refresh_tint);

    let st_cb = Rc::clone(&state);
    let sys_cb = Rc::clone(&sys_mon);
    let hub_cb = Rc::clone(&hub);
    let win_cb = Rc::clone(&window_slot);
    let ab_cb = Rc::clone(&appbar_slot);
    let hider_cb = Rc::clone(&hider_slot);
    let sync_cb = Rc::clone(&sync_appbar);
    let repaint_cb = Rc::clone(&repaint_bar);
    let apply_cb = Rc::clone(&apply_update);
    let initial_view = to_view(&state.borrow());
    let quick_slot = QuickSlot::default();
    let page_slot = PageSlot::default();
    let notice_hub = Rc::new(NoticeHub::default());
    let scanned_apps = AppsSlot::default();
    let scanned_cb = Arc::clone(&scanned_apps);
    let quick_cb = Arc::clone(&quick_slot);
    let hwnd_cb = Rc::clone(&own_hwnd);
    let tray_cb = Rc::clone(&tray_slot);
    let hub_open = Rc::clone(&hub);
    let press_tray = {
        let state = Rc::clone(&state);
        let window_slot = Rc::clone(&window_slot);
        move |target: HitTarget, button: TrayMouse| {
            let id = match target {
                HitTarget::Tray(i) => state.borrow().tray_icons(true).get(i).map(|t| t.id),
                // Bấm thẻ pin giống như bấm icon khay của BatteryHub cho thiết bị đó.
                HitTarget::Gadget(i) => {
                    let st = state.borrow();
                    st.gadgets.get(i).and_then(|g| st.tray_id_titled(&g.name))
                }
                _ => return,
            };
            let rect = window_slot.borrow().as_ref().and_then(|w| w.screen_rect(target));
            if let (Some(id), Some(rect), Some(tray)) = (id, rect, tray_cb.borrow().as_ref()) {
                tray.click(id, button, rect);
            } else if matches!(target, HitTarget::Gadget(_)) {
                // Trả mượn trước khi mở: lúc chờ Shell, nhịp cập nhật vẫn có thể chạy.
                let exe = hub_open.borrow().exe();
                if let Some(exe) = exe {
                    start_apps::launch(&exe);
                }
            }
        }
    };

    // Mở một bảng của Windows sau khi dẹp các bảng của thanh.
    let open_shell = Rc::new({
        let window_slot = Rc::clone(&window_slot);
        let hider = Rc::clone(&hider_slot);
        move |open: &dyn Fn()| {
            let win = window_slot.borrow().clone();
            if let Some(win) = &win {
                win.close_panels();
            }
            let poll = hider.borrow().as_ref().and_then(|h| h.borrow_mut().lend_focus());
            open();
            if let (Some(win), Some(ms)) = (win, poll) {
                win.schedule_rehide(ms);
            }
        }
    });

    // Mở/đóng bảng thông báo. Windows không cho đọc thông báo thì chuông mở bảng gốc.
    let toggle_notices = {
        let window_slot = Rc::clone(&window_slot);
        let hub = Rc::clone(&notice_hub);
        let state = Rc::clone(&state);
        let repaint = Rc::clone(&repaint_bar);
        let open_shell = Rc::clone(&open_shell);
        Rc::new(move || {
            if hub.denied.get() {
                return open_shell(&shell_ui::open_notifications);
            }
            let Some(win) = window_slot.borrow().clone() else {
                return;
            };
            hub.look();
            win.toggle_control(Panel::Notices);
            let unread = hub.unread(win.is_panel_open(Panel::Notices));
            if state.borrow_mut().on(Action::SetUnread(unread), true).repaint {
                repaint();
            }
        })
    };
    let toggle_notices_cb = Rc::clone(&toggle_notices);

    // Giữ taskbar gốc ẩn, trả focus, và thay Search gốc tự bật lên bằng bảng của thanh.
    let tend_shell = {
        let window_slot = Rc::clone(&window_slot);
        let hider = Rc::clone(&hider_slot);
        let state = Rc::clone(&state);
        let seen = Cell::new(SearchSeen::Gone);
        let scanned = Arc::clone(&scanned_apps);
        Rc::new(move || {
            let rehide = hider.borrow().as_ref().and_then(|h| h.borrow_mut().ensure_hidden());
            let Some(win) = window_slot.borrow().clone() else {
                return;
            };
            let (wants_search, wants_start, all_apps) = {
                let c = &state.borrow().config;
                (wants_search_key(c), c.custom_start_menu, c.start_all_apps)
            };
            let watch = shell_ui::search_uninvited() && (wants_search || wants_start);
            let now = Instant::now();
            let is_search = || shell_ui::search_box(taskbar_platform::display::primary_monitor()).is_some();
            let next = match seen.get() {
                SearchSeen::Replacing(finder, at) => {
                    let done = !shell_ui::search_is_foreground() && win.focus_start(finder);
                    if done || now - at >= SEARCH_WATCH {
                        shell_ui::finish_dismiss(win.hwnd());
                        if done {
                            scan_start_apps(&scanned, win.hwnd().0 as isize, all_apps);
                        } else {
                            win.close_panels();
                        }
                        SearchSeen::Judged
                    } else {
                        SearchSeen::Replacing(finder, at)
                    }
                }
                _ if !watch => SearchSeen::Gone,
                SearchSeen::Gone => SearchSeen::Watching(is_search(), now),
                SearchSeen::Watching(was, _) if is_search() != was => SearchSeen::Watching(!was, now),
                SearchSeen::Watching(finder, at) => {
                    let (settle, wanted) =
                        if finder { (SEARCH_SETTLE, wants_search) } else { (START_SETTLE, wants_start) };
                    if now - at < settle {
                        SearchSeen::Watching(finder, at)
                    } else if wanted {
                        shell_ui::dismiss_search(win.hwnd());
                        SearchSeen::Replacing(finder, now)
                    } else {
                        SearchSeen::Judged
                    }
                }
                SearchSeen::Judged => SearchSeen::Judged,
            };
            seen.set(next);
            let poll = matches!(next, SearchSeen::Watching(..) | SearchSeen::Replacing(..)).then_some(SEARCH_POLL_MS);
            if let Some(ms) = rehide.into_iter().chain(poll).min() {
                win.schedule_rehide(ms);
            }
        })
    };
    let tend_shell_cb = Rc::clone(&tend_shell);
    let apps_cb = Rc::clone(&refresh_apps);

    let bar = Rc::new(BarWindow::new(current_placement.get(), initial_view, move |event| {
        let glass_ok = taskbar_ui::glass::is_supported();
        match event {
            BarEvent::PreviewOpening => {
                apps_cb();
                None
            }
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
                let gadgets = hub_cb.borrow_mut().poll().to_vec();
                let upd = {
                    let mut st = st_cb.borrow_mut();
                    let mut u = st.on(Action::SetStatus(snap), glass_ok);
                    let u2 = st.on(Action::SetMetrics(metrics), glass_ok);
                    let u3 = st.on(Action::SetGlassAvailable(glass_ok), glass_ok);
                    let u4 = st.on(Action::SetGadgets(gadgets), glass_ok);
                    u.repaint |= u2.repaint || u3.repaint || u4.repaint;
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
                resync_soon(hwnd_cb.get());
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
                                && win.toggle_start(false)
                            {
                                // Mở menu thì quét lại để thấy ngay ứng dụng vừa cài hay vừa gỡ.
                                scan_start_apps(&scanned_cb, hwnd_cb.get(), st_cb.borrow().config.start_all_apps);
                            }
                        } else {
                            open_shell(&shell_ui::open_start);
                        }
                    }
                    HitTarget::Search => {
                        if let Some(win) = win_cb.borrow().as_ref()
                            && win.toggle_start(true)
                        {
                            scan_start_apps(&scanned_cb, hwnd_cb.get(), st_cb.borrow().config.start_all_apps);
                        }
                    }
                    HitTarget::Notifications => toggle_notices_cb(),
                    HitTarget::SysChip => start_apps::open_task_manager(),
                    HitTarget::Tray(_) | HitTarget::Gadget(_) => press_tray(target, TrayMouse::Left),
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
                                if let Some(win) = win_cb.borrow().as_ref()
                                    && !win.toggle_preview(target)
                                {
                                    win.show_menu_for(target, AppState::window_menu(&[g]));
                                }
                                // Vừa chia màn hình xong thì bảng đang mở có thêm ô của cả nhóm.
                                apps_cb();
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
            BarEvent::RightClick { target: target @ (HitTarget::Tray(_) | HitTarget::Gadget(_)), .. } => {
                press_tray(target, TrayMouse::Right);
                None
            }
            BarEvent::RightClick { target: HitTarget::Start, .. } => {
                let items = st_cb.borrow().quick_links();
                if let Some(win) = win_cb.borrow().as_ref() {
                    win.toggle_menu_for(HitTarget::Start, items);
                }
                None
            }
            BarEvent::RightClick {
                target,
                screen_x,
            } => {
                let items = match target {
                    HitTarget::Net | HitTarget::Audio | HitTarget::Battery => AppState::quick_menu(),
                    HitTarget::Clock | HitTarget::Notifications => AppState::clock_menu(),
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
                    MenuAction::SnapActivate(h) => {
                        let group = st_cb.borrow().snaps.groups.iter().find(|g| g.contains(h)).cloned();
                        let hwnds: Vec<isize> = group.iter().flat_map(|g| &g.members).map(|m| m.0).collect();
                        apps::activate_all(&hwnds, h);
                    }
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
                        std::thread::spawn(autostart::sync_logon_task);
                    }
                    MenuAction::OpenUri(uri) => open_shell(&|| start_apps::open_settings(uri)),
                    MenuAction::Launch(path) => open_shell(&|| start_apps::launch(path)),
                    MenuAction::Terminal { admin } => open_shell(&|| start_apps::open_terminal(admin)),
                    MenuAction::Run => open_shell(&shell_ui::open_run),
                    MenuAction::Search => {
                        if let Some(win) = win_cb.borrow().as_ref()
                            && win.toggle_start(true)
                        {
                            scan_start_apps(&scanned_cb, hwnd_cb.get(), st_cb.borrow().config.start_all_apps);
                        }
                    }
                    MenuAction::ShowDesktop => apps::show_desktop(),
                    MenuAction::PowerMenu => {
                        if let Some(win) = win_cb.borrow().as_ref() {
                            win.toggle_menu_for(HitTarget::Start, AppState::power_menu());
                        }
                    }
                    MenuAction::Power(kind) => start_apps::run_power(kind),
                    MenuAction::SignOut => start_apps::sign_out(),
                    MenuAction::OpenConfig => config_file::open_in_editor(),
                    MenuAction::ReloadConfig => {
                        if let Some(cfg) = config_file::load_or_create() {
                            scan_start_apps(&scanned_cb, hwnd_cb.get(), cfg.start_all_apps);
                            let upd = st_cb.borrow_mut().on(Action::ApplyConfig(cfg), glass_ok);
                            apply_cb(upd);
                        }
                        tint_cb();
                    }
                    other => {
                        // File vừa được sửa mà chưa tải lại: nhận các sửa đổi đó trước, nếu không lần lưu
                        // sau lệnh này sẽ ghi đè lên chúng.
                        let edited = config_file::load().filter(|c| *c != st_cb.borrow().config);
                        if let Some(cfg) = edited {
                            let upd = st_cb.borrow_mut().on(Action::ApplyConfig(cfg), glass_ok);
                            apply_cb(upd);
                        }
                        let upd = st_cb.borrow_mut().on(Action::MenuCommand(other), glass_ok);
                        apply_cb(upd);
                    }
                }
                None
            }
            BarEvent::RehideTaskbar => {
                tend_shell_cb();
                None
            }
            BarEvent::Closing | BarEvent::SessionEnding => {
                // Tắt máy có thể chen vào giữa một lời gọi khác đang mượn các đối tượng này.
                if let Some(mut ab) = ab_cb.borrow().as_ref().and_then(|ab| ab.try_borrow_mut().ok()) {
                    ab.release();
                }
                if let Some(mut h) = hider_cb.borrow().as_ref().and_then(|h| h.try_borrow_mut().ok()) {
                    if event == BarEvent::SessionEnding && autostart::is_enabled() {
                        h.leave_for_next_logon();
                    } else {
                        h.restore();
                    }
                }
                None
            }
        }
    })?);

    own_hwnd.set(bar.hwnd().0 as isize);
    *window_slot.borrow_mut() = Some(Rc::clone(&bar));

    // Gắn Start Menu riêng (bo góc 4 px, không viền, Translucent) và quét app ở luồng nền.
    let account = Account { name: account::login_name(), pic: None };
    let files_slot = FilesSlot::default();
    let file_search = start_file_search(&files_slot, own_hwnd.get());
    bar.attach_start(account, move |action, path| match action {
        StartAction::Find => file_search.find(&path.unwrap_or_default(), (icon_px(APP_ICON), icon_px(DETAIL_ICON))),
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
        StartAction::AccountSettings => start_apps::open_settings("ms-settings:yourinfo"),
        StartAction::Lock => start_apps::lock_pc(),
        StartAction::SignOut => start_apps::sign_out(),
        StartAction::Power(kind) => start_apps::run_power(kind),
        StartAction::Close => {}
    });
    if early {
        let notify = own_hwnd.get();
        std::thread::spawn(move || {
            std::thread::sleep(SCAN_DELAY);
            // SAFETY: Như `resync_soon`.
            unsafe {
                let hwnd = windows::Win32::Foundation::HWND(notify as *mut _);
                let _ = PostMessageW(Some(hwnd), WM_APP_LATER, WPARAM(LATER_SCAN), LPARAM(0));
            }
        });
    } else {
        scan_start_apps(&scanned_apps, own_hwnd.get(), state.borrow().config.start_all_apps);
    }

    // Khởi tạo AppBar, Watcher cửa sổ, Phím tắt và Bộ ẩn taskbar an toàn (kèm guard).
    let appbar = Rc::new(RefCell::new(AppBar::new(bar.hwnd())));
    let created_msg = appbar.borrow().taskbar_created_msg();
    *appbar_slot.borrow_mut() = Some(Rc::clone(&appbar));

    let watcher = AppWatcher::start(bar.hwnd());
    let hotkeys = Rc::new(Hotkeys::start(bar.hwnd()));
    *hotkeys_slot.borrow_mut() = Some(Rc::clone(&hotkeys));

    let hider = Rc::new(RefCell::new(TaskbarHider::new(bar.hwnd(), retries)));
    *hider_slot.borrow_mut() = Some(Rc::clone(&hider));

    let raw_sync = Rc::clone(&sync_appbar);
    let raw_apps = Rc::clone(&refresh_apps);
    let raw_hotkeys = Rc::clone(&hotkeys);
    let raw_bar = bar.hwnd();
    let raw_state = Rc::clone(&state);
    let raw_repaint = Rc::clone(&repaint_bar);
    let raw_hider = Rc::clone(&hider_slot);
    let raw_win = Rc::clone(&window_slot);
    let raw_scanned = Arc::clone(&scanned_apps);
    let raw_quick = Arc::clone(&quick_slot);
    let raw_pages = Arc::clone(&page_slot);
    let raw_notices = Rc::clone(&notice_hub);
    let raw_toggle_notices = Rc::clone(&toggle_notices);
    let raw_tray = Rc::clone(&tray_slot);
    let do_later = move |what: usize| {
        // SAFETY: Gửi cho cửa sổ của chính ta, không chặn.
        unsafe {
            let _ = PostMessageW(Some(raw_bar), WM_APP_LATER, WPARAM(what), LPARAM(0));
        }
    };
    bar.set_raw_handler(move |msg, wp, lp| {
        apps::bar_activated_by_panel(raw_bar, msg, wp, lp);
        if AppBar::is_pos_changed(msg, wp) || msg == WM_APP_RESYNC {
            if msg == WM_APP_RESYNC
                && let Some(h) = raw_hider.borrow().as_ref()
            {
                h.borrow().renew();
            }
            raw_sync(false);
            true
        } else if msg == WM_POWERBROADCAST && wp == PBT_APMRESUMEAUTOMATIC as usize {
            resync_soon(raw_bar.0 as isize);
            false
        } else if let Some(fs) = AppBar::fullscreen_event(msg, wp, lp) {
            let fs = fs && !shell_ui::overlay_is_foreground();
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
            do_later(LATER_EXPLORER);
            true
        } else if msg == WM_SETTINGCHANGE && wp == SPI_SETDESKWALLPAPER.0 as usize {
            do_later(LATER_WALLPAPER);
            false
        } else if msg == WM_APP_LATER && wp == LATER_SCAN {
            scan_start_apps(&raw_scanned, raw_bar.0 as isize, raw_state.borrow().config.start_all_apps);
            true
        } else if msg == WM_APP_LATER && wp == LATER_WALLPAPER {
            refresh_tint();
            true
        } else if msg == WM_APP_LATER {
            if let Some(h) = raw_hider.borrow().as_ref() {
                h.borrow().renew();
            }
            raw_sync(true);
            true
        } else if msg == taskbar::WM_APP_TRAY_SHOWN {
            tend_shell();
            true
        } else if msg == apps::WM_APP_APPS_CHANGED {
            // Windows 11 có thể tự hiện lại `Shell_TrayWnd` khi mở Start menu.
            tend_shell();
            raw_apps();
            // Đang chơi game toàn màn hình thì không giành focus.
            let fullscreen = raw_state.borrow().fullscreen;
            raw_hotkeys.cover_elevated(!fullscreen && apps::foreground_is_elevated());
            true
        } else if msg == apps::WM_APP_RETURN_FOCUS {
            apps::return_focus_from(raw_bar);
            true
        } else if raw_hotkeys.on_win_hotkey(msg, wp) {
            true
        } else if msg == hotkeys::WM_APP_START_KEY && wp == 2 {
            raw_toggle_notices();
            true
        } else if msg == hotkeys::WM_APP_START_KEY && wp == hotkeys::QUICK_LINKS {
            let items = raw_state.borrow().quick_links();
            if let Some(win) = raw_win.borrow().as_ref() {
                win.toggle_menu_for(HitTarget::Start, items);
            }
            true
        } else if msg == hotkeys::WM_APP_START_KEY {
            let finder = wp == 1;
            if (finder || raw_state.borrow().config.custom_start_menu)
                && let Some(win) = raw_win.borrow().as_ref()
                && win.toggle_start(finder)
            {
                scan_start_apps(&raw_scanned, win.hwnd().0 as isize, raw_state.borrow().config.start_all_apps);
            }
            true
        } else if msg == WM_APP_START_APPS_READY {
            let (account, apps) = raw_scanned.lock().map(|mut g| (g.account.take(), g.apps.take())).unwrap_or_default();
            if let Some(win) = raw_win.borrow().as_ref() {
                if let Some(account) = account {
                    win.set_account(account);
                }
                if let Some(list) = apps {
                    win.set_start_apps(list);
                }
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
        } else if msg == WM_APP_FILES_READY {
            let ready = files_slot.lock().ok().and_then(|mut g| g.take());
            if let (Some((query, items)), Some(win)) = (ready, raw_win.borrow().as_ref()) {
                win.set_found(&query, items);
            }
            true
        } else if msg == WM_APP_PAGE_READY {
            let ready = raw_pages.lock().map(|mut list| std::mem::take(&mut *list)).unwrap_or_default();
            if let Some(win) = raw_win.borrow().as_ref() {
                ready.into_iter().for_each(|data| win.set_page_data(data));
            }
            true
        } else if msg == WM_APP_NOTICES_READY {
            if let (Some(list), Some(win)) = (raw_notices.take(), raw_win.borrow().as_ref()) {
                win.set_notices(list);
                let unread = raw_notices.unread(win.is_panel_open(Panel::Notices));
                if raw_state.borrow_mut().on(Action::SetUnread(unread), true).repaint {
                    raw_repaint();
                }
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
        let cc_notices = Rc::clone(&notice_hub);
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
                ControlAction::Notice(command) => cc_notices.run(command),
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
        let gadgets = hub.borrow_mut().poll().to_vec();
        let mut st = state.borrow_mut();
        let _ = st.on(Action::SetWallpaperTint(tint), glass_ok);
        let _ = st.on(Action::SetStatus(snap), glass_ok);
        let _ = st.on(Action::SetMetrics(metrics), glass_ok);
        let _ = st.on(Action::SetGadgets(gadgets), glass_ok);
    }

    let (hk_on, custom_start, search_key) = {
        let c = &state.borrow().config;
        (c.enable_hotkeys, c.custom_start_menu, wants_search_key(c))
    };
    hider.borrow_mut().set_hidden(true);
    hotkeys.set_enabled(hk_on);
    hotkeys.set_start_key(custom_start);
    hotkeys.set_search_key(search_key);

    notice_hub.start(own_hwnd.get());
    refresh_quick(&quick_slot, own_hwnd.get(), None);
    sync_appbar(false);
    sync_tray();
    resync_soon(own_hwnd.get());
    refresh_apps();
    repaint_bar();
    bar.schedule_tick(first_delay);
    std::thread::spawn(autostart::sync_logon_task);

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
