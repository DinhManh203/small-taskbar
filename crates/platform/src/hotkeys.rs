//! Hook phím tắt toàn cục nhẹ:
//! - Phím **Win đơn** mở Start Menu riêng của SmallTaskbar.
//! - `Win+S` mở bảng tìm kiếm của SmallTaskbar, `Win+X` mở menu của nút Start.
//! - Mọi tổ hợp `Win+E`, `Win+R`, `Win+D`, `Win+L`, `Win+Shift+S`, ... đi qua nguyên vẹn.
//! - Hỗ trợ `Win+1..9` khi taskbar Windows đang ẩn.
//!
//! Khi ứng dụng quyền quản trị (Task Manager) đang ở trước, Windows không cho hook thấy phím nào. Lúc đó
//! phím Win được nhận bằng phím nóng: vừa nhấn xuống thì thanh giữ focus thay ứng dụng để hook thấy tiếp,
//! bấm thêm phím khác thì trả focus ngay cho ứng dụng trước khi Windows xử lý tổ hợp đó.

use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, MOD_NOREPEAT, MOD_WIN,
    RegisterHotKey, SendInput, UnregisterHotKey, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_N, VK_RWIN, VK_S, VK_SHIFT, VK_X,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetForegroundWindow, GetMessageW, HHOOK, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG,
    PostMessageW, PostThreadMessageW, SetForegroundWindow, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
    WH_KEYBOARD_LL, WM_APP, WM_HOTKEY, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use crate::apps;

pub const WM_APP_HOTKEY: u32 = WM_APP + 3;
/// `wParam`: 0 là phím Win đơn (Start), 1 là `Win+S` (Tìm kiếm), 2 là `Win+N` (Thông báo), 3 là `Win+X`.
pub const WM_APP_START_KEY: u32 = WM_APP + 5;

/// Phím chưa có chức năng (giống Pilune): chèn để Windows coi như đã bấm tổ hợp và không mở Start gốc.
const MASK_VK: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

static TARGET: AtomicIsize = AtomicIsize::new(0);
static NUMBER_KEYS: AtomicBool = AtomicBool::new(false);
static START_KEY: AtomicBool = AtomicBool::new(false);
static SEARCH_KEY: AtomicBool = AtomicBool::new(false);
/// Phím chữ của `Win+S`, `Win+N` còn đang giữ: bỏ qua các lần lặp để bảng không đóng mở liên tục.
static LETTER_HELD: AtomicU32 = AtomicU32::new(0);
/// Các tổ hợp mở bảng của thanh, kèm `wparam` gửi theo `WM_APP_START_KEY`.
const PANEL_KEYS: [(VIRTUAL_KEY, usize); 3] = [(VK_S, 1), (VK_N, 2), (VK_X, QUICK_LINKS)];
/// Menu `Win+X` gốc bám theo nút Start của taskbar đang ẩn nên luôn được thay, không theo cấu hình.
pub const QUICK_LINKS: usize = 3;
static THREAD_ID: AtomicU32 = AtomicU32::new(0);
/// Phím Win đang giữ và còn là bấm đơn hay không. Giữ lâu vẫn tính, như Windows.
static WIN_TAP: Mutex<Option<(u32, bool)>> = Mutex::new(None);
/// Cửa sổ quyền quản trị đang nhường focus cho thanh trong lúc phím Win được giữ.
static LENDER: AtomicIsize = AtomicIsize::new(0);

/// Mã phím nóng của từng phím Win; mã 1 là của `shell_ui`.
const WIN_HOTKEYS: [(i32, VIRTUAL_KEY); 2] = [(2, VK_LWIN), (3, VK_RWIN)];

pub struct Hotkeys {
    thread: Option<JoinHandle<()>>,
    /// Đang nhận phím Win bằng phím nóng.
    win_hotkeys: Cell<bool>,
}

impl Hotkeys {
    pub fn start(notify_hwnd: HWND) -> Self {
        TARGET.store(notify_hwnd.0 as isize, Ordering::Release);
        let thread = thread::spawn(|| {
            // SAFETY: Lưu thread id để dừng sạch vòng lặp bằng `PostThreadMessageW(WM_QUIT)`.
            let tid = unsafe { GetCurrentThreadId() };
            THREAD_ID.store(tid, Ordering::Release);
            // SAFETY: Cài hook mức thấp trên luồng riêng có message loop.
            let hook: HHOOK = unsafe {
                let hmod = GetModuleHandleW(None).unwrap_or_default();
                match SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard), Some(hmod.into()), 0) {
                    Ok(h) => h,
                    Err(_) => return,
                }
            };
            let mut msg = MSG::default();
            // SAFETY: Vòng lặp chuẩn Win32 cho luồng hook.
            unsafe {
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    if msg.message == WM_QUIT {
                        break;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                let _ = UnhookWindowsHookEx(hook);
            }
            THREAD_ID.store(0, Ordering::Release);
        });
        Self {
            thread: Some(thread),
            win_hotkeys: Cell::new(false),
        }
    }

    /// Bật khi ứng dụng quyền quản trị đang ở trước. Gọi từ luồng của cửa sổ thanh.
    pub fn cover_elevated(&self, on: bool) {
        let on = on && START_KEY.load(Ordering::Acquire);
        if self.win_hotkeys.replace(on) == on {
            return;
        }
        let bar = Some(HWND(TARGET.load(Ordering::Acquire) as *mut _));
        for (id, vk) in WIN_HOTKEYS {
            // SAFETY: Phím nóng gắn với cửa sổ của ta. Không đăng ký được thì Start gốc tự mở rồi được thay như cũ.
            unsafe {
                if on {
                    let _ = RegisterHotKey(bar, id, MOD_WIN | MOD_NOREPEAT, u32::from(vk.0));
                } else {
                    let _ = UnregisterHotKey(bar, id);
                }
            }
        }
    }

    /// Xử lý `WM_HOTKEY` của phím Win; `true` nếu đúng là nó.
    pub fn on_win_hotkey(&self, msg: u32, id: usize) -> bool {
        let Some(&(_, vk)) = WIN_HOTKEYS.iter().find(|h| msg == WM_HOTKEY && h.0 as usize == id) else {
            return false;
        };
        // Ứng dụng thường ở trước thì hook đã tự thấy phím.
        if !apps::foreground_is_elevated() {
            return true;
        }
        if let Ok(mut g) = WIN_TAP.lock() {
            *g = Some((u32::from(vk.0), true));
        }
        // SAFETY: Chỉ đổi foreground sang cửa sổ của ta; vừa nhận phím nóng nên Windows cho phép.
        unsafe {
            LENDER.store(GetForegroundWindow().0 as isize, Ordering::Release);
            let _ = SetForegroundWindow(HWND(TARGET.load(Ordering::Acquire) as *mut _));
        }
        if !held(vk) {
            // Nhả quá nhanh, hook không kịp thấy: Start gốc đang mở và sẽ được thay như cũ.
            LENDER.store(0, Ordering::Release);
            if let Ok(mut g) = WIN_TAP.lock() {
                *g = None;
            }
        }
        true
    }

    pub fn set_enabled(&self, numbers: bool) {
        NUMBER_KEYS.store(numbers, Ordering::Release);
    }

    pub fn set_search_key(&self, on: bool) {
        SEARCH_KEY.store(on, Ordering::Release);
    }

    pub fn set_start_key(&self, custom_start: bool) {
        START_KEY.store(custom_start, Ordering::Release);
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        self.cover_elevated(false);
        NUMBER_KEYS.store(false, Ordering::Release);
        START_KEY.store(false, Ordering::Release);
        SEARCH_KEY.store(false, Ordering::Release);
        TARGET.store(0, Ordering::Release);
        if let Ok(mut g) = WIN_TAP.lock() {
            *g = None;
        }
        let tid = THREAD_ID.load(Ordering::Acquire);
        if tid != 0 {
            // SAFETY: Gửi `WM_QUIT` tới luồng hook để gỡ hook và join sạch.
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn held(key: VIRTUAL_KEY) -> bool {
    // SAFETY: Đọc trạng thái phím không chặn luồng.
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}

/// Phím Win đang được giữ thì thanh giữ focus tới khi nhả, rồi mới trả cho `lender`.
pub(crate) fn win_key_holds_focus(lender: isize) -> bool {
    let tapping = WIN_TAP.lock().is_ok_and(|g| g.is_some_and(|(vk, solo)| solo && held(VIRTUAL_KEY(vk as u16))));
    if tapping {
        LENDER.store(lender, Ordering::Release);
    }
    tapping
}

/// Trả focus cho ứng dụng quyền quản trị đã nhường, để tổ hợp đang bấm tác động lên đúng nó.
fn give_back_focus() {
    let lender = LENDER.swap(0, Ordering::AcqRel);
    if lender != 0 {
        // SAFETY: Tiến trình ta đang giữ foreground nên được phép nhường lại; cửa sổ đã đóng thì bỏ qua.
        unsafe {
            let _ = SetForegroundWindow(HWND(lender as *mut _));
        }
    }
}

fn notify(msg: u32, wparam: usize) -> bool {
    let target = TARGET.load(Ordering::Acquire);
    // SAFETY: `PostMessageW` không chặn hook.
    target != 0 && unsafe { PostMessageW(Some(HWND(target as *mut _)), msg, WPARAM(wparam), LPARAM(0)) }.is_ok()
}

pub(crate) fn send_mask_tap() {
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: MASK_VK,
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: MASK_VK,
                    dwFlags: KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        },
    ];
    // SAFETY: Gửi phím che không chức năng qua `SendInput`.
    unsafe {
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

unsafe extern "system" fn ll_keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: Khi `code >= 0`, `lparam` trỏ tới `KBDLLHOOKSTRUCT` hợp lệ.
        let kbd = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let injected = kbd.flags.0 & LLKHF_INJECTED.0 != 0;
        let msg = wparam.0 as u32;
        let is_down = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
        let is_up = matches!(msg, WM_KEYUP | WM_SYSKEYUP);
        let is_win = kbd.vkCode == u32::from(VK_LWIN.0) || kbd.vkCode == u32::from(VK_RWIN.0);

        if !injected && is_win && START_KEY.load(Ordering::Acquire) {
            if is_down {
                if let Ok(mut g) = WIN_TAP.lock()
                    // Lần nhả phím có thể bị mất (màn hình khoá, ứng dụng quyền quản trị), nên bấm mới thì tính lại.
                    && (g.is_none() || !held(VIRTUAL_KEY(kbd.vkCode as u16)))
                {
                    *g = Some((kbd.vkCode, true));
                }
            } else if is_up {
                let fire = WIN_TAP
                    .lock()
                    .ok()
                    .and_then(|mut g| g.take())
                    .is_some_and(|(vk, solo)| vk == kbd.vkCode && solo);
                LENDER.store(0, Ordering::Release);
                if fire {
                    send_mask_tap();
                    notify(WM_APP_START_KEY, 0);
                }
            }
        } else if !injected && is_down {
            if let Ok(mut g) = WIN_TAP.lock()
                && let Some((_, solo)) = g.as_mut()
            {
                *solo = false;
            }
            let win_down = || held(VK_LWIN) || held(VK_RWIN);
            let plain = || ![VK_SHIFT, VK_CONTROL, VK_MENU].into_iter().any(held);
            if NUMBER_KEYS.load(Ordering::Acquire)
                && (b'1' as u32..=b'9' as u32).contains(&kbd.vkCode)
                && win_down()
                && plain()
            {
                // Giữ phím lâu thì Windows lặp lại nó; cửa sổ không được thu nhỏ rồi mở ra liên tục.
                if LETTER_HELD.swap(kbd.vkCode, Ordering::AcqRel) == kbd.vkCode {
                    return LRESULT(1);
                }
                send_mask_tap();
                if notify(WM_APP_HOTKEY, (kbd.vkCode - b'1' as u32 + 1) as usize) {
                    return LRESULT(1);
                }
            }
            // `Win+Shift+S` (chụp màn hình) và các tổ hợp khác vẫn là của Windows.
            if let Some((_, panel)) = PANEL_KEYS.into_iter().find(|(k, _)| u32::from(k.0) == kbd.vkCode)
                && (panel == QUICK_LINKS || SEARCH_KEY.load(Ordering::Acquire))
                && win_down()
                && plain()
            {
                if LETTER_HELD.swap(kbd.vkCode, Ordering::AcqRel) == kbd.vkCode {
                    return LRESULT(1);
                }
                send_mask_tap();
                if notify(WM_APP_START_KEY, panel) {
                    return LRESULT(1);
                }
            }
            give_back_focus();
        } else if !injected && is_up {
            let _ = LETTER_HELD.compare_exchange(kbd.vkCode, 0, Ordering::AcqRel, Ordering::Relaxed);
        }
    }
    // SAFETY: Chuyển tiếp mọi phím khác nguyên vẹn cho Windows.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}
