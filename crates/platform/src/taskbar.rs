//! Ẩn taskbar Windows an toàn kèm bản lưu `guard.state`, lệnh `--restore`, tiến trình canh chừng
//! (`--guard <pid>`) và hook `EVENT_OBJECT_SHOW` để chặn Explorer tự hiện lại taskbar khi mở Start.

use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::mem::size_of;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, RECT, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, OpenProcess,
    PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    QueryFullProcessImageNameW, SYNCHRONIZATION_SYNCHRONIZE, SetEvent, WaitForMultipleObjects,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::{
    ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, FOLDERID_LocalAppData, KF_FLAG_DEFAULT,
    SHAppBarMessage, SHGetKnownFolderPath,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EnumWindows, FindWindowW, GetClassNameW, GetForegroundWindow, GetWindowRect, SetForegroundWindow,
    GetWindowThreadProcessId, IsWindow, IsWindowVisible, OBJID_WINDOW, PostMessageW, SPI_SETWORKAREA,
    SW_HIDE, SW_SHOWNA, SWP_ASYNCWINDOWPOS, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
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

thread_local! {
    static NOTIFY_HWND: Cell<isize> = const { Cell::new(0) };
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

fn get_autohide() -> bool {
    let mut d = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        ..Default::default()
    };
    // SAFETY: `d.cbSize` hợp lệ.
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut d) & ABS_AUTOHIDE as usize != 0 }
}

fn set_autohide(on: bool) {
    let Some(primary) = find_taskbars().into_iter().next() else {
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

/// Khôi phục hoàn toàn taskbar Windows từ `guard.state` (an toàn khi gọi lúc không ẩn).
pub fn restore_now() {
    if let Ok(ev) =
        // SAFETY: Báo hiệu dừng tiến trình canh chừng nếu đang chạy.
        unsafe { OpenEventW(EVENT_MODIFY_STATE, false, STOP_EVENT_NAME) }
    {
        // SAFETY: Event handle hợp lệ vừa mở.
        unsafe {
            let _ = SetEvent(ev);
            let _ = CloseHandle(ev);
        }
    }

    let path = state_path();
    let saved = path.as_deref().filter(|p| p.exists()).map(load_state);

    for hwnd in find_taskbars() {
        // SAFETY: Hiện lại taskbar Windows mà không cướp focus.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNA);
        }
    }

    // Tắt tự ẩn khi taskbar chưa trượt ra xong có thể khiến Explorer để nó trống trơn.
    std::thread::sleep(SHOW_SETTLE);
    if let Some(st) = saved {
        set_autohide(st.autohide);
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

/// Chạy ở chế độ tiến trình canh chừng (`--guard <parent_pid>`).
pub fn run_guard(parent_pid: u32) -> i32 {
    // SAFETY: Mở sự kiện dừng và handle tiến trình cha để chờ đồng thời.
    unsafe {
        let Ok(stop_ev) = CreateEventW(None, true, false, STOP_EVENT_NAME) else {
            return 1;
        };
        let Ok(parent) = OpenProcess(PROCESS_SYNCHRONIZE, false, parent_pid) else {
            let _ = CloseHandle(stop_ev);
            restore_now();
            return 0;
        };
        let handles = [stop_ev, parent];
        let wait = WaitForMultipleObjects(&handles, false, INFINITE);
        let _ = CloseHandle(parent);
        let _ = CloseHandle(stop_ev);
        if wait != WAIT_OBJECT_0 {
            restore_now();
        }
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
    if id_object != OBJID_WINDOW.0 || id_child != 0 {
        return;
    }
    // SAFETY: Chỉ kiểm tra nhanh trạng thái hiển thị; không ẩn đồng bộ bên trong callback hook.
    let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
    if visible && is_explorer_taskbar(hwnd) {
        let target = NOTIFY_HWND.get();
        if target != 0 {
            // SAFETY: `PostMessageW` không chặn Explorer.
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(target as *mut _)),
                    WM_APP_TRAY_SHOWN,
                    WPARAM(hwnd.0 as usize),
                    LPARAM(0),
                );
            }
        }
    }
}

pub struct TaskbarHider {
    hidden: bool,
    notify_hwnd: HWND,
    stop_event: Option<HANDLE>,
    _guard_child: Option<Child>,
    hooks: Vec<HWINEVENTHOOK>,
    last_hide: HashMap<isize, Instant>,
    /// Lúc taskbar đang ẩn bắt đầu giữ focus mà không mở menu nào.
    focus_stuck: Option<Instant>,
    /// Lúc thanh nhận focus để mở một bảng của Windows.
    lent: Option<Instant>,
}

impl TaskbarHider {
    pub fn new(notify_hwnd: HWND) -> Self {
        Self {
            hidden: false,
            notify_hwnd,
            stop_event: None,
            _guard_child: None,
            hooks: Vec::new(),
            last_hide: HashMap::new(),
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

    /// Explorer vừa khởi động lại: taskbar của nó là cửa sổ mới, thuộc tiến trình mới.
    pub fn explorer_restarted(&mut self) {
        if self.hidden {
            self.last_hide.clear();
            self.cover(&find_taskbars());
        }
    }

    fn cover(&mut self, bars: &[HWND]) {
        self.install_hooks(bars);
        set_autohide(true);
        for &hwnd in bars {
            hide_verified(hwnd);
            self.last_hide.insert(hwnd.0 as isize, Instant::now());
        }
    }

    /// Ẩn lại ngay nếu Explorer tự cho hiện taskbar (ví dụ khi mở Start menu trên Windows 11).
    /// Đồng thời lấy lại focus nếu taskbar đang ẩn giữ nó.
    /// Trả về `Some(ms)` nếu cần gọi lại: còn thanh đang chờ ẩn, hoặc focus đang ở taskbar ẩn.
    pub fn ensure_hidden(&mut self) -> Option<u32> {
        if !self.hidden {
            return None;
        }
        let now = Instant::now();
        let mut retry_ms = self.release_focus(now);
        for hwnd in find_taskbars() {
            // SAFETY: Đọc trạng thái hiển thị của taskbar đã xác minh.
            let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
            if !visible {
                continue;
            }
            let key = hwnd.0 as isize;
            if let Some(&prev) = self.last_hide.get(&key) {
                let elapsed = now.duration_since(prev);
                if elapsed < REHIDE_COOLDOWN {
                    let wait = (REHIDE_COOLDOWN - elapsed).as_millis().max(1) as u32;
                    retry_ms = Some(retry_ms.map_or(wait, |cur| cur.min(wait)));
                    continue;
                }
            }
            hide_verified(hwnd);
            self.last_hide.insert(key, now);
        }
        retry_ms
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

    fn install_hooks(&mut self, bars: &[HWND]) {
        self.remove_hooks();
        NOTIFY_HWND.set(self.notify_hwnd.0 as isize);
        let pid = explorer_pid(bars);
        for event in [EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED] {
            // SAFETY: Hook chỉ lắng nghe `explorer.exe` (hoặc toàn cục nếu chưa lấy được PID),
            // gỡ sạch trong `remove_hooks` / `Drop`.
            let h = unsafe {
                SetWinEventHook(
                    event,
                    event,
                    None,
                    Some(on_explorer_shown),
                    pid,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                )
            };
            if !h.0.is_null() {
                self.hooks.push(h);
            }
        }
    }

    fn remove_hooks(&mut self) {
        NOTIFY_HWND.set(0);
        for h in self.hooks.drain(..) {
            // SAFETY: Gỡ đúng handle do `SetWinEventHook` tạo.
            unsafe {
                let _ = UnhookWinEvent(h);
            }
        }
    }

    fn hide(&mut self) {
        let Some(path) = state_path() else {
            return;
        };
        if !path.exists() {
            let st = SavedState {
                autohide: get_autohide(),
                areas: current_areas(),
            };
            if save_state(&path, &st).is_err() {
                return;
            }
        }

        // SAFETY: Event đặt tên cục bộ theo phiên người dùng hiện tại.
        let stop_ev = unsafe { CreateEventW(None, true, false, STOP_EVENT_NAME) }.ok();
        let guard_child = std::env::current_exe().ok().and_then(|exe| {
            Command::new(exe)
                .arg("--guard")
                .arg(std::process::id().to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok()
        });
        self.stop_event = stop_ev;
        self._guard_child = guard_child;

        self.cover(&find_taskbars());
        self.hidden = true;
    }

    pub fn restore(&mut self) {
        // Lúc thoát được gọi nhiều lần; lần sau không còn bản lưu để biết người dùng có bật tự ẩn hay không.
        if !self.hidden {
            return;
        }
        self.remove_hooks();
        self.last_hide.clear();
        if let Some(ev) = self.stop_event.take() {
            // SAFETY: Báo hiệu guard thoát sạch.
            unsafe {
                let _ = SetEvent(ev);
                let _ = CloseHandle(ev);
            }
        }
        if let Ok(ev) =
            // SAFETY: Phòng hờ handle dừng tạo từ phiên trước.
            unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE | EVENT_MODIFY_STATE, false, STOP_EVENT_NAME) }
        {
            // SAFETY: Handle hợp lệ vừa mở.
            unsafe {
                let _ = SetEvent(ev);
                let _ = CloseHandle(ev);
            }
        }
        self._guard_child = None;
        restore_now();
        self.hidden = false;
    }
}

impl Drop for TaskbarHider {
    fn drop(&mut self) {
        if self.hidden {
            self.restore();
        } else {
            self.remove_hooks();
        }
    }
}
