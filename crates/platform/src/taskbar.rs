//! Ẩn taskbar Windows an toàn kèm bản lưu `guard.state`, lệnh `--restore`, tiến trình canh chừng
//! (`--guard <pid>`) và một luồng riêng theo dõi Explorer để ẩn ngay taskbar mỗi khi nó tự hiện lại.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::mem::size_of;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, RECT, WAIT_FAILED, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, GetExitCodeProcess, GetThreadId, INFINITE, OpenEventW, OpenProcess,
    PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    QueryFullProcessImageNameW, ResetEvent, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::{
    ABM_GETSTATE, ABM_GETTASKBARPOS, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, FOLDERID_LocalAppData, KF_FLAG_DEFAULT,
    SHAppBarMessage, SHGetKnownFolderPath,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, EnumWindows,
    FindWindowW, GetClassNameW, GetForegroundWindow, GetShellWindow, GetWindowRect, GetWindowThreadProcessId, IsWindow,
    IsWindowVisible, MSG, MsgWaitForMultipleObjects, OBJID_WINDOW, PM_NOREMOVE, PM_REMOVE, PeekMessageW,
    PostMessageW, PostThreadMessageW, QS_ALLINPUT, SPI_SETWORKAREA, SetForegroundWindow, SW_HIDE, SW_SHOWNA, SWP_ASYNCWINDOWPOS, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetWindowPos, ShowWindow, ShowWindowAsync, SystemParametersInfoW,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP, WM_CLOSE,
};
use windows::core::{BOOL, PCWSTR, PWSTR, w};

const SHOW_SETTLE: Duration = Duration::from_millis(400);
const STOP_EVENT_NAME: PCWSTR = w!("Local\\TaskbarUI.Guard.Stop");
/// Tin nhắn báo `Shell_TrayWnd`/`Shell_SecondaryTrayWnd` vừa bị Windows cho hiện lại.
pub const WM_APP_TRAY_SHOWN: u32 = WM_APP + 4;
/// Chờ menu `Win+X` kịp hiện trước khi kết luận focus bị kẹt ở taskbar đang ẩn.
const FOCUS_GRACE: Duration = Duration::from_millis(600);
const FOCUS_POLL_MS: u32 = 150;
/// Chờ một bảng của Windows mở ra sau khi thanh nhận focus thay cho ứng dụng.
const OPEN_WAIT: Duration = Duration::from_millis(1500);
/// Popup cao hơn mức này là menu; thấp hơn là chú thích của nút đang vô hình.
const MENU_MIN_H: i32 = 90;
const REHIDE_COOLDOWN: Duration = Duration::from_millis(32);

/// Thanh chết đột ngột thì được mở lại, nhưng không quá số lần này trong `RETRY_WINDOW`.
const MAX_RETRIES: u32 = 3;
const RETRY_WINDOW: Duration = Duration::from_secs(60);
/// Explorer có thể đang khởi động lại đúng lúc cần trả taskbar.
const EXPLORER_WAIT: Duration = Duration::from_secs(3);
/// Tin nhắn nhờ luồng theo dõi xem lại các taskbar.
const THREAD_LOOK: u32 = WM_APP;

thread_local! {
    /// Các taskbar vừa hiện mà luồng theo dõi cần ẩn.
    static SHOWN: RefCell<Vec<HWND>> = const { RefCell::new(Vec::new()) };
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct SavedState {
    autohide: bool,
    areas: Vec<ScreenArea>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ScreenArea {
    work: RECT,
    /// Khung của màn hình lúc lưu; màn hình đã đổi thì vùng làm việc cũ không còn đúng.
    screen: RECT,
}

fn state_path() -> Option<PathBuf> {
    // SAFETY: Chuỗi UTF-16 do Shell cấp, sao chép xong giải phóng bằng `CoTaskMemFree`.
    unsafe {
        let raw = SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None).ok()?;
        let dir = PathBuf::from(OsString::from_wide(raw.as_wide()));
        CoTaskMemFree(Some(raw.0.cast()));
        Some(dir.join("TaskbarUI").join("guard.state"))
    }
}

fn save_state(path: &Path, st: &SavedState) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut text = format!("autohide={}\n", u8::from(st.autohide));
    for a in &st.areas {
        let side = |r: RECT| format!("{},{},{},{}", r.left, r.top, r.right, r.bottom);
        text.push_str(&format!("area={},{}\n", side(a.work), side(a.screen)));
    }
    let tmp = path.with_extension("state.tmp");
    fs::write(&tmp, text)?;
    fs::rename(tmp, path)
}

fn load_state(path: &Path) -> SavedState {
    let Ok(text) = fs::read_to_string(path) else {
        return SavedState::default();
    };
    let mut st = SavedState::default();
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("autohide=") {
            st.autohide = v.trim() == "1";
        } else if let Some(v) = line.strip_prefix("area=") {
            let nums: Vec<i32> = v.split(',').filter_map(|p| p.trim().parse().ok()).collect();
            if let [left, top, right, bottom, x, y, x2, y2] = nums[..]
                && left < right
                && top < bottom
            {
                let screen = RECT { left: x, top: y, right: x2, bottom: y2 };
                st.areas.push(ScreenArea { work: RECT { left, top, right, bottom }, screen });
            }
        }
    }
    st
}

fn is_explorer_taskbar(hwnd: HWND) -> bool {
    let mut class = [0u16; 64];
    let mut pid = 0u32;
    // SAFETY: Kiểm tra đúng lớp cửa sổ taskbar thuộc `explorer.exe`.
    unsafe {
        let n = GetClassNameW(hwnd, &mut class) as usize;
        let name = String::from_utf16_lossy(&class[..n]);
        if name != "Shell_TrayWnd" && name != "Shell_SecondaryTrayWnd" {
            return false;
        }
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return false;
        }
        let Ok(proc_h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            proc_h,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(proc_h);
        ok && String::from_utf16_lossy(&buf[..len as usize])
            .rsplit('\\')
            .next()
            .is_some_and(|f| f.eq_ignore_ascii_case("explorer.exe"))
    }
}

fn find_taskbars() -> Vec<HWND> {
    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if is_explorer_taskbar(hwnd) {
            // SAFETY: `lparam` trỏ tới `Vec<HWND>` sống trong `find_taskbars`.
            unsafe { (*(lparam.0 as *mut Vec<HWND>)).push(hwnd) };
        }
        BOOL(1)
    }
    let mut out = Vec::new();
    // SAFETY: `EnumWindows` chạy đồng bộ.
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM((&raw mut out) as isize));
    }
    out
}

/// Taskbar chính của Explorer, nơi giữ khay hệ thống thật.
pub(crate) fn explorer_tray() -> Option<HWND> {
    find_taskbars().into_iter().find(|&hwnd| {
        let mut class = [0u16; 32];
        // SAFETY: `class` sống trong lời gọi.
        let n = unsafe { GetClassNameW(hwnd, &mut class) } as usize;
        String::from_utf16_lossy(&class[..n]) == "Shell_TrayWnd"
    })
}

fn explorer_pid(bars: &[HWND]) -> u32 {
    let mut pid = 0u32;
    if let Some(&first) = bars.first() {
        // SAFETY: `first` là `HWND` taskbar vừa xác minh.
        unsafe {
            GetWindowThreadProcessId(first, Some(&mut pid));
        }
    }
    pid
}

/// Explorer có đang mở menu (không tính chú thích nhỏ) hay không.
fn explorer_menu_open(pid: u32) -> bool {
    unsafe extern "system" fn find(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` trỏ tới cặp `(pid, kết quả)` sống trong lượt duyệt đồng bộ.
        unsafe {
            let (pid, found) = &mut *(lparam.0 as *mut (u32, bool));
            let (mut owner, mut r) = (0u32, RECT::default());
            GetWindowThreadProcessId(hwnd, Some(&mut owner));
            let class = || crate::shell_ui::class_of(hwnd);
            *found = owner == *pid
                && IsWindowVisible(hwnd).as_bool()
                && GetWindowRect(hwnd, &mut r).is_ok()
                && r.bottom - r.top > MENU_MIN_H
                && matches!(class().as_str(), "Xaml_WindowedPopupClass" | "#32768");
            BOOL(i32::from(!*found))
        }
    }
    let mut query = (pid, false);
    // SAFETY: `EnumWindows` chạy đồng bộ; dừng sớm khi đã thấy.
    unsafe {
        let _ = EnumWindows(Some(find), LPARAM((&raw mut query) as isize));
    }
    query.1
}

fn hide_verified(hwnd: HWND) {
    // SAFETY: Bên gọi đã xác minh `hwnd` là taskbar của `explorer.exe`.
    // Ưu tiên `SWP_HIDEWINDOW | SWP_NOACTIVATE` để không làm mất focus Start menu khi ẩn lại.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return;
        }
        let flags = SWP_HIDEWINDOW | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER;
        // Kiểu `Async`: Explorer đang bận không được làm đứng thanh.
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, flags | SWP_ASYNCWINDOWPOS);
        let _ = ShowWindowAsync(hwnd, SW_HIDE);
    }
}

fn current_areas() -> Vec<ScreenArea> {
    unsafe extern "system" fn collect(hmon: HMONITOR, _: HDC, _: *mut RECT, lparam: LPARAM) -> BOOL {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `hmon` và `lparam` hợp lệ trong lượt duyệt đồng bộ.
        unsafe {
            if GetMonitorInfoW(hmon, &mut info).as_bool() {
                (*(lparam.0 as *mut Vec<ScreenArea>)).push(ScreenArea { work: info.rcWork, screen: info.rcMonitor });
            }
        }
        BOOL(1)
    }
    let mut out = Vec::new();
    // SAFETY: `EnumDisplayMonitors` chạy đồng bộ.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(collect), LPARAM((&raw mut out) as isize));
    }
    out
}

/// `None` khi Explorer không trả lời. `ABM_GETSTATE` lúc đó cũng cho 0, giống hệt "không tự ẩn", nên phải hỏi
/// thêm một câu mà trả lời được thì luôn khác 0.
fn get_autohide() -> Option<bool> {
    let ask = |msg| {
        let mut d = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, ..Default::default() };
        // SAFETY: `d.cbSize` hợp lệ.
        unsafe { SHAppBarMessage(msg, &mut d) }
    };
    let answers = || ask(ABM_GETTASKBARPOS) != 0;
    let state = answers().then(|| ask(ABM_GETSTATE))?;
    answers().then_some(state & ABS_AUTOHIDE as usize != 0)
}

fn set_autohide(on: bool) {
    if get_autohide() == Some(on) {
        return;
    }
    let Some(primary) = explorer_tray() else {
        return;
    };
    let mut d = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: primary,
        lParam: LPARAM(if on { ABS_AUTOHIDE as isize } else { 0 }),
        ..Default::default()
    };
    // SAFETY: `d.cbSize` và `d.hWnd` hợp lệ.
    unsafe {
        let _ = SHAppBarMessage(ABM_SETSTATE, &mut d);
    }
}

/// Báo luồng theo dõi và tiến trình canh chừng dừng lại, dù chúng thuộc thanh nào.
fn signal_stop() {
    // SAFETY: Event mở được thì báo hiệu rồi đóng ngay.
    unsafe {
        if let Ok(ev) = OpenEventW(EVENT_MODIFY_STATE, false, STOP_EVENT_NAME) {
            let _ = SetEvent(ev);
            let _ = CloseHandle(ev);
        }
    }
}

/// Chờ `ready` trong tối đa `limit`.
fn wait_until(limit: Duration, ready: impl Fn() -> bool) -> bool {
    let end = Instant::now() + limit;
    while !ready() {
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// Lúc đăng nhập hoặc khi được mở lại sau sự cố, thanh có thể lên trước Explorer. Chưa có taskbar thì chưa biết
/// người dùng có bật tự ẩn hay không, nên phải chờ rồi mới lưu. Explorer tạo taskbar trước desktop một lúc; trong
/// lúc đó ẩn luôn để nó không kịp hiện ra.
pub fn wait_for_explorer() {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        // Hỏi theo tên lớp trước cho nhẹ: lúc đăng nhập máy đang bận nhất, đừng duyệt mọi cửa sổ khi chưa có gì.
        // SAFETY: Tên lớp là chuỗi tĩnh kết thúc bằng 0.
        let any = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.is_ok();
        let bars = if any { find_taskbars() } else { Vec::new() };
        // SAFETY: Chỉ đọc cửa sổ desktop của phiên này.
        let desktop = !unsafe { GetShellWindow() }.is_invalid();
        if (desktop && !bars.is_empty()) || Instant::now() >= end {
            return;
        }
        bars.into_iter().for_each(hide_verified);
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// Đối số cho thanh biết nó được mở lúc đăng nhập, nên việc chưa gấp thì để sau.
pub const EARLY_ARG: &str = "--early";

/// `--logon`: tác vụ đăng nhập mở thanh rồi xong việc ngay, để thanh không phải là phần đang chạy của tác vụ.
pub fn open_at_logon() -> bool {
    spawn_self(&[EARLY_ARG])
}

/// Khôi phục hoàn toàn taskbar Windows từ `guard.state` (an toàn khi gọi lúc không ẩn).
pub fn restore_now() {
    signal_stop();
    let path = state_path();
    let saved = path.as_deref().filter(|p| p.exists()).map(load_state);
    if saved.is_some() && !wait_until(EXPLORER_WAIT, || explorer_tray().is_some()) {
        // Không có Explorer để trả; giữ bản lưu cho lần chạy sau.
        return;
    }

    for hwnd in find_taskbars() {
        // SAFETY: Hiện lại taskbar Windows mà không cướp focus.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNA);
        }
    }

    // Tắt tự ẩn khi taskbar chưa trượt ra xong có thể khiến Explorer để nó trống trơn.
    std::thread::sleep(SHOW_SETTLE);
    if let Some(st) = saved {
        // Explorer đang bận có thể bỏ qua lần đặt đầu.
        let done = wait_until(EXPLORER_WAIT, || {
            set_autohide(st.autohide);
            get_autohide() == Some(st.autohide)
        });
        let now = current_areas();
        let fits = |a: &ScreenArea| now.iter().any(|n| n.screen == a.screen);
        for mut area in st.areas.into_iter().filter(fits).map(|a| a.work) {
            // SAFETY: Khôi phục vùng làm việc gốc của từng màn hình.
            unsafe {
                let _ = SystemParametersInfoW(
                    SPI_SETWORKAREA,
                    0,
                    Some((&raw mut area).cast()),
                    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
                );
            }
        }
        if !done {
            // Giữ bản lưu để `--restore` hay lần chạy sau trả nốt.
            return;
        }
    }

    if let Some(p) = path {
        let _ = fs::remove_file(p);
    }
}

/// Lệnh `--restore`. Thanh đang chạy thì bảo nó tự thoát và trả lại taskbar, vì nó sẽ ẩn taskbar lại ngay.
pub fn restore_command(bar_class: PCWSTR) {
    // SAFETY: Chỉ tìm cửa sổ theo lớp và gửi thông điệp đóng không chặn.
    unsafe {
        if let Ok(bar) = FindWindowW(bar_class, None) {
            let _ = PostMessageW(Some(bar), WM_CLOSE, WPARAM(0), LPARAM(0));
            for _ in 0..50 {
                std::thread::sleep(Duration::from_millis(100));
                if !IsWindow(Some(bar)).as_bool() {
                    return;
                }
            }
        }
    }
    restore_now();
}

fn spawn_self(args: &[&str]) -> bool {
    let run = |exe: PathBuf| {
        let quiet = Stdio::null;
        Command::new(exe).args(args).stdin(quiet()).stdout(quiet()).stderr(quiet()).spawn()
    };
    std::env::current_exe().and_then(run).is_ok()
}

/// `--guard <pid> <n>`: mở tiến trình canh thật rồi thoát ngay. Tiến trình canh nhờ vậy không còn là con của
/// thanh, và không chết theo khi người dùng chọn "End process tree".
pub fn run_guard(bar_pid: u32, retries: u32) -> i32 {
    i32::from(!spawn_self(&["--watch", &bar_pid.to_string(), &retries.to_string()]))
}

/// Mã thoát mà Task Manager đặt khi người dùng chọn "End task".
const ENDED_BY_USER: u32 = 1;

/// Số lần mở lại sau khi thanh chết đột ngột. `None` là nên trả taskbar gốc: người dùng tự tắt thanh, hoặc nó đã
/// chết quá nhiều lần.
fn next_retry(exit_code: u32, retries: u32, lived: Duration) -> Option<u32> {
    if exit_code == ENDED_BY_USER {
        return None;
    }
    let recent = if lived >= RETRY_WINDOW { 0 } else { retries };
    (recent < MAX_RETRIES).then_some(recent + 1)
}

/// `--watch <pid> <n>`: thanh thoát bình thường thì thôi, gặp lỗi mà chết thì mở lại nó. Taskbar gốc vẫn ẩn trong
/// lúc đó và chỉ hiện lại khi không mở lại được.
pub fn watch_bar(bar_pid: u32, retries: u32) -> i32 {
    let began = Instant::now();
    // SAFETY: Mở sự kiện dừng và handle của thanh để chờ đồng thời, đóng cả hai khi xong.
    let (stopped, exit_code) = unsafe {
        let Ok(stop) = CreateEventW(None, true, false, STOP_EVENT_NAME) else {
            return 1;
        };
        // Không mở được là thanh đã chết trước khi kịp canh: coi như người dùng tắt, trả taskbar cho chắc.
        let mut code = ENDED_BY_USER;
        if let Ok(bar) = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, bar_pid) {
            let _ = WaitForMultipleObjects(&[stop, bar], false, INFINITE);
            let _ = GetExitCodeProcess(bar, &mut code);
            let _ = CloseHandle(bar);
        }
        let stopped = WaitForSingleObject(stop, 0) == WAIT_OBJECT_0;
        let _ = CloseHandle(stop);
        (stopped, code)
    };
    // Thanh đã trả taskbar thì cũng đã xoá bản lưu.
    if stopped || !state_path().is_some_and(|p| p.exists()) {
        return 0;
    }
    let reopened = next_retry(exit_code, retries, began.elapsed()).is_some_and(|n| spawn_self(&["--retry", &n.to_string()]));
    if !reopened {
        restore_now();
    }
    0
}

unsafe extern "system" fn on_explorer_shown(
    _: HWINEVENTHOOK,
    _: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _: u32,
    _: u32,
) {
    // SAFETY: Chỉ kiểm tra nhanh trạng thái hiển thị; không ẩn đồng bộ bên trong callback hook.
    if id_object == OBJID_WINDOW.0 && id_child == 0 && unsafe { IsWindowVisible(hwnd).as_bool() } && is_explorer_taskbar(hwnd) {
        SHOWN.with_borrow_mut(|list| list.push(hwnd));
    }
}

/// Nghe Explorer cho hiện cửa sổ, và biết khi nào nó tắt.
struct ExplorerWatch {
    hooks: Vec<HWINEVENTHOOK>,
    /// `None` khi chưa có Explorer: khi đó nghe mọi tiến trình để bắt được taskbar mới ngay lúc nó hiện.
    process: Option<HANDLE>,
}

impl ExplorerWatch {
    fn new() -> Self {
        let mut pid = 0u32;
        if let Some(tray) = explorer_tray() {
            // SAFETY: `tray` là taskbar vừa xác minh.
            unsafe { GetWindowThreadProcessId(tray, Some(&mut pid)) };
        }
        // SAFETY: Chỉ xin quyền chờ tiến trình kết thúc; đóng trong `Drop`.
        let process = (pid != 0).then(|| unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.ok()).flatten();
        let scope = if process.is_some() { pid } else { 0 };
        let listen = |event| {
            let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            // SAFETY: Callback tĩnh chạy trên chính luồng này; gỡ trong `Drop`.
            unsafe { SetWinEventHook(event, event, None, Some(on_explorer_shown), scope, 0, flags) }
        };
        // Win+T, Win+B và lúc thoát toàn màn hình có thể đưa taskbar ra mà không báo "hiện".
        let events = [EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND];
        Self { hooks: events.map(listen).into_iter().filter(|h| !h.0.is_null()).collect(), process }
    }
}

impl Drop for ExplorerWatch {
    fn drop(&mut self) {
        // SAFETY: Gỡ đúng các hook và handle do `new` tạo, trên cùng luồng.
        unsafe {
            for h in self.hooks.drain(..) {
                let _ = UnhookWinEvent(h);
            }
            if let Some(p) = self.process.take() {
                let _ = CloseHandle(p);
            }
        }
    }
}

/// Ẩn những taskbar trong `bars` đang hiện. Thanh nào vừa ẩn mà lại hiện thì chờ hết `REHIDE_COOLDOWN` để không giằng co với
/// Explorer; trả về lúc cần xem lại.
fn hide_visible(bars: Vec<HWND>, last: &mut HashMap<isize, Instant>) -> Option<Instant> {
    let now = Instant::now();
    let mut again: Option<Instant> = None;
    for hwnd in bars {
        // SAFETY: Đọc trạng thái hiển thị của taskbar đã xác minh.
        if !unsafe { IsWindowVisible(hwnd).as_bool() } {
            continue;
        }
        let key = hwnd.0 as isize;
        match last.get(&key).map(|&at| at + REHIDE_COOLDOWN).filter(|&due| due > now) {
            Some(due) => again = Some(again.map_or(due, |cur| cur.min(due))),
            None => {
                hide_verified(hwnd);
                last.insert(key, now);
            }
        }
    }
    again
}

/// Vòng lặp của luồng theo dõi. Không phụ thuộc luồng giao diện: thanh bận vẽ hay mở bảng thì taskbar gốc vẫn bị
/// ẩn ngay. Luồng này không gửi tin đồng bộ cho cửa sổ nào nên luồng giao diện chờ nó dừng được.
fn keep_hidden(stop: HANDLE, notify: HWND, ready: &mpsc::Sender<()>) {
    let mut msg = MSG::default();
    // SAFETY: Tạo hàng đợi tin của luồng này trước khi luồng khác gửi tới.
    unsafe {
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
    }
    let mut watch = ExplorerWatch::new();
    let mut last = HashMap::new();
    let mut again = hide_visible(find_taskbars(), &mut last);
    let _ = ready.send(());
    loop {
        let handles: Vec<HANDLE> = std::iter::once(stop).chain(watch.process).collect();
        let wait_ms = again.map_or(INFINITE, |at| at.saturating_duration_since(Instant::now()).as_millis() as u32 + 1);
        // SAFETY: Mọi handle còn mở suốt lời gọi.
        let woke = unsafe { MsgWaitForMultipleObjects(Some(&handles), false, wait_ms, QS_ALLINPUT) };
        if woke == WAIT_OBJECT_0 || woke == WAIT_FAILED {
            return;
        }
        let mut look = false;
        if handles.len() == 2 && woke.0 == WAIT_OBJECT_0.0 + 1 {
            // Explorer vừa tắt: nghe mọi tiến trình cho tới khi có taskbar mới.
            watch.process.take().map(|p| {
                // SAFETY: Handle của chính `watch`, đã lấy ra nên không bị đóng lần nữa.
                unsafe { CloseHandle(p) }
            });
            watch = ExplorerWatch::new();
            last.clear();
            look = true;
        }
        // SAFETY: Chỉ đọc và phát tin của luồng này; callback của hook chạy trong lúc đó.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                look |= msg.message == THREAD_LOOK;
                DispatchMessageW(&msg);
            }
        }
        look |= again.is_some_and(|at| at <= Instant::now());
        let shown = SHOWN.take();
        if look || !shown.is_empty() {
            // Thanh vừa báo hiện thì ẩn thẳng, khỏi duyệt mọi cửa sổ.
            let next = hide_visible(if look { find_taskbars() } else { shown }, &mut last);
            again = next.or(again.filter(|_| !look));
            if watch.process.is_none() && explorer_tray().is_some() {
                watch = ExplorerWatch::new();
            }
            // SAFETY: Không chặn; luồng giao diện lo phần focus và bảng Search.
            unsafe {
                let _ = PostMessageW(Some(notify), WM_APP_TRAY_SHOWN, WPARAM(0), LPARAM(0));
            }
        }
    }
}

struct Keeper {
    stop: HANDLE,
    thread: JoinHandle<()>,
}

impl Keeper {
    fn start(notify: HWND) -> Option<Self> {
        // SAFETY: Event đặt tên theo phiên, dùng chung với tiến trình canh. Bản cũ còn báo hiệu thì xoá đi.
        let stop = unsafe {
            let ev = CreateEventW(None, true, false, STOP_EVENT_NAME).ok()?;
            let _ = ResetEvent(ev);
            ev
        };
        let (tx, rx) = mpsc::channel();
        let (stop_at, notify_at) = (stop.0 as isize, notify.0 as isize);
        let thread = std::thread::spawn(move || {
            keep_hidden(HANDLE(stop_at as *mut _), HWND(notify_at as *mut _), &tx);
        });
        let _ = rx.recv_timeout(EXPLORER_WAIT);
        Some(Self { stop, thread })
    }

    fn look(&self) {
        // SAFETY: Luồng còn sống vì `self` giữ handle của nó; tin không kèm con trỏ.
        unsafe {
            let _ = PostThreadMessageW(GetThreadId(HANDLE(self.thread.as_raw_handle())), THREAD_LOOK, WPARAM(0), LPARAM(0));
        }
    }

    /// Dừng luồng này và tiến trình canh.
    fn finish(self) {
        // SAFETY: Event do `start` tạo, chỉ đóng sau khi luồng dùng nó đã thoát.
        unsafe {
            let _ = SetEvent(self.stop);
            let _ = self.thread.join();
            let _ = CloseHandle(self.stop);
        }
    }
}

pub struct TaskbarHider {
    hidden: bool,
    notify_hwnd: HWND,
    /// Số lần thanh vừa được mở lại sau sự cố, để tiến trình canh biết lúc nào nên thôi.
    retries: u32,
    keeper: Option<Keeper>,
    /// Lúc taskbar đang ẩn bắt đầu giữ focus mà không mở menu nào.
    focus_stuck: Option<Instant>,
    /// Lúc thanh nhận focus để mở một bảng của Windows.
    lent: Option<Instant>,
}

impl TaskbarHider {
    pub fn new(notify_hwnd: HWND, retries: u32) -> Self {
        Self {
            hidden: false,
            notify_hwnd,
            retries,
            keeper: None,
            focus_stuck: None,
            lent: None,
        }
    }

    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    pub fn set_hidden(&mut self, hide: bool) {
        if self.hidden == hide {
            return;
        }
        if hide {
            self.hide();
        } else {
            self.restore();
        }
    }

    /// Explorer vừa khởi động lại, đổi màn hình hoặc máy vừa thức dậy: Windows có thể đã đặt lại chế độ tự ẩn hay
    /// dựng lại taskbar mà không báo.
    pub fn renew(&self) {
        if self.hidden {
            set_autohide(true);
            if let Some(k) = &self.keeper {
                k.look();
            }
        }
    }

    /// Lấy lại focus nếu taskbar đang ẩn giữ nó. Trả về `Some(ms)` nếu cần gọi lại.
    pub fn ensure_hidden(&mut self) -> Option<u32> {
        if self.hidden { self.release_focus(Instant::now()) } else { None }
    }

    /// Gọi ngay trước khi mở một bảng của Windows. Ứng dụng quyền quản trị đang ở trước thì thanh nhận
    /// focus thay nó, nếu không Windows chặn lệnh mở. Trả về nhịp cần gọi `ensure_hidden` để trả focus.
    pub fn lend_focus(&mut self) -> Option<u32> {
        if !self.hidden || !crate::apps::foreground_is_elevated() {
            return None;
        }
        // SAFETY: Cửa sổ của chính ta; người dùng vừa bấm vào nó nên Windows cho phép.
        let taken = unsafe { SetForegroundWindow(self.notify_hwnd) }.as_bool();
        self.lent = taken.then(Instant::now);
        taken.then_some(FOCUS_POLL_MS)
    }

    /// Bảng đã đóng, hoặc không mở được, mà focus còn ở thanh thì trả lại cho ứng dụng.
    fn return_lent_focus(&mut self, fg: HWND, now: Instant) -> Option<u32> {
        let since = self.lent?;
        if fg == self.notify_hwnd {
            if now.duration_since(since) >= OPEN_WAIT {
                self.lent = None;
                crate::apps::focus_last_window();
                return None;
            }
        } else if crate::shell_ui::is_shell_class(&crate::shell_ui::class_of(fg)) {
            // Bảng đã mở: khi nó đóng thì trả ngay.
            self.lent = now.checked_sub(OPEN_WAIT);
        } else if !fg.is_invalid() {
            self.lent = None;
            return None;
        }
        Some(FOCUS_POLL_MS)
    }

    /// `Win+X`, `Win+B`, `Win+T` đưa focus vào taskbar gốc. Khi nó ẩn, phím gõ tiếp theo rơi vào khoảng
    /// không, nên menu đóng xong thì trả focus về cửa sổ trước đó.
    fn release_focus(&mut self, now: Instant) -> Option<u32> {
        // SAFETY: Chỉ truy vấn cửa sổ foreground.
        let fg = unsafe { GetForegroundWindow() };
        if fg.is_invalid() || !is_explorer_taskbar(fg) {
            self.focus_stuck = None;
            return self.return_lent_focus(fg, now);
        }
        if explorer_menu_open(explorer_pid(&[fg])) {
            // Menu đóng là trả focus ngay, không cần chờ thêm.
            self.focus_stuck = now.checked_sub(FOCUS_GRACE);
            return Some(FOCUS_POLL_MS);
        }
        let since = *self.focus_stuck.get_or_insert(now);
        if now.duration_since(since) >= FOCUS_GRACE {
            self.focus_stuck = None;
            crate::apps::focus_last_window();
            return None;
        }
        Some(FOCUS_POLL_MS)
    }

    fn hide(&mut self) {
        let Some(path) = state_path() else {
            return;
        };
        // Ẩn trước mọi việc khác: Explorer mới mở có thể trả lời chậm. Sau đó mới bật tự ẩn, để taskbar không kịp
        // trượt ra trượt vào trước mắt người dùng.
        self.keeper = Keeper::start(self.notify_hwnd);
        if !path.exists() {
            wait_until(EXPLORER_WAIT, || get_autohide().is_some());
            let st = SavedState {
                autohide: get_autohide().unwrap_or(false),
                areas: current_areas(),
            };
            if save_state(&path, &st).is_err() {
                self.let_go();
                restore_now();
                return;
            }
        }

        spawn_self(&["--guard", &std::process::id().to_string(), &self.retries.to_string()]);
        set_autohide(true);
        self.hidden = true;
    }

    /// Dừng mọi việc đang làm với taskbar gốc.
    fn let_go(&mut self) {
        self.hidden = false;
        if let Some(k) = self.keeper.take() {
            k.finish();
        }
    }

    pub fn restore(&mut self) {
        // Lúc thoát được gọi nhiều lần; lần sau không còn bản lưu để biết người dùng có bật tự ẩn hay không.
        if self.hidden {
            self.let_go();
            restore_now();
        }
    }

    /// Tắt máy khi thanh khởi động cùng Windows: để nguyên chế độ tự ẩn và bản lưu. Lần đăng nhập sau Windows mở
    /// các ứng dụng khởi động lần lượt, thanh có thể phải chờ hơn mười giây, và trong lúc đó taskbar gốc
    /// không nằm sẵn trên màn hình.
    pub fn leave_for_next_logon(&mut self) {
        if self.hidden {
            self.let_go();
        }
    }
}

impl Drop for TaskbarHider {
    fn drop(&mut self) {
        self.restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopening_stops_after_repeated_crashes() {
        let quick = Duration::from_secs(2);
        let crash = 0xC000_0409;
        assert_eq!(next_retry(crash, 0, quick), Some(1));
        assert_eq!(next_retry(crash, 2, quick), Some(3));
        assert_eq!(next_retry(crash, 3, quick), None);
        // Chạy ổn một lúc rồi mới chết thì tính lại từ đầu.
        assert_eq!(next_retry(crash, 3, RETRY_WINDOW), Some(1));
        // "End task" là ý người dùng, không mở lại.
        assert_eq!(next_retry(ENDED_BY_USER, 0, RETRY_WINDOW), None);
    }

    #[test]
    fn saved_state_round_trips_and_ignores_old_areas() {
        let path = std::env::temp_dir().join(format!("taskbarui-test-{}.state", std::process::id()));
        let screen = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let st = SavedState { autohide: true, areas: vec![ScreenArea { work: RECT { bottom: 1032, ..screen }, screen }] };
        save_state(&path, &st).unwrap();
        assert_eq!(load_state(&path), st);
        fs::write(&path, "autohide=1\narea=0,0,1920,1032\n").unwrap();
        assert_eq!(load_state(&path), SavedState { autohide: true, areas: Vec::new() });
        fs::remove_file(&path).unwrap();
    }
}
