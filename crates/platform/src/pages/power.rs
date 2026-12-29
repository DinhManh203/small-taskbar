//! Pin và chế độ nguồn, đúng ba mức trong Cài đặt Windows.

use taskbar_core::pages::{PageRow, RowKind};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::core::{GUID, PCSTR, s, w};

use super::Outcome;

const EFFICIENCY: GUID = GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a);
const BALANCED: GUID = GUID::zeroed();
const PERFORMANCE: GUID = GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238);

const MODES: [(&str, GUID, &str, &str); 3] = [
    ("eco", EFFICIENCY, "\u{EC0A}", "Tiết kiệm điện nhất"),
    ("balanced", BALANCED, "\u{E9E9}", "Cân bằng"),
    ("fast", PERFORMANCE, "\u{EC4A}", "Hiệu suất cao nhất"),
];

/// Hai hàm này có từ Windows 10 1709 nhưng không nằm trong thư viện chuẩn, nên tìm lúc chạy.
fn powrprof(name: PCSTR) -> Option<unsafe extern "system" fn() -> isize> {
    // SAFETY: `powrprof.dll` là thư viện hệ thống, giữ nạp suốt đời tiến trình.
    unsafe { GetProcAddress(LoadLibraryW(w!("powrprof.dll")).ok()?, name) }
}

fn current() -> Option<GUID> {
    let raw = powrprof(s!("PowerGetActualOverlayScheme"))?;
    let mut mode = GUID::zeroed();
    // SAFETY: Chữ ký thật là `DWORD PowerGetActualOverlayScheme(GUID*)`.
    let code = unsafe {
        let get: unsafe extern "system" fn(*mut GUID) -> u32 = std::mem::transmute(raw);
        get(&mut mode)
    };
    (code == 0).then_some(mode)
}

pub(super) fn pick(id: &str) -> Outcome {
    let failed = "Windows không cho đổi chế độ này";
    let &(_, mode, ..) = MODES.iter().find(|m| m.0 == id).ok_or(failed)?;
    let raw = powrprof(s!("PowerSetActiveOverlayScheme")).ok_or(failed)?;
    // SAFETY: Chữ ký thật là `DWORD PowerSetActiveOverlayScheme(GUID)`, truyền theo giá trị.
    let code = unsafe {
        let set: unsafe extern "system" fn(GUID) -> u32 = std::mem::transmute(raw);
        set(mode)
    };
    if code == 0 { Ok(()) } else { Err(failed) }
}

fn battery_row() -> Option<PageRow> {
    let mut st = SYSTEM_POWER_STATUS::default();
    // SAFETY: `st` hợp lệ trên stack.
    unsafe { GetSystemPowerStatus(&mut st) }.ok()?;
    if st.BatteryFlag & 128 != 0 || st.BatteryLifePercent > 100 {
        return None;
    }
    let mut detail = match (st.ACLineStatus == 1, st.BatteryFlag & 8 != 0) {
        (true, true) => "Đang sạc".to_string(),
        (true, false) => "Đang cắm điện".to_string(),
        _ => match st.BatteryLifeTime {
            u32::MAX => "Đang dùng pin".to_string(),
            left => format!("Còn khoảng {} giờ {} phút", left / 3600, left % 3600 / 60),
        },
    };
    if st.SystemStatusFlag == 1 {
        detail.push_str(" · Tiết kiệm pin đang bật");
    }
    let title = format!("Pin {}%", st.BatteryLifePercent);
    Some(PageRow::new("", "\u{E83F}", title, RowKind::Info).detail(detail))
}

pub(super) fn rows() -> Vec<PageRow> {
    let mut out: Vec<PageRow> = battery_row().into_iter().collect();
    if let Some(now) = current() {
        out.push(PageRow::heading("Chế độ nguồn"));
        out.extend(MODES.iter().map(|&(id, mode, icon, title)| {
            PageRow::new(id, icon, title, RowKind::Choice { on: mode == now })
        }));
    }
    out
}
