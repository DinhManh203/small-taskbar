//! Hook phím tắt toàn cục nhẹ:
//! - Phím **Win đơn** mở Start Menu riêng của TaskbarUI.
//! - `Win+S` mở bảng tìm kiếm của TaskbarUI.
//! - Mọi tổ hợp `Win+E`, `Win+R`, `Win+D`, `Win+L`, `Win+Shift+S`, ... đi qua nguyên vẹn.
//! - Hỗ trợ `Win+1..9` khi taskbar Windows đang ẩn.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_S, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HHOOK, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG,
    PostMessageW, PostThreadMessageW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
    WH_KEYBOARD_LL, WM_APP, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

pub const WM_APP_HOTKEY: u32 = WM_APP + 3;
/// `wParam`: 0 là phím Win đơn (Start), 1 là `Win+S` (Tìm kiếm).
pub const WM_APP_START_KEY: u32 = WM_APP + 5;

/// Phím chưa có chức năng (giống Pilune): chèn để Windows coi như đã bấm tổ hợp và không mở Start gốc.
const MASK_VK: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

static TARGET: AtomicIsize = AtomicIsize::new(0);
static NUMBER_KEYS: AtomicBool = AtomicBool::new(false);
static START_KEY: AtomicBool = AtomicBool::new(false);
static SEARCH_KEY: AtomicBool = AtomicBool::new(false);
/// Phím S của `Win+S` còn đang giữ: bỏ qua các lần lặp để bảng không đóng mở liên tục.
static SEARCH_HELD: AtomicBool = AtomicBool::new(false);
static THREAD_ID: AtomicU32 = AtomicU32::new(0);
/// Phím Win đang giữ và còn là bấm đơn hay không. Giữ lâu vẫn tính, như Windows.
static WIN_TAP: Mutex<Option<(u32, bool)>> = Mutex::new(None);

pub struct Hotkeys {
    thread: Option<JoinHandle<()>>,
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
        }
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
            if NUMBER_KEYS.load(Ordering::Acquire)
                && (b'1' as u32..=b'9' as u32).contains(&kbd.vkCode)
                && win_down()
            {
                send_mask_tap();
                if notify(WM_APP_HOTKEY, (kbd.vkCode - b'1' as u32 + 1) as usize) {
                    return LRESULT(1);
                }
            }
            // `Win+Shift+S` (chụp màn hình) và các tổ hợp khác vẫn là của Windows.
            if SEARCH_KEY.load(Ordering::Acquire)
                && kbd.vkCode == u32::from(VK_S.0)
                && win_down()
                && ![VK_SHIFT, VK_CONTROL, VK_MENU].into_iter().any(held)
            {
                if SEARCH_HELD.swap(true, Ordering::AcqRel) {
                    return LRESULT(1);
                }
                send_mask_tap();
                if notify(WM_APP_START_KEY, 1) {
                    return LRESULT(1);
                }
            }
        } else if !injected && is_up && kbd.vkCode == u32::from(VK_S.0) {
            SEARCH_HELD.store(false, Ordering::Release);
        }
    }
    // SAFETY: Chuyển tiếp mọi phím khác nguyên vẹn cho Windows.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}
