//! Liệt kê cửa sổ đang mở theo sự kiện (`SetWinEventHook`), lọc theo chuẩn taskbar,
//! thao tác cửa sổ, mở Start và kiểm tra chế độ toàn màn hình.

use std::cell::Cell;
use std::mem::size_of;
use std::path::Path;

use taskbar_core::data::{SnapSpot, WindowEntry};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWM_CLOAKED_SHELL, DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, OpenProcessToken, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_D,
    VK_L, VK_LCONTROL, VK_LWIN,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_OBJECT_CLOAKED, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, EVENT_OBJECT_NAMECHANGE,
    EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND,
    EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND, EnumWindows, GA_ROOTOWNER, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetAncestor,
    GetClassNameW, GetForegroundWindow, GetLastActivePopup, GetShellWindow, GetWindow, GetWindowLongW, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, IsWindow,
    IsWindowArranged,
    IsWindowVisible, IsZoomed, OBJID_WINDOW, PostMessageW, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
    SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetForegroundWindow,
    SetWindowPos, ShowWindowAsync, SwitchToThisWindow, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
    WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_CLOSE, WS_CAPTION, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};
use windows::core::{BOOL, HSTRING, PWSTR, w};

use crate::display::MonitorRect;
use crate::{hotkeys, shell_ui};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use crate::icons::IconCache;

pub const WM_APP_APPS_CHANGED: u32 = WM_APP + 2;
pub const WM_APP_RETURN_FOCUS: u32 = WM_APP + 13;

thread_local! {
    static TARGET_HWND: Cell<isize> = const { Cell::new(0) };
    /// Đã gửi `WM_APP_APPS_CHANGED` nhưng chưa quét: gộp chuỗi sự kiện dồn dập thành một lượt quét.
    static NOTIFY_PENDING: Cell<bool> = const { Cell::new(false) };
    /// Cửa sổ foreground gần nhất không thuộc SmallTaskbar, giữ app đang chọn khi menu của thanh nhận focus.
    static LAST_FOREIGN_FG: Cell<isize> = const { Cell::new(0) };
}

pub struct AppWatcher {
    hooks: Vec<HWINEVENTHOOK>,
}

impl AppWatcher {
    /// Cài hook theo sự kiện (không polling!) và gửi `WM_APP_APPS_CHANGED` về `notify_hwnd`.
    pub fn start(notify_hwnd: HWND) -> Self {
        TARGET_HWND.set(notify_hwnd.0 as isize);
        let ranges = [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
            (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
            (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
        ];
        let mut hooks = Vec::with_capacity(ranges.len());
        for (min, max) in ranges {
            // SAFETY: Hook `WINEVENT_OUTOFCONTEXT` chạy trên luồng UI có message loop; gỡ trong `Drop`.
            let h = unsafe {
                SetWinEventHook(
                    min,
                    max,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                )
            };
            if !h.0.is_null() {
                hooks.push(h);
            }
        }
        Self { hooks }
    }
}

impl Drop for AppWatcher {
    fn drop(&mut self) {
        TARGET_HWND.set(0);
        for h in self.hooks.drain(..) {
            // SAFETY: Gỡ đúng handle do `SetWinEventHook` tạo ra.
            unsafe {
                let _ = UnhookWinEvent(h);
            }
        }
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if id_object != OBJID_WINDOW.0 {
        return;
    }
    let target = TARGET_HWND.get();
    if target != 0 && !NOTIFY_PENDING.replace(true) {
        // SAFETY: `PostMessageW` không chặn hook; cửa sổ đóng thì Windows bỏ qua.
        let posted = unsafe {
            PostMessageW(
                Some(HWND(target as *mut _)),
                WM_APP_APPS_CHANGED,
                WPARAM(0),
                LPARAM(0),
            )
        };
        if posted.is_err() {
            NOTIFY_PENDING.set(false);
        }
    }
}

/// Cửa sổ chính đang được dùng: hộp thoại con quy về cửa sổ sở hữu nó.
fn foreground_main_window() -> HWND {
    // SAFETY: Chỉ truy vấn cửa sổ foreground và tiến trình của nó.
    unsafe {
        let fg = GetForegroundWindow();
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        // Taskbar gốc đang ẩn cũng có thể nhận focus (Win+X, Win+B) nhưng không phải ứng dụng.
        if pid == GetCurrentProcessId() || shell_ui::class_of(fg) == "Shell_TrayWnd" {
            return HWND(LAST_FOREIGN_FG.get() as *mut _);
        }
        let root = GetAncestor(fg, GA_ROOTOWNER);
        let main = if root.0.is_null() { fg } else { root };
        if !shell_ui::is_shell_class(&shell_ui::class_of(main)) {
            LAST_FOREIGN_FG.set(main.0 as isize);
        }
        main
    }
}

/// AppUserModelID gắn trên cửa sổ (app Store, PWA, hồ sơ trình duyệt riêng), nếu có.
fn window_aumid(hwnd: HWND) -> Option<String> {
    // SAFETY: Property store đọc từ cửa sổ hiện tại; chuỗi do Shell cấp được giải phóng sau khi sao chép.
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).ok()?;
        let value = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        let raw = PropVariantToStringAlloc(&value).ok()?;
        let id = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        id.filter(|s| !s.is_empty())
    }
}

/// App Store chạy trong vỏ `ApplicationFrameHost.exe` nên đường dẫn exe không nói lên ứng dụng nào.
fn is_frame_host(exe: &str) -> bool {
    Path::new(exe)
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("ApplicationFrameHost.exe"))
}

fn store_app_target(aumid: &str) -> String {
    format!(r"shell:AppsFolder\{aumid}")
}

pub fn enumerate(icons: &mut IconCache, own_hwnds: &[isize]) -> Vec<WindowEntry> {
    struct Ctx<'a> {
        own: &'a [isize],
        shell: HWND,
        fg: HWND,
        list: Vec<(HWND, bool)>,
    }

    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` trỏ tới `Ctx` sống trên stack của `enumerate`.
        let ctx = unsafe { &mut *(lparam.0 as *mut Ctx<'_>) };
        let id = hwnd.0 as isize;
        if ctx.own.contains(&id) || hwnd == ctx.shell {
            return BOOL(1);
        }
        if is_taskbar_window(hwnd) {
            ctx.list.push((hwnd, hwnd == ctx.fg));
        }
        BOOL(1)
    }

    NOTIFY_PENDING.set(false);
    let fg = foreground_main_window();
    // SAFETY: `GetShellWindow` luôn an toàn trên luồng UI.
    let shell = unsafe { GetShellWindow() };
    let mut ctx = Ctx {
        own: own_hwnds,
        shell,
        fg,
        list: Vec::new(),
    };

    // SAFETY: `EnumWindows` duyệt đồng bộ và không giữ con trỏ `ctx`.
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM((&raw mut ctx) as isize));
    }

    let mut live_ids = Vec::with_capacity(ctx.list.len());
    let mut out = Vec::with_capacity(ctx.list.len());
    for (hwnd, active) in ctx.list {
        let title = window_title(hwnd);
        if title.is_empty() {
            continue;
        }
        let exe_path = process_exe_path(hwnd).unwrap_or_default();
        let aumid = window_aumid(hwnd);
        let icon = match &aumid {
            Some(id) if is_frame_host(&exe_path) => icons.get(hwnd, &store_app_target(id)),
            _ => icons.get(hwnd, &exe_path),
        };
        let app_id = match aumid {
            Some(id) => id,
            // Không rõ là app nào thì để riêng từng cửa sổ thay vì gom nhầm.
            None if exe_path.is_empty() || is_frame_host(&exe_path) => format!("hwnd:{}", hwnd.0 as isize),
            None => exe_path.to_lowercase(),
        };
        // SAFETY: `hwnd` vừa lấy từ lượt duyệt cửa sổ hiện tại.
        let minimized = unsafe { IsIconic(hwnd).as_bool() };
        live_ids.push(hwnd.0 as isize);
        out.push(WindowEntry {
            hwnd: hwnd.0 as isize,
            title,
            app_id,
            icon,
            active,
            minimized,
            snap: snap_spot(hwnd, minimized),
        });
    }
    icons.prune(&live_ids);
    out
}

/// Ô Snap Layouts của cửa sổ; cửa sổ thu nhỏ không còn ở ô nào.
fn snap_spot(hwnd: HWND, minimized: bool) -> Option<SnapSpot> {
    let mut r = RECT::default();
    // SAFETY: Chỉ đọc trạng thái cửa sổ; `r` nằm trên stack.
    unsafe {
        if minimized || !IsWindowArranged(hwnd).as_bool() || GetWindowRect(hwnd, &mut r).is_err() {
            return None;
        }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST).0 as isize;
        Some(SnapSpot { monitor, x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top })
    }
}

/// Cửa sổ còn mở nhưng đang ở desktop ảo khác.
pub fn is_on_other_desktop(raw_hwnd: isize) -> bool {
    let hwnd = HWND(raw_hwnd as *mut _);
    // SAFETY: Chỉ đọc thuộc tính cửa sổ; handle đã đóng thì trả về `false`.
    unsafe { IsWindowVisible(hwnd).as_bool() && cloak_of(hwnd) & DWM_CLOAKED_SHELL != 0 }
}

fn cloak_of(hwnd: HWND) -> u32 {
    let mut cloaked = 0u32;
    let size = size_of::<u32>() as u32;
    // SAFETY: Bộ đệm `u32` đúng cỡ của `DWMWA_CLOAKED`.
    unsafe {
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size);
    }
    cloaked
}

fn is_taskbar_window(hwnd: HWND) -> bool {
    // SAFETY: Chỉ đọc thuộc tính cửa sổ từ handle hiện tại.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if ex_style & WS_EX_TOOLWINDOW.0 != 0 {
            return false;
        }
        let owner = GetWindow(hwnd, GW_OWNER).unwrap_or_default();
        if !owner.0.is_null() && (ex_style & WS_EX_APPWINDOW.0 == 0) {
            return false;
        }
        if cloak_of(hwnd) != 0 {
            return false;
        }
        let mut class = [0u16; 64];
        let n = GetClassNameW(hwnd, &mut class) as usize;
        let name = String::from_utf16_lossy(&class[..n]);
        !matches!(
            name.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Windows.UI.Core.CoreWindow"
        )
    }
}

fn window_title(hwnd: HWND) -> String {
    // SAFETY: Đọc tiêu đề vào bộ đệm có kích thước khớp độ dài trả về.
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let n = GetWindowTextW(hwnd, &mut buf) as usize;
        String::from_utf16_lossy(&buf[..n]).trim().to_string()
    }
}

pub(crate) fn process_exe_path(hwnd: HWND) -> Option<String> {
    let mut pid = 0u32;
    // SAFETY: `pid` nằm trên stack.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    exe_path(pid)
}

/// Mã tiến trình đang chạy có tên file `exe` (không phân biệt hoa thường).
pub(crate) fn find_process(exe: &str) -> Option<u32> {
    let mut found = None;
    // SAFETY: Duyệt ảnh chụp danh sách tiến trình rồi đóng handle.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap, &mut entry).is_ok();
        while more && found.is_none() {
            let end = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            let same = String::from_utf16_lossy(&entry.szExeFile[..end]).eq_ignore_ascii_case(exe);
            found = same.then_some(entry.th32ProcessID);
            more = Process32NextW(snap, &mut entry).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    found
}

/// Đường dẫn file chạy của một tiến trình.
pub(crate) fn exe_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    // SAFETY: Handle tiến trình luôn được đóng.
    unsafe {
        let proc_h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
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
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// Tên dễ đọc của một file chạy (`FileDescription`), không có thì lấy tên file.
pub(crate) fn exe_title(path: &str) -> String {
    let stem = std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    file_description(path).filter(|d| !d.is_empty()).unwrap_or(stem)
}

fn file_description(path: &str) -> Option<String> {
    let path = HSTRING::from(path);
    // SAFETY: Mọi con trỏ trả về trỏ vào `block`, đọc xong mới giải phóng.
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return None;
        }
        let mut block = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, block.as_mut_ptr().cast()).ok()?;
        let query = |key: &str| {
            let (mut at, mut len) = (std::ptr::null_mut(), 0u32);
            let found = VerQueryValueW(block.as_ptr().cast(), &HSTRING::from(key), &mut at, &mut len);
            (found.as_bool() && len > 0).then_some((at.cast::<u16>(), len as usize))
        };
        let (lang, _) = query(r"\VarFileInfo\Translation").filter(|&(_, len)| len >= 4)?;
        let key = format!(r"\StringFileInfo\{:04x}{:04x}\FileDescription", *lang, *lang.add(1));
        let (text, len) = query(&key)?;
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        Some(text.trim_matches(['\0', ' ']).to_string())
    }
}

/// Cửa sổ có phủ kín màn hình không. Cửa sổ phóng to bình thường cũng phủ kín khi thanh không giữ chỗ,
/// nhưng nó vẫn còn thanh tiêu đề.
fn covers(hwnd: HWND, mon: MonitorRect) -> bool {
    let mut r = RECT::default();
    // SAFETY: Chỉ đọc khung và kiểu của cửa sổ; `r` nằm trên stack.
    unsafe {
        let titled = GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0;
        if (titled && IsZoomed(hwnd).as_bool()) || GetWindowRect(hwnd, &mut r).is_err() {
            return false;
        }
    }
    r.left <= mon.x && r.top <= mon.y && r.right >= mon.x + mon.w && r.bottom >= mon.y + mon.h
}

fn is_desktop_class(class: &str) -> bool {
    matches!(class, "Progman" | "WorkerW")
}

/// Cửa sổ trên cùng của màn hình `mon` có phủ kín nó không, khi người dùng đang làm việc ở màn hình khác.
fn top_window_covers(mon: MonitorRect) -> bool {
    struct Ctx {
        mon: MonitorRect,
        screen: HMONITOR,
        covered: bool,
    }

    unsafe extern "system" fn look(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` trỏ tới `Ctx` sống trong lượt duyệt đồng bộ; còn lại chỉ đọc trạng thái cửa sổ.
        unsafe {
            let ctx = &mut *(lparam.0 as *mut Ctx);
            if !is_taskbar_window(hwnd) {
                // Hiện màn hình nền (Win+D) đưa nền lên trên mọi cửa sổ.
                let desktop = IsWindowVisible(hwnd).as_bool() && is_desktop_class(&shell_ui::class_of(hwnd));
                return BOOL(i32::from(!desktop));
            }
            if IsIconic(hwnd).as_bool() || MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) != ctx.screen {
                return BOOL(1);
            }
            ctx.covered = covers(hwnd, ctx.mon);
            // Cửa sổ nhỏ luôn nằm trên cùng (video thu nhỏ) không nói lên cửa sổ bên dưới.
            let floating = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
            BOOL(i32::from(!ctx.covered && floating))
        }
    }

    // SAFETY: `EnumWindows` duyệt đồng bộ từ trên xuống và không giữ con trỏ `ctx`.
    unsafe {
        let centre = POINT { x: mon.x + mon.w / 2, y: mon.y + mon.h / 2 };
        let screen = MonitorFromPoint(centre, MONITOR_DEFAULTTONEAREST);
        let mut ctx = Ctx { mon, screen, covered: false };
        let _ = EnumWindows(Some(look), LPARAM((&raw mut ctx) as isize));
        ctx.covered
    }
}

/// Màn hình chính có đang bị một cửa sổ phủ kín (game / video F11) không, để thanh nhường chỗ.
pub fn is_fullscreen(mon: MonitorRect, own_hwnds: &[isize]) -> bool {
    // SAFETY: Truy vấn khung cửa sổ foreground hiện tại.
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() || own_hwnds.contains(&(fg.0 as isize)) {
            return false;
        }
        let mut class = [0u16; 64];
        let n = GetClassNameW(fg, &mut class) as usize;
        let cls = String::from_utf16_lossy(&class[..n]);
        if cls == "Shell_TrayWnd" || shell_ui::is_overlay_class(&cls) {
            return false;
        }
        let centre = POINT { x: mon.x + mon.w / 2, y: mon.y + mon.h / 2 };
        let here = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) == MonitorFromPoint(centre, MONITOR_DEFAULTTONEAREST);
        if is_desktop_class(&cls) || !here { top_window_covers(mon) } else { covers(fg, mon) }
    }
}

pub fn activate_or_toggle(raw_hwnd: isize) {
    let hwnd = HWND(raw_hwnd as *mut _);
    // SAFETY: Kiểm tra tồn tại và đổi trạng thái / focus theo hành vi chuẩn của taskbar.
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return;
        }
        if !IsIconic(hwnd).as_bool() && foreground_main_window() == hwnd {
            let _ = ShowWindowAsync(hwnd, SW_MINIMIZE);
        } else {
            activate(raw_hwnd);
        }
    }
}

/// Đưa cửa sổ lên trước, khôi phục nếu đang thu nhỏ; ưu tiên hộp thoại đang mở của nó.
pub fn activate(raw_hwnd: isize) {
    let hwnd = HWND(raw_hwnd as *mut _);
    // SAFETY: Kiểm tra tồn tại rồi đổi trạng thái / focus.
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return;
        }
        // Gọi kiểu `Async` ở mọi chỗ đổi trạng thái cửa sổ: ứng dụng đang treo không được làm đứng thanh.
        if IsIconic(hwnd).as_bool() && !ShowWindowAsync(hwnd, SW_RESTORE).as_bool() {
            // Windows không cho đổi trạng thái cửa sổ quyền quản trị, chỉ cho chuyển sang nó.
            SwitchToThisWindow(hwnd, true);
            return;
        }
        let popup = GetLastActivePopup(hwnd);
        let target = if IsWindowVisible(popup).as_bool() { popup } else { hwnd };
        let _ = SetForegroundWindow(target);
    }
}

/// Đưa cả nhóm cửa sổ lên trước, `lead` nhận focus.
///
/// Windows chỉ cho đổi cửa sổ foreground một lần sau mỗi cú bấm, nên các cửa sổ còn lại được nâng lên bằng
/// cách ghim trên cùng rồi bỏ ghim ngay. Không xếp chúng theo `lead`: File Explorer dùng chung một tiến
/// trình nên `lead` có thể chưa kịp lên lúc đó, và chúng sẽ bị bỏ lại phía sau.
pub fn activate_all(hwnds: &[isize], lead: isize) {
    for hwnd in hwnds.iter().filter(|&&h| h != lead).map(|&h| HWND(h as *mut _)) {
        // SAFETY: Chỉ đổi trạng thái và thứ tự cửa sổ; handle đã đóng thì các lời gọi báo lỗi và được bỏ qua.
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindowAsync(hwnd, SW_SHOWNOACTIVATE);
            }
            // Cửa sổ vốn luôn nằm trên cùng thì đã ở trước, không được làm mất trạng thái đó.
            if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 == 0 {
                let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
                let _ = SetWindowPos(hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, flags);
            }
        }
    }
    activate(lead);
}

pub fn toggle_min_max(raw_hwnd: isize) {
    let hwnd = HWND(raw_hwnd as *mut _);
    // SAFETY: Thu nhỏ nếu đang hiện, khôi phục nếu đang thu nhỏ.
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return;
        }
        if IsIconic(hwnd).as_bool() {
            activate(raw_hwnd);
        } else {
            let _ = ShowWindowAsync(hwnd, SW_MINIMIZE);
        }
    }
}

pub fn maximize(raw_hwnd: isize) {
    let hwnd = HWND(raw_hwnd as *mut _);
    // SAFETY: Phóng to hoặc khôi phục cửa sổ đích.
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return;
        }
        let cmd = if IsZoomed(hwnd).as_bool() {
            SW_RESTORE
        } else {
            SW_MAXIMIZE
        };
        let _ = ShowWindowAsync(hwnd, cmd);
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn close_window(raw_hwnd: isize) {
    let hwnd = HWND(raw_hwnd as *mut _);
    // SAFETY: Gửi `WM_CLOSE` không chặn.
    unsafe {
        if IsWindow(Some(hwnd)).as_bool() {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn launch_new_instance(raw_hwnd: isize) {
    let hwnd = HWND(raw_hwnd as *mut _);
    let Some(exe) = process_exe_path(hwnd) else {
        return;
    };
    let target = match window_aumid(hwnd) {
        Some(id) if is_frame_host(&exe) => store_app_target(&id),
        _ => exe,
    };
    let path = HSTRING::from(target);
    // SAFETY: Khởi chạy file exe lấy từ tiến trình cửa sổ đích.
    unsafe {
        let _ = ShellExecuteW(None, w!("open"), &path, None, None, SW_SHOWNORMAL);
    }
}

fn key_input(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() },
                ..Default::default()
            },
        },
    }
}

/// Ứng dụng đang dùng chạy quyền quản trị. Khi đó Windows chặn phím giả lập và lệnh mở bảng của ta.
pub fn foreground_is_elevated() -> bool {
    let mut pid = 0u32;
    let mut info = TOKEN_ELEVATION::default();
    // SAFETY: Bộ đệm đúng kích thước; mọi handle mở được đều đóng.
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut token = HANDLE::default();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token).is_ok() {
            let size = size_of::<TOKEN_ELEVATION>() as u32;
            let _ = GetTokenInformation(token, TokenElevation, Some((&raw mut info).cast()), size, &mut 0);
            let _ = CloseHandle(token);
        }
        let _ = CloseHandle(process);
    }
    info.TokenIsElevated != 0
}

/// Bảng của thanh vừa đóng khiến Windows chuyển focus sang chính thanh (`WM_ACTIVATE` của `bar`): hẹn trả
/// lại cho ứng dụng sau khi việc chuyển này xong.
pub fn bar_activated_by_panel(bar: HWND, msg: u32, wp: usize, lp: isize) {
    if msg != WM_ACTIVATE || wp & 0xFFFF == WA_INACTIVE as usize || lp == 0 {
        return;
    }
    let mut pid = 0u32;
    // SAFETY: Chỉ truy vấn chủ của cửa sổ vừa mất focus rồi gửi thông điệp cho chính ta.
    unsafe {
        GetWindowThreadProcessId(HWND(lp as *mut _), Some(&mut pid));
        if pid == GetCurrentProcessId() {
            let _ = PostMessageW(Some(bar), WM_APP_RETURN_FOCUS, WPARAM(0), LPARAM(0));
        }
    }
}

/// Focus còn kẹt ở thanh thì trả cho cửa sổ dùng gần nhất.
pub fn return_focus_from(bar: HWND) {
    // SAFETY: Chỉ truy vấn cửa sổ foreground.
    let stuck = unsafe { GetForegroundWindow() } == bar;
    // Bấm phím Win lần nữa lúc bảng đang mờ đi: trả focus bây giờ thì hook không thấy lúc nhả phím.
    if stuck && !hotkeys::win_key_holds_focus(LAST_FOREIGN_FG.get()) {
        focus_last_window();
    }
}

/// Trả focus cho cửa sổ dùng gần nhất, không còn cửa sổ nào thì về desktop.
pub(crate) fn focus_last_window() {
    let last = HWND(LAST_FOREIGN_FG.get() as *mut _);
    // SAFETY: Chỉ kích hoạt cửa sổ còn tồn tại và đang hiện.
    unsafe {
        let usable = IsWindow(Some(last)).as_bool()
            && IsWindowVisible(last).as_bool()
            && !IsIconic(last).as_bool();
        let target = if usable { last } else { GetShellWindow() };
        if !SetForegroundWindow(target).as_bool() {
            // Windows chỉ cho tiến trình vừa có thao tác phím đổi focus; phím này không có chức năng gì.
            hotkeys::send_mask_tap();
            let _ = SetForegroundWindow(target);
        }
    }
}

/// Bật/tắt phụ đề trực tiếp của Windows 11 (`Win+Ctrl+L`).
pub fn toggle_live_captions() {
    press_keys(&[VK_LWIN, VK_LCONTROL, VK_L]);
}

/// Nhấn cùng lúc một tổ hợp phím rồi nhả theo thứ tự ngược lại.
pub(crate) fn press_keys(keys: &[VIRTUAL_KEY]) {
    let down = keys.iter().map(|&k| key_input(k, false));
    let up = keys.iter().rev().map(|&k| key_input(k, true));
    let inputs: Vec<INPUT> = down.chain(up).collect();
    // SAFETY: Gửi tổ hợp phím chuẩn qua `SendInput`.
    unsafe {
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

pub fn show_desktop() {
    let inputs = [
        key_input(VK_LWIN, false),
        key_input(VK_D, false),
        key_input(VK_D, true),
        key_input(VK_LWIN, true),
    ];
    // SAFETY: Gửi tổ hợp `Win+D` chuẩn qua `SendInput`.
    unsafe {
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}
