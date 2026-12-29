//! Dữ liệu và lệnh của bảng điều khiển nhanh: bộ thu phát Wi-Fi/Bluetooth và độ sáng màn hình.

use taskbar_core::data::{QuickStatus, RadioKind, RadioStatus};
use windows::Devices::Radios::{Radio, RadioKind as WinRadioKind, RadioState};
use windows::Win32::Devices::Display::{
    IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS, IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS,
};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::core::w;

/// Đọc toàn bộ trạng thái. Chờ WinRT trả lời nên chỉ gọi ở luồng nền.
pub fn snapshot() -> QuickStatus {
    QuickStatus {
        wifi: radio_status(RadioKind::Wifi),
        bluetooth: radio_status(RadioKind::Bluetooth),
        brightness: read_brightness(),
    }
}

fn find_radio(kind: RadioKind) -> Option<Radio> {
    let want = match kind {
        RadioKind::Wifi => WinRadioKind::WiFi,
        RadioKind::Bluetooth => WinRadioKind::Bluetooth,
    };
    let radios = Radio::GetRadiosAsync().ok()?.join().ok()?;
    radios.into_iter().find(|r| r.Kind() == Ok(want))
}

fn radio_status(kind: RadioKind) -> RadioStatus {
    match find_radio(kind).and_then(|r| r.State().ok()) {
        Some(RadioState::On) => RadioStatus::On,
        Some(_) => RadioStatus::Off,
        None => RadioStatus::Missing,
    }
}

/// Bật/tắt bộ thu phát. Chờ Windows xử lý nên chỉ gọi ở luồng nền; gọi `snapshot` sau đó để biết kết quả thật.
pub fn set_radio(kind: RadioKind, on: bool) {
    let state = if on { RadioState::On } else { RadioState::Off };
    if let Some(op) = find_radio(kind).and_then(|r| r.SetStateAsync(state).ok()) {
        let _ = op.join();
    }
}

/// `DISPLAY_BRIGHTNESS`: byte đầu chọn nguồn điện (1 = pin, 2 = sạc, 3 = cả hai), rồi mức pin và mức sạc.
type DisplayBrightness = [u8; 3];
const POLICY_BOTH: u8 = 3;

fn with_lcd<T>(run: impl FnOnce(HANDLE) -> Option<T>) -> Option<T> {
    // SAFETY: Mở thiết bị màn hình tích hợp và luôn đóng handle sau khi dùng.
    unsafe {
        let lcd = CreateFileW(
            w!(r"\\.\LCD"),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
        .ok()?;
        let out = run(lcd);
        let _ = CloseHandle(lcd);
        out
    }
}

pub fn read_brightness() -> Option<u8> {
    with_lcd(|lcd| {
        let mut data: DisplayBrightness = [0; 3];
        let mut got = 0u32;
        // SAFETY: Bộ đệm ra dài đúng kích thước khai báo.
        unsafe {
            DeviceIoControl(
                lcd,
                IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS,
                None,
                0,
                Some(data.as_mut_ptr().cast()),
                data.len() as u32,
                Some(&mut got),
                None,
            )
        }
        .ok()?;
        let [source, battery, plugged] = data;
        (got as usize == data.len()).then(|| if source == 1 { battery } else { plugged }.min(100))
    })
}

pub fn set_brightness(percent: u8) {
    let level = percent.min(100);
    let data: DisplayBrightness = [POLICY_BOTH, level, level];
    with_lcd(|lcd| {
        // SAFETY: Bộ đệm vào dài đúng kích thước khai báo.
        unsafe {
            DeviceIoControl(
                lcd,
                IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS,
                Some(data.as_ptr().cast()),
                data.len() as u32,
                None,
                0,
                None,
                None,
            )
        }
        .ok()
    });
}

#[cfg(test)]
mod tests {
    /// Chỉ đọc, phụ thuộc phần cứng: `cargo test -p taskbar-platform -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn prints_quick_status() {
        println!("{:?}", super::snapshot());
    }
}
