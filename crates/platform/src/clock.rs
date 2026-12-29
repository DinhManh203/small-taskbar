//! Đọc giờ địa phương từ Windows (`GetLocalTime`).

use taskbar_core::clock::LocalTime;
use windows::Win32::System::SystemInformation::GetLocalTime;

pub fn now() -> LocalTime {
    // SAFETY: `GetLocalTime` không nhận con trỏ và luôn trả `SYSTEMTIME` hợp lệ.
    let st = unsafe { GetLocalTime() };
    LocalTime {
        year: st.wYear,
        month: st.wMonth as u8,
        day: st.wDay as u8,
        weekday: st.wDayOfWeek as u8,
        hour: st.wHour as u8,
        minute: st.wMinute as u8,
        second: st.wSecond as u8,
        millisecond: st.wMilliseconds,
    }
}
