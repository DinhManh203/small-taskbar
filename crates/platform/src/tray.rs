//! Icon khay hệ thống (ứng dụng chạy nền ở góc phải).
//!
//! `Shell_NotifyIcon` gửi `WM_COPYDATA` tới cửa sổ lớp `Shell_TrayWnd` đứng trên cùng. Khi taskbar gốc
//! bị ẩn, ta đặt một cửa sổ cùng lớp lên trước để đọc các gói tin này, và luôn chuyển tiếp nguyên vẹn về
//! Explorer. Nhờ vậy thoát thanh hay thanh bị tắt đột ngột thì khay gốc vẫn còn đủ icon.

use std::cell::RefCell;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use taskbar_core::data::{Pic, TrayIcon, TrayMouse};
use windows::Win32::Foundation::{ERROR_SUCCESS, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW,
    RegOpenKeyExW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, FindWindowW, GetCursorPos, GetMessageW, GetWindowThreadProcessId, HICON, HWND_BROADCAST,
    HWND_TOPMOST, IsWindow, KillTimer, MSG, MSGFLT_ALLOW, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterWindowMessageW, SMTO_ABORTIFHUNG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SendMessageTimeoutW,
    SendNotifyMessageW, SetTimer, SetWindowPos, WM_ACTIVATEAPP, WM_APP, WM_CLOSE, WM_COMMAND, WM_CONTEXTMENU,
    WM_COPYDATA, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_TIMER, WM_USER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use crate::{apps, icons, taskbar};

/// Báo danh sách icon khay vừa đổi.
pub const WM_APP_TRAY_CHANGED: u32 = WM_APP + 9;
/// `wParam` của `TaskbarCreated` do ta phát, để thanh không nhầm với Explorer khởi động lại.
pub const REFRESH_MARK: usize = 0x5442_5549;

const TRAY_CLASS: PCWSTR = w!("Shell_TrayWnd");
const SETTINGS_KEY: PCWSTR = w!(r"Control Panel\NotifyIconSettings");
const TIMER_FRONT: usize = 1;
const TIMER_PRUNE: usize = 2;
/// Taskbar thật chen lên trước quá lâu thì ta lỡ gói tin, nên canh dày; mỗi lần chỉ tốn một `FindWindow`.
const FRONT_MS: u32 = 100;
/// Nhịp canh trong lúc các ứng dụng đang đăng ký lại icon.
const FRONT_BUSY_MS: u32 = 10;
const BUSY: Duration = Duration::from_secs(2);
/// Số lần nhờ tối đa mỗi đợt, khi taskbar thật cứ chen lên giữa lúc đăng ký.
const MAX_ASKS: u32 = 5;
const PRUNE_MS: u32 = 2_000;
/// Đứng yên phía trước được chừng này mới nhờ đăng ký lại, kẻo icon rơi vào lúc taskbar thật chen lên.
const QUIET: Duration = Duration::from_millis(500);
const PROMOTED_TTL: Duration = Duration::from_secs(3);
const FORWARD_TIMEOUT_MS: u32 = 3_000;
const NIN_SELECT: u32 = WM_USER;

const DATA_NOTIFY: usize = 1;
const DATA_ICON_RECT: usize = 3;
const TRAY_SIGNATURE: u32 = 0x3475_3423;

const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIM_SETVERSION: u32 = 4;
const NIF_MESSAGE: u32 = 0x01;
const NIF_ICON: u32 = 0x02;
const NIF_TIP: u32 = 0x04;
const NIF_STATE: u32 = 0x08;
const NIF_GUID: u32 = 0x20;
const NIS_HIDDEN: u32 = 0x01;

/// Icon của chính Windows mà thanh đã có nút riêng: âm lượng, mạng, pin, Meet Now.
const BUILT_IN: [u32; 4] = [0x7820_ae73, 0x7820_ae74, 0x7820_ae75, 0x7820_ae83];

/// Gói `Shell_NotifyIconW`; luôn theo bố cục 32-bit, kể cả khi ứng dụng gửi là 64-bit.
#[derive(Debug, PartialEq)]
struct Notify {
    message: u32,
    hwnd: isize,
    uid: u32,
    flags: u32,
    callback: u32,
    icon: isize,
    tip: String,
    state: u32,
    state_mask: u32,
    version: u32,
    guid: [u8; 16],
}

fn read_u32(raw: &[u8], at: usize) -> Option<u32> {
    raw.get(at..at + 4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes)
}

/// Handle USER 32-bit được mở rộng dấu khi về tiến trình 64-bit.
fn handle(raw: u32) -> isize {
    raw as i32 as isize
}

impl Notify {
    fn parse(raw: &[u8]) -> Option<Self> {
        if read_u32(raw, 0)? != TRAY_SIGNATURE {
            return None;
        }
        let field = |at: usize| read_u32(raw, 8 + at);
        let tip: Vec<u16> = raw
            .get(32..32 + 256)
            .unwrap_or_default()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .take_while(|&c| c != 0)
            .collect();
        Some(Self {
            message: read_u32(raw, 4)?,
            hwnd: handle(field(4)?),
            uid: field(8)?,
            flags: field(12)?,
            callback: field(16)?,
            icon: handle(field(20)?),
            tip: String::from_utf16_lossy(&tip),
            state: field(280).unwrap_or(0),
            state_mask: field(284).unwrap_or(0),
            version: field(800).unwrap_or(0),
            guid: raw.get(944..960).and_then(|b| b.try_into().ok()).unwrap_or_default(),
        })
    }

    fn guid(&self) -> Option<[u8; 16]> {
        (self.flags & NIF_GUID != 0 && self.guid != [0; 16]).then_some(self.guid)
    }
}

struct Entry {
    id: u32,
    hwnd: isize,
    uid: u32,
    guid: Option<[u8; 16]>,
    callback: u32,
    version: u32,
    hidden: bool,
    tip: String,
    exe: String,
    pic: Option<Pic>,
    /// Vị trí trên màn hình ở lần bấm gần nhất, để ứng dụng đặt cửa sổ của nó cạnh icon.
    rect: Option<(i32, i32, i32, i32)>,
}

impl Entry {
    fn matches(&self, hwnd: isize, uid: u32, guid: Option<[u8; 16]>) -> bool {
        match guid {
            Some(_) => self.guid == guid,
            None => self.hwnd == hwnd && self.uid == uid,
        }
    }
}

#[derive(Default)]
struct Tray {
    entries: Vec<Entry>,
    next_id: u32,
    icon_px: u32,
    last_click: Option<(u32, Instant)>,
}

impl Tray {
    /// Trả về `(câu trả lời cho ứng dụng, có thay đổi cần vẽ lại)`; `None` là dùng câu trả lời của Explorer.
    fn apply(&mut self, n: &Notify) -> (Option<bool>, bool) {
        let guid = n.guid();
        if guid.is_some_and(|g| BUILT_IN.iter().any(|b| g.starts_with(&b.to_le_bytes()))) {
            return (None, false);
        }
        let at = self.entries.iter().position(|e| e.matches(n.hwnd, n.uid, guid));
        match (n.message, at) {
            (NIM_DELETE, Some(i)) => {
                self.entries.remove(i);
                (Some(true), true)
            }
            (NIM_SETVERSION, Some(i)) => {
                self.entries[i].version = n.version;
                (Some(true), false)
            }
            (NIM_ADD | NIM_MODIFY, Some(i)) => {
                self.update(i, n);
                (Some(true), true)
            }
            // Ứng dụng đã có icon từ trước chỉ gửi MODIFY: nhận luôn nếu đủ thông tin để bấm được.
            (NIM_ADD | NIM_MODIFY, None) if n.message == NIM_ADD || n.flags & NIF_MESSAGE != 0 => {
                self.next_id += 1;
                self.entries.push(Entry {
                    id: self.next_id,
                    hwnd: n.hwnd,
                    uid: n.uid,
                    guid,
                    callback: 0,
                    version: 0,
                    hidden: false,
                    tip: String::new(),
                    exe: exe_name(n.hwnd),
                    pic: None,
                    rect: None,
                });
                self.update(self.entries.len() - 1, n);
                (Some(true), true)
            }
            // Báo "chưa có icon này" để ứng dụng đăng ký lại đầy đủ, như khi Explorer vừa khởi động lại.
            (NIM_MODIFY, None) => (Some(false), false),
            _ => (None, false),
        }
    }

    fn update(&mut self, i: usize, n: &Notify) {
        let e = &mut self.entries[i];
        (e.hwnd, e.uid) = (n.hwnd, n.uid);
        if n.flags & NIF_MESSAGE != 0 {
            e.callback = n.callback;
        }
        if n.flags & NIF_ICON != 0 {
            e.pic = icons::hicon_to_pic(HICON(n.icon as *mut _), self.icon_px);
        }
        if n.flags & NIF_TIP != 0 {
            e.tip.clone_from(&n.tip);
        }
        if n.flags & NIF_STATE != 0 && n.state_mask & NIS_HIDDEN != 0 {
            e.hidden = n.state & NIS_HIDDEN != 0;
        }
    }

    /// Bỏ icon của ứng dụng đã thoát mà không kịp gỡ.
    fn prune(&mut self) -> bool {
        let before = self.entries.len();
        // SAFETY: `IsWindow` an toàn với mọi giá trị handle.
        self.entries.retain(|e| unsafe { IsWindow(Some(HWND(e.hwnd as *mut _))).as_bool() });
        self.entries.len() != before
    }
}

fn exe_name(hwnd: isize) -> String {
    apps::process_exe_path(HWND(hwnd as *mut _))
        .and_then(|p| p.rsplit('\\').next().map(str::to_owned))
        .unwrap_or_default()
}

/// Tên exe của các icon người dùng đã chọn "luôn hiện" trong Cài đặt Windows.
fn promoted_exes() -> Vec<String> {
    let mut out = Vec::new();
    // SAFETY: Mọi bộ đệm sống trong lời gọi và kích thước truyền đúng; khoá luôn được đóng.
    unsafe {
        let mut root = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, SETTINGS_KEY, None, KEY_READ, &mut root) != ERROR_SUCCESS {
            return out;
        }
        for index in 0.. {
            let mut name = [0u16; 128];
            let mut len = name.len() as u32;
            let found = RegEnumKeyExW(root, index, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None);
            if found != ERROR_SUCCESS {
                break;
            }
            let sub = HSTRING::from_wide(&name[..len as usize]);
            let mut on = 0u32;
            let mut size = size_of::<u32>() as u32;
            let read = RegGetValueW(
                root,
                &sub,
                w!("IsPromoted"),
                RRF_RT_REG_DWORD,
                None,
                Some((&raw mut on).cast()),
                Some(&mut size),
            );
            if read != ERROR_SUCCESS || on == 0 {
                continue;
            }
            let mut path = [0u16; 1024];
            let mut size = size_of_val(&path) as u32;
            let read = RegGetValueW(
                root,
                &sub,
                w!("ExecutablePath"),
                RRF_RT_REG_SZ,
                None,
                Some(path.as_mut_ptr().cast()),
                Some(&mut size),
            );
            if read == ERROR_SUCCESS {
                let text = String::from_utf16_lossy(&path[..(size as usize / 2).saturating_sub(1)]);
                out.extend(text.rsplit('\\').next().map(str::to_lowercase));
            }
        }
        let _ = RegCloseKey(root);
    }
    out
}

struct Host {
    tray: Arc<Mutex<Tray>>,
    notify: isize,
    explorer: isize,
    /// Cần nhờ các ứng dụng đăng ký lại icon ngay khi yên.
    want: bool,
    asks: u32,
    asked: Option<Instant>,
    front_since: Instant,
}

thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
}

fn with_host<R>(f: impl FnOnce(&mut Host) -> R) -> Option<R> {
    HOST.with(|h| h.try_borrow_mut().ok().and_then(|mut h| h.as_mut().map(f)))
}

fn notify_changed() {
    if let Some(target) = with_host(|h| h.notify) {
        // SAFETY: `PostMessageW` không chặn; cửa sổ đã đóng thì Windows bỏ qua.
        unsafe {
            let _ = PostMessageW(Some(HWND(target as *mut _)), WM_APP_TRAY_CHANGED, WPARAM(0), LPARAM(0));
        }
    }
}

/// Gửi tiếp tới khay thật của Explorer. Không giữ khoá nào khi gọi vì trong lúc chờ có thể có gói tin khác tới.
fn forward(msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(target) = with_host(|h| {
        // SAFETY: `IsWindow` an toàn với mọi giá trị handle.
        if !unsafe { IsWindow(Some(HWND(h.explorer as *mut _))).as_bool() } {
            h.explorer = taskbar::explorer_tray().map_or(0, |t| t.0 as isize);
        }
        h.explorer
    }) else {
        return LRESULT(0);
    };
    if target == 0 {
        return LRESULT(0);
    }
    let mut result = 0usize;
    // SAFETY: Cửa sổ đích là taskbar của Explorer; con trỏ `WM_COPYDATA` còn hiệu lực tới khi hàm trả về.
    unsafe {
        SendMessageTimeoutW(
            HWND(target as *mut _),
            msg,
            wp,
            lp,
            SMTO_ABORTIFHUNG,
            FORWARD_TIMEOUT_MS,
            Some(&mut result),
        );
    }
    LRESULT(result as isize)
}

/// `Shell_NotifyIconGetRect`: gói gồm mã, loại câu hỏi (1 = góc trên trái, 2 = góc dưới phải), rồi icon.
fn icon_rect(raw: &[u8]) -> Option<LRESULT> {
    let guid: [u8; 16] = raw.get(24..40)?.try_into().ok()?;
    let (hwnd, uid) = (handle(read_u32(raw, 16)?), read_u32(raw, 20)?);
    let guid = (guid != [0; 16]).then_some(guid);
    let tray = with_host(|h| Arc::clone(&h.tray))?;
    let (l, t, r, b) = tray.lock().ok()?.entries.iter().find(|e| e.matches(hwnd, uid, guid))?.rect?;
    let (x, y) = if read_u32(raw, 4)? == 1 { (l, t) } else { (r, b) };
    Some(LRESULT(pack(x, y) as i32 as isize))
}

fn pack(low: i32, high: i32) -> u32 {
    (low as u32 & 0xFFFF) | ((high as u32 & 0xFFFF) << 16)
}

fn on_copy_data(wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: Với `WM_COPYDATA`, Windows bảo đảm `lParam` trỏ tới cấu trúc và vùng dữ liệu hợp lệ trong lời gọi.
    let (kind, raw) = unsafe {
        let data = &*(lp.0 as *const COPYDATASTRUCT);
        let raw = if data.lpData.is_null() {
            &[][..]
        } else {
            std::slice::from_raw_parts(data.lpData.cast::<u8>().cast_const(), data.cbData as usize)
        };
        (data.dwData, raw)
    };
    if kind == DATA_ICON_RECT
        && let Some(answer) = icon_rect(raw)
    {
        return answer;
    }
    let result = forward(WM_COPYDATA, wp, lp);
    if kind != DATA_NOTIFY {
        return result;
    }
    let Some(note) = Notify::parse(raw) else {
        return result;
    };
    let Some(tray) = with_host(|h| Arc::clone(&h.tray)) else {
        return result;
    };
    let (answer, changed) = tray.lock().map_or((None, false), |mut t| t.apply(&note));
    if changed {
        notify_changed();
    }
    answer.map_or(result, |ok| LRESULT(isize::from(ok)))
}

fn created_msg() -> u32 {
    thread_local!(static MSG: u32 = {
        // SAFETY: Tra mã tin nhắn dùng chung của hệ thống.
        unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }
    });
    MSG.with(|&m| m)
}

/// Nhờ mọi ứng dụng đăng ký lại icon, như khi Explorer vừa khởi động.
fn ask_for_icons() {
    // SAFETY: `SendNotifyMessageW` không chờ các cửa sổ khác xử lý.
    unsafe {
        let _ = SendNotifyMessageW(HWND_BROADCAST, created_msg(), WPARAM(REFRESH_MARK), LPARAM(0));
    }
}

/// Canh vị trí theo nhịp, và nhờ đăng ký lại icon khi đã yên. Bị chen giữa lúc đăng ký thì có thể đã lỡ
/// icon, nên đợi yên rồi nhờ thêm lần nữa.
fn watch_front(hwnd: HWND) {
    let lost = keep_in_front(hwnd);
    let (ask, rest) = with_host(|h| {
        let busy = h.asked.is_some_and(|t| t.elapsed() < BUSY);
        if lost {
            h.front_since = Instant::now();
            h.want |= busy;
        }
        h.want &= h.asks < MAX_ASKS;
        let ask = h.want && h.front_since.elapsed() >= QUIET;
        if ask {
            h.want = false;
            h.asks += 1;
            h.asked = Some(Instant::now());
        }
        (ask, !ask && !busy && !h.want)
    })
    .unwrap_or_default();
    if ask {
        ask_for_icons();
    }
    if rest {
        // SAFETY: Đã ổn định, canh thưa lại trên cửa sổ của chính luồng này.
        unsafe { SetTimer(Some(hwnd), TIMER_FRONT, FRONT_MS, None) };
    }
}

/// Giữ cửa sổ của ta đứng trước taskbar thật để `FindWindow("Shell_TrayWnd")` luôn thấy ta trước.
/// Trả về `true` nếu vừa phải giành lại chỗ.
fn keep_in_front(hwnd: HWND) -> bool {
    // SAFETY: Chỉ đổi thứ tự của cửa sổ do ta tạo.
    unsafe {
        let lost = FindWindowW(TRAY_CLASS, None).is_ok_and(|first| first != hwnd);
        if lost {
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
        lost
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COPYDATA if lp.0 != 0 => on_copy_data(wp, lp),
        WM_TIMER if wp.0 == TIMER_FRONT => {
            watch_front(hwnd);
            LRESULT(0)
        }
        // Explorer vừa khởi động lại: icon có thể đã về thẳng taskbar mới, nên xin lại sau khi nó yên.
        _ if msg == created_msg() && wp.0 != REFRESH_MARK => {
            with_host(|h| (h.want, h.asks) = (true, 0));
            // SAFETY: Canh dày trở lại trên cửa sổ của chính luồng này.
            unsafe { SetTimer(Some(hwnd), TIMER_FRONT, FRONT_BUSY_MS, None) };
            LRESULT(0)
        }
        WM_TIMER => {
            let tray = with_host(|h| Arc::clone(&h.tray));
            if tray.is_some_and(|t| t.lock().is_ok_and(|mut t| t.prune())) {
                notify_changed();
            }
            LRESULT(0)
        }
        // Ứng dụng khác có thể gửi `WM_CLOSE` tới "taskbar"; chỉ nghe lệnh đóng của chính ta.
        WM_CLOSE if wp.0 == REFRESH_MARK => {
            // SAFETY: Đóng cửa sổ trên đúng luồng đã tạo.
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_FRONT);
                let _ = KillTimer(Some(hwnd), TIMER_PRUNE);
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_CLOSE => LRESULT(0),
        WM_DESTROY => {
            // SAFETY: Kết thúc vòng lặp tin nhắn của luồng này.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        WM_COMMAND | WM_ACTIVATEAPP | WM_USER..WM_APP => forward(msg, wp, lp),
        // SAFETY: Xử lý mặc định.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn create_window() -> windows::core::Result<HWND> {
    // SAFETY: Đăng ký lớp và tạo cửa sổ ẩn trên luồng hiện tại; đăng ký trùng thì Windows bỏ qua.
    unsafe {
        let hinstance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            lpszClassName: TRAY_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&class);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            TRAY_CLASS,
            None,
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        )?;
        // Thanh chạy quyền cao hơn thì vẫn nhận được gói tin của ứng dụng thường.
        let _ = ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA, MSGFLT_ALLOW, None);
        Ok(hwnd)
    }
}

/// Khay hệ thống của thanh; gỡ khi `drop`.
pub struct TrayHost {
    hwnd: isize,
    tray: Arc<Mutex<Tray>>,
    thread: Option<JoinHandle<()>>,
    /// Danh sách "luôn hiện" đọc từ Registry, làm mới sau `PROMOTED_TTL`.
    promoted: RefCell<Option<(Instant, Vec<String>)>>,
}

impl TrayHost {
    /// Dựng khay trên luồng riêng (ứng dụng khác chờ ta trả lời nên không được kẹt theo việc vẽ), rồi
    /// nhờ mọi ứng dụng đăng ký lại icon.
    pub fn start(notify: isize, icon_px: u32) -> Option<Self> {
        let tray = Arc::new(Mutex::new(Tray { icon_px, ..Default::default() }));
        let shared = Arc::clone(&tray);
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let explorer = taskbar::explorer_tray().map_or(0, |t| t.0 as isize);
            HOST.set(Some(Host { tray: shared, notify, explorer, want: true, asks: 0, asked: None, front_since: Instant::now() }));
            let Ok(hwnd) = create_window() else {
                return;
            };
            keep_in_front(hwnd);
            // SAFETY: Hẹn giờ, phát thông báo và chạy vòng lặp tin nhắn chuẩn trên luồng sở hữu cửa sổ.
            unsafe {
                SetTimer(Some(hwnd), TIMER_PRUNE, PRUNE_MS, None);
                let _ = tx.send(hwnd.0 as isize);
                SetTimer(Some(hwnd), TIMER_FRONT, FRONT_BUSY_MS, None);
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    DispatchMessageW(&msg);
                }
            }
        });
        let hwnd = rx.recv_timeout(Duration::from_secs(3)).ok()?;
        Some(Self { hwnd, tray, thread: Some(thread), promoted: RefCell::default() })
    }

    /// Các icon đang hiện, theo thứ tự ứng dụng đăng ký.
    pub fn icons(&self) -> Vec<TrayIcon> {
        let mut cache = self.promoted.borrow_mut();
        if cache.as_ref().is_none_or(|(at, _)| at.elapsed() > PROMOTED_TTL) {
            *cache = Some((Instant::now(), promoted_exes()));
        }
        let promoted = cache.as_ref().map_or(&[][..], |(_, list)| list);
        let Ok(tray) = self.tray.lock() else {
            return Vec::new();
        };
        tray.entries
            .iter()
            .filter(|e| !e.hidden && e.pic.is_some())
            .map(|e| TrayIcon {
                id: e.id,
                tip: if e.tip.trim().is_empty() { e.exe.split('.').next().unwrap_or_default().into() } else { e.tip.trim().into() },
                icon: e.pic.clone(),
                promoted: promoted.contains(&e.exe.to_lowercase()),
            })
            .collect()
    }

    /// Chuyển cú bấm cho ứng dụng sở hữu icon, đúng chuỗi tin nhắn mà Explorer gửi.
    pub fn click(&self, id: u32, button: TrayMouse, rect: (i32, i32, i32, i32)) {
        let Ok(mut tray) = self.tray.lock() else {
            return;
        };
        // SAFETY: Đọc thời gian bấm đúp của hệ thống.
        let window = Duration::from_millis(u64::from(unsafe { GetDoubleClickTime() }));
        let double = button == TrayMouse::Left
            && tray.last_click.take().is_some_and(|(last, at)| last == id && at.elapsed() < window);
        if button == TrayMouse::Left && !double {
            tray.last_click = Some((id, Instant::now()));
        }
        let Some(e) = tray.entries.iter_mut().find(|e| e.id == id) else {
            return;
        };
        e.rect = Some(rect);
        let (hwnd, uid, callback, version) = (HWND(e.hwnd as *mut _), e.uid, e.callback, e.version);
        drop(tray);
        if callback == 0 {
            return;
        }

        let steps: &[u32] = match button {
            TrayMouse::Left if double => &[WM_LBUTTONDBLCLK, WM_LBUTTONUP],
            TrayMouse::Left => &[WM_LBUTTONDOWN, WM_LBUTTONUP, NIN_SELECT],
            TrayMouse::Right => &[WM_RBUTTONDOWN, WM_RBUTTONUP, WM_CONTEXTMENU],
            TrayMouse::Middle => &[WM_MBUTTONDOWN, WM_MBUTTONUP],
        };
        // SAFETY: `SendNotifyMessageW` không chờ; ứng dụng được phép đưa menu của nó lên trước.
        unsafe {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let _ = AllowSetForegroundWindow(pid);
            let mut at = POINT::default();
            let _ = GetCursorPos(&mut at);
            for &step in steps {
                // Hai tin nhắn này chỉ có từ phiên bản 3 của giao thức.
                if version < 3 && matches!(step, NIN_SELECT | WM_CONTEXTMENU) {
                    continue;
                }
                let (wp, lp) = if version >= 4 {
                    (pack(at.x, at.y) as usize, pack(step as i32, uid as i32) as i32 as isize)
                } else {
                    (uid as usize, step as isize)
                };
                let _ = SendNotifyMessageW(hwnd, callback, WPARAM(wp), LPARAM(lp));
            }
        }
    }
}

impl Drop for TrayHost {
    fn drop(&mut self) {
        // SAFETY: Yêu cầu luồng khay tự đóng cửa sổ của nó.
        unsafe {
            let _ = PostMessageW(Some(HWND(self.hwnd as *mut _)), WM_CLOSE, WPARAM(REFRESH_MARK), LPARAM(0));
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(message: u32, flags: u32, uid: u32, tip: &str) -> Vec<u8> {
        let mut raw = vec![0u8; 8 + 956];
        let mut put = |at: usize, v: u32| raw[at..at + 4].copy_from_slice(&v.to_le_bytes());
        put(0, TRAY_SIGNATURE);
        put(4, message);
        put(8, 956);
        put(12, 0x1234);
        put(16, uid);
        put(20, flags);
        put(24, 0x8001);
        put(8 + 800, 4);
        for (i, c) in tip.encode_utf16().enumerate() {
            raw[32 + i * 2..34 + i * 2].copy_from_slice(&c.to_le_bytes());
        }
        raw
    }

    #[test]
    fn parses_packets_and_tracks_icons() {
        let mut tray = Tray { icon_px: 16, ..Default::default() };
        let mut send = |m, f, uid, tip: &str| tray.apply(&Notify::parse(&packet(m, f, uid, tip)).unwrap());
        // MODIFY thiếu callback cho icon lạ: từ chối để ứng dụng gửi lại ADD đầy đủ.
        assert_eq!(send(NIM_MODIFY, NIF_TIP, 7, "lạ"), (Some(false), false));
        assert_eq!(send(NIM_ADD, NIF_MESSAGE | NIF_TIP, 7, "Zalo – đang chạy"), (Some(true), true));
        assert_eq!(send(NIM_SETVERSION, 0, 7, ""), (Some(true), false));
        assert_eq!(send(NIM_MODIFY, NIF_TIP, 7, "Zalo"), (Some(true), true));
        assert_eq!(send(NIM_DELETE, 0, 8, ""), (None, false));
        let e = &tray.entries[0];
        assert_eq!((e.hwnd, e.uid, e.callback, e.version, e.tip.as_str()), (0x1234, 7, 0x8001, 4, "Zalo"));
        assert_eq!(tray.apply(&Notify::parse(&packet(NIM_DELETE, 0, 7, "")).unwrap()), (Some(true), true));
        assert!(tray.entries.is_empty());
        assert_eq!(Notify::parse(&[0; 40]), None);
    }

    /// Chạy tay trên máy thật: `cargo test -p taskbar-platform -- --ignored --nocapture tray`.
    #[test]
    #[ignore = "chạm vào khay hệ thống thật"]
    fn lists_live_tray_icons() {
        let host = TrayHost::start(0, 16).expect("không dựng được khay");
        std::thread::sleep(Duration::from_secs(4));
        for icon in host.icons() {
            println!("{} promoted={} {:?}", icon.id, icon.promoted, icon.tip);
        }
    }
}
