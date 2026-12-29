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
    EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EnumWindows, GetClassNameW,
    GetWindowThreadProcessId, IsWindowVisible, OBJID_WINDOW, PostMessageW, SPI_SETWORKAREA,
    SW_HIDE, SW_SHOWNA, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetWindowPos, ShowWindow, SystemParametersInfoW,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP,
};
use windows::core::{BOOL, PCWSTR, PWSTR, w};

const SHOW_SETTLE: Duration = Duration::from_millis(400);
const STOP_EVENT_NAME: PCWSTR = w!("Local\\TaskbarUI.Guard.Stop");
/// Tin nhắn báo `Shell_TrayWnd`/`Shell_SecondaryTrayWnd` vừa bị Windows cho hiện lại.
pub const WM_APP_TRAY_SHOWN: u32 = WM_APP + 4;
const REHIDE_COOLDOWN: Duration = Duration::from_millis(32);

thread_local! {
    static NOTIFY_HWND: Cell<isize> = const { Cell::new(0) };
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct SavedState {
    autohide: bool,
    work_areas: Vec<RECT>,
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
    for r in &st.work_areas {
        text.push_str(&format!("area={},{},{},{}\n", r.left, r.top, r.right, r.bottom));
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
            if nums.len() == 4 && nums[0] < nums[2] && nums[1] < nums[3] {
                st.work_areas.push(RECT {
                    left: nums[0],
                    top: nums[1],
                    right: nums[2],
                    bottom: nums[3],
                });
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

fn hide_verified(hwnd: HWND) {
    // SAFETY: Bên gọi đã xác minh `hwnd` là taskbar của `explorer.exe`.
    // Ưu tiên `SWP_HIDEWINDOW | SWP_NOACTIVATE` để không làm mất focus Start menu khi ẩn lại.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return;
        }
        let flags = SWP_HIDEWINDOW | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER;
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, flags);
        if IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

fn current_work_areas() -> Vec<RECT> {
    unsafe extern "system" fn collect(hmon: HMONITOR, _: HDC, _: *mut RECT, lparam: LPARAM) -> BOOL {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `hmon` và `lparam` hợp lệ trong lượt duyệt đồng bộ.
        unsafe {
            if GetMonitorInfoW(hmon, &mut info).as_bool() {
                (*(lparam.0 as *mut Vec<RECT>)).push(info.rcWork);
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
        for mut area in st.work_areas {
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
    } else {
        set_autohide(false);
    }

    if let Some(p) = path {
        let _ = fs::remove_file(p);
    }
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

    /// Ẩn lại ngay nếu Explorer tự cho hiện taskbar (ví dụ khi mở Start menu trên Windows 11).
    /// Trả về `Some(ms)` nếu còn thanh đang hiện nhưng đang trong thời gian chờ 32 ms để hẹn ẩn lại.
    pub fn ensure_hidden(&mut self) -> Option<u32> {
        if !self.hidden {
            return None;
        }
        let now = Instant::now();
        let mut retry_ms: Option<u32> = None;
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
                work_areas: current_work_areas(),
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

        let bars = find_taskbars();
        self.install_hooks(&bars);
        set_autohide(true);
        for hwnd in bars {
            hide_verified(hwnd);
            self.last_hide.insert(hwnd.0 as isize, Instant::now());
        }
        self.hidden = true;
    }

    pub fn restore(&mut self) {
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
