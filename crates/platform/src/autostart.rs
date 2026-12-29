//! Khởi động cùng Windows qua khoá `Run` của người dùng hiện tại (không cần quyền quản trị).

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, GetLastError, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::{HSTRING, PCWSTR, w};

const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
/// Nơi Task Manager ghi việc người dùng tắt một mục khởi động.
const APPROVED_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
const VALUE: PCWSTR = w!("TaskbarUI");

fn command() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(format!("\"{}\"", exe.display()))
}

/// Mục khởi động đang trỏ đúng bản này và không bị tắt trong Task Manager.
pub fn is_enabled() -> bool {
    let mut path = [0u16; 1024];
    let mut size = size_of_val(&path) as u32;
    // SAFETY: Bộ đệm và kích thước (byte) khớp nhau, sống suốt lời gọi.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            VALUE,
            RRF_RT_REG_SZ,
            None,
            Some(path.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if read != ERROR_SUCCESS {
        return false;
    }
    let saved = String::from_utf16_lossy(&path[..(size as usize / 2).saturating_sub(1)]);
    command().is_some_and(|c| c.to_lowercase() == saved.to_lowercase()) && !blocked_by_user()
}

fn blocked_by_user() -> bool {
    let mut flags = [0u8; 12];
    let mut size = flags.len() as u32;
    // SAFETY: Như trên.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            APPROVED_KEY,
            VALUE,
            RRF_RT_REG_BINARY,
            None,
            Some(flags.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    read == ERROR_SUCCESS && flags[0] & 1 == 1
}

pub fn set_enabled(on: bool) -> windows::core::Result<()> {
    if on {
        let Some(cmd) = command().map(HSTRING::from) else {
            return Err(ERROR_FILE_NOT_FOUND.into());
        };
        let bytes = (cmd.len() as u32 + 1) * 2;
        // SAFETY: `HSTRING` luôn kết thúc bằng 0 nên đọc `len + 1` ký tự là hợp lệ.
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE, REG_SZ.0, Some(cmd.as_ptr().cast()), bytes) }.ok()?;
    } else {
        // SAFETY: Chỉ xoá giá trị mang tên của ứng dụng này.
        ignore_missing(unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE) })?;
    }
    // Bật lại thì bỏ cả dấu "đã tắt" của Task Manager; tắt thì không để lại dấu thừa.
    // SAFETY: Như trên.
    ignore_missing(unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, APPROVED_KEY, VALUE) })
}

fn ignore_missing(code: WIN32_ERROR) -> windows::core::Result<()> {
    if code == ERROR_FILE_NOT_FOUND { Ok(()) } else { code.ok() }
}

/// Chỉ cho một thanh chạy mỗi phiên đăng nhập. Trả về `false` nếu đã có thanh khác.
pub fn claim_single_instance() -> bool {
    // SAFETY: Handle cố ý giữ tới khi tiến trình kết thúc; Windows tự thu hồi.
    unsafe {
        match CreateMutexW(None, false, w!("Local\\TaskbarUI.Instance")) {
            Ok(_) => GetLastError() != ERROR_ALREADY_EXISTS,
            Err(_) => true,
        }
    }
}
