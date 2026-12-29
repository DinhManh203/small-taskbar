//! Mở các bảng gốc của Windows (Start, Tìm kiếm, Trung tâm thông báo, Quick Settings) khi
//! taskbar gốc bị ẩn, và nhận biết chúng để thanh không chiếm chỗ.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_ESCAPE, VK_F24, VK_LWIN, VK_S, VK_X};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowRect, PostMessageW, SC_TASKLIST, WM_SYSCOMMAND,
};

use crate::display::MonitorRect;
use crate::{apps, start_apps, taskbar};

const NOTIFICATIONS_URI: &str = "ms-actioncenter:";
const FOCUS_HOTKEY: i32 = 1;
const SEARCH_WAIT: Duration = Duration::from_secs(3);
/// Ô gõ mà Search gốc vẽ ở chỗ taskbar, tính từ mép trái bảng Search (DIP).
const SEARCH_BOX: (f32, f32) = (12.0, 232.0);

/// `SC_TASKLIST` là lệnh mở Start được Windows công bố; không cần giả lập phím.
pub fn open_start() {
    mark_asked();
    let sent = taskbar::explorer_tray().is_some_and(|tray| {
        // SAFETY: Gửi lệnh hệ thống tới taskbar của Explorer, không chờ trả lời.
        unsafe { PostMessageW(Some(tray), WM_SYSCOMMAND, WPARAM(SC_TASKLIST as usize), LPARAM(0)) }.is_ok()
    });
    if !sent {
        apps::press_keys(&[VK_LWIN]);
    }
}

/// Start hoặc Search gốc do thanh tự mở, để không giành lại chính nó.
#[derive(Clone, Copy)]
struct Asked {
    /// Lúc yêu cầu mở, rồi là lần gần nhất thấy nó ở trước.
    at: Instant,
    seen: bool,
}

/// Search gốc có thể rời foreground một thoáng khi đang mở hoặc đang nhận chữ.
const SEARCH_BLINK: Duration = Duration::from_millis(500);

impl Asked {
    /// Trạng thái sau khi thấy Search đang (`open`) hoặc không ở trước; `None` là yêu cầu đã xong.
    fn observe(self, open: bool, now: Instant) -> Option<Self> {
        let limit = if self.seen { SEARCH_BLINK } else { SEARCH_WAIT };
        match now.saturating_duration_since(self.at) < limit {
            true if open => Some(Self { at: now, seen: true }),
            true => Some(self),
            false => None,
        }
    }
}

struct Watch {
    asked: Option<Asked>,
    /// Lần quét trước Search có ở trước không.
    was_open: bool,
}

static WATCH: Mutex<Watch> = Mutex::new(Watch { asked: None, was_open: false });

fn mark_asked() {
    if let Ok(mut watch) = WATCH.lock() {
        *watch = Watch { asked: Some(Asked { at: Instant::now(), seen: false }), was_open: false };
    }
}

/// Start hoặc Search gốc (chung một cửa sổ) đang ở trước mà không phải do thanh mở. Xảy ra khi bấm phím
/// Windows hay `Win+S` trong ứng dụng quyền quản trị: Windows không cho thanh thấy phím đó.
pub fn search_uninvited() -> bool {
    let open = search_is_foreground();
    let Ok(mut watch) = WATCH.lock() else {
        return false;
    };
    let now = Instant::now();
    // Mọi lần đổi foreground đều gọi vào đây, nên hai lần liền cùng thấy Search nghĩa là nó chưa rời đi;
    // lần thấy cuối được tính tới tận lúc nó rời.
    if watch.was_open
        && let Some(a) = watch.asked.as_mut().filter(|a| a.seen)
    {
        a.at = now;
    }
    watch.was_open = open;
    watch.asked = watch.asked.and_then(|a| a.observe(open, now));
    open && watch.asked.is_none()
}

/// Đóng Search gốc để bảng của thanh thế chỗ. Windows không cho giành focus từ bảng đang mở, và chỉ cho
/// tiến trình vừa nhận phím đổi focus; phím nóng tạm `F24` do ta tự bấm cho thanh quyền đó.
pub fn dismiss_search(bar: HWND) {
    // SAFETY: Phím nóng gắn với cửa sổ của ta, gỡ trong `finish_dismiss`.
    unsafe {
        let _ = RegisterHotKey(Some(bar), FOCUS_HOTKEY, MOD_NOREPEAT, u32::from(VK_F24.0));
    }
    apps::press_keys(&[VK_ESCAPE]);
    apps::press_keys(&[VK_F24]);
}

pub fn finish_dismiss(bar: HWND) {
    // SAFETY: Gỡ đúng phím nóng đã đăng ký ở trên.
    unsafe {
        let _ = UnregisterHotKey(Some(bar), FOCUS_HOTKEY);
    }
}

/// Mở tìm kiếm của Windows và gõ sẵn `query`. Dùng đúng phím tắt để Explorer tự mở: `ms-search:` có lúc
/// không mở được.
pub fn search_windows(query: &str) {
    mark_asked();
    apps::press_keys(&[VK_LWIN, VK_S]);
    if query.is_empty() {
        return;
    }
    let query = query.to_owned();
    std::thread::spawn(move || {
        let start = Instant::now();
        while !search_is_foreground() {
            if start.elapsed() > SEARCH_WAIT {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        apps::type_text(&query);
    });
}

pub fn search_is_foreground() -> bool {
    // SAFETY: Chỉ truy vấn cửa sổ foreground.
    let fg = unsafe { GetForegroundWindow() };
    is_shell_class(&class_of(fg))
        && apps::process_exe_path(fg).is_some_and(|exe| exe.to_ascii_lowercase().ends_with(r"\searchhost.exe"))
}

pub fn open_notifications() {
    start_apps::launch(NOTIFICATIONS_URI);
}

/// Menu `Win+X` của nút Start.
pub fn open_quick_links() {
    apps::press_keys(&[VK_LWIN, VK_X]);
}

pub(crate) fn class_of(hwnd: HWND) -> String {
    let mut class = [0u16; 64];
    // SAFETY: Bộ đệm nằm trên stack; handle không còn thì trả về 0 ký tự.
    let n = unsafe { GetClassNameW(hwnd, &mut class) } as usize;
    String::from_utf16_lossy(&class[..n])
}

/// Lớp phủ kín màn hình của chính Windows (Task View, Alt+Tab), không phải game hay video.
pub(crate) fn is_overlay_class(class: &str) -> bool {
    matches!(class, "XamlExplorerHostIslandWindow" | "ForegroundStaging" | "MultitaskingViewFrame")
}

/// Bảng nổi của Windows (Start, Search, Thông báo, Task View) chứ không phải cửa sổ ứng dụng.
pub(crate) fn is_shell_class(class: &str) -> bool {
    class == "Windows.UI.Core.CoreWindow" || is_overlay_class(class)
}

pub fn overlay_is_foreground() -> bool {
    // SAFETY: Chỉ truy vấn cửa sổ foreground.
    is_overlay_class(&class_of(unsafe { GetForegroundWindow() }))
}

/// Mép trái và phải (điểm ảnh màn hình) của ô gõ khi Search gốc đang mở và vẽ ô đó đè lên chỗ taskbar.
pub fn search_box(mon: MonitorRect) -> Option<(i32, i32)> {
    if !search_is_foreground() {
        return None;
    }
    let mut r = RECT::default();
    // SAFETY: `r` nằm trên stack.
    unsafe { GetWindowRect(GetForegroundWindow(), &mut r) }.ok()?;
    search_box_in(mon, r)
}

/// Mở từ Start thì bảng dừng trên taskbar và có ô gõ riêng ở đầu, không đè lên thanh.
fn search_box_in(mon: MonitorRect, r: RECT) -> Option<(i32, i32)> {
    let here = r.left >= mon.x && r.left < mon.x + mon.w;
    (here && r.bottom >= mon.y + mon.h).then(|| {
        let at = |dip: f32| r.left + (dip * mon.scale).round() as i32;
        (at(SEARCH_BOX.0), at(SEARCH_BOX.1))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requested_search_survives_a_blink() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let asked = Asked { at: t0, seen: false };
        // Mở chậm vẫn được tính là do thanh mở.
        let waiting = asked.observe(false, t0 + ms(2_000)).unwrap();
        let open = waiting.observe(true, t0 + ms(2_500)).unwrap();
        // Rời foreground một thoáng rồi trở lại: vẫn là yêu cầu cũ.
        let blink = open.observe(false, t0 + ms(2_510)).unwrap();
        assert!(blink.observe(true, t0 + ms(2_800)).is_some());
        // Đóng hẳn rồi mới mở lại: không còn là do thanh mở.
        assert!(blink.observe(true, t0 + ms(3_100)).is_none());
        // Yêu cầu không mở được thì hết hạn.
        assert!(asked.observe(true, t0 + ms(3_100)).is_none());
    }

    #[test]
    fn only_search_reaching_the_screen_edge_covers_the_bar() {
        let mon = MonitorRect { x: 0, y: 0, w: 1920, h: 1080, scale: 1.0 };
        let rect = |left, bottom| RECT { left, top: 142, right: left + 858, bottom };
        assert_eq!(search_box_in(mon, rect(663, 1080)), Some((675, 895)));
        assert_eq!(search_box_in(mon, rect(531, 1030)), None);
        assert_eq!(search_box_in(mon, rect(2583, 1080)), None);
    }

    #[test]
    fn task_view_is_not_a_fullscreen_app() {
        assert!(is_overlay_class("XamlExplorerHostIslandWindow"));
        assert!(!is_overlay_class("Chrome_WidgetWin_1"));
    }
}
