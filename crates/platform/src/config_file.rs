//! Đọc/ghi `%APPDATA%\TaskbarUI\config.toml`, thứ tự dock (`dock-order.txt`) và mở bằng trình soạn thảo mặc định.

use std::ffi::OsString;
use std::fs;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use taskbar_core::config::Config;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, w};

pub fn config_path() -> Option<PathBuf> {
    // SAFETY: Chuỗi UTF-16 do Shell cấp, sao chép xong giải phóng bằng `CoTaskMemFree`.
    unsafe {
        let raw = SHGetKnownFolderPath(&FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, None).ok()?;
        let dir = PathBuf::from(OsString::from_wide(raw.as_wide()));
        CoTaskMemFree(Some(raw.0.cast()));
        Some(dir.join("TaskbarUI").join("config.toml"))
    }
}

/// Cấu hình đang có trong file; `None` nếu file chưa có hoặc không đọc được lúc này.
pub fn load() -> Option<Config> {
    fs::read(config_path()?).ok().map(|bytes| Config::parse_toml(&decode(&bytes)))
}

/// Như `load`, chưa có file thì tạo file mặc định. File có mà không đọc được thì để nguyên, không ghi đè.
pub fn load_or_create() -> Option<Config> {
    let missing = config_path().is_some_and(|p| matches!(p.try_exists(), Ok(false)));
    if missing {
        let _ = save(&Config::default());
        return Some(Config::default());
    }
    load()
}

/// Trình soạn thảo có thể lưu thành UTF-16 hoặc bảng mã cũ của Windows.
fn decode(bytes: &[u8]) -> String {
    let wide = |unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..].as_chunks().0.iter().map(|&pair| unit(pair)).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFF, 0xFE, ..] => wide(u16::from_le_bytes),
        [0xFE, 0xFF, ..] => wide(u16::from_be_bytes),
        _ => String::from_utf8_lossy(bytes).trim_start_matches('\u{feff}').to_owned(),
    }
}

pub fn save(cfg: &Config) -> std::io::Result<()> {
    let Some(path) = config_path() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "Không tìm thấy thư mục AppData",
        ));
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("toml.tmp");
    fs::write(&tmp, cfg.to_toml())?;
    fs::rename(tmp, path)
}

fn dock_order_path() -> Option<PathBuf> {
    config_path().map(|p| p.with_file_name("dock-order.txt"))
}

/// Thứ tự ứng dụng trên thanh do người dùng kéo thả, mỗi dòng một mã ứng dụng.
pub fn load_dock_order() -> Vec<String> {
    let text = dock_order_path().and_then(|p| fs::read_to_string(p).ok()).unwrap_or_default();
    text.lines().filter(|l| !l.is_empty()).map(str::to_string).collect()
}

pub fn save_dock_order(order: &[String]) {
    if let Some(path) = dock_order_path() {
        let _ = fs::write(path, order.join("\n"));
    }
}

fn notices_seen_path() -> Option<PathBuf> {
    config_path().map(|p| p.with_file_name("notices-seen.txt"))
}

/// Mốc của thông báo mới nhất đã xem, để mở lại thanh không báo lại các thông báo cũ.
pub fn load_notices_seen() -> i64 {
    let text = notices_seen_path().and_then(|p| fs::read_to_string(p).ok());
    text.and_then(|t| t.trim().parse().ok()).unwrap_or(0)
}

pub fn save_notices_seen(at: i64) {
    if let Some(path) = notices_seen_path() {
        let _ = fs::write(path, at.to_string());
    }
}

pub fn open_in_editor() {
    let Some(path) = config_path() else {
        return;
    };
    if !path.exists() {
        let _ = save(&Config::default());
    }
    let target = HSTRING::from(path.as_os_str());
    // SAFETY: Mở file cấu hình cục bộ bằng trình soạn mặc định của Windows.
    unsafe {
        let _ = ShellExecuteW(None, w!("open"), &target, None, None, SW_SHOWNORMAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_files_saved_in_other_encodings() {
        let text = "[bar]\nheight = 44\n# chú thích\n";
        let units = || text.encode_utf16();
        let le: Vec<u8> = [0xFF, 0xFE].into_iter().chain(units().flat_map(u16::to_le_bytes)).collect();
        let be: Vec<u8> = [0xFE, 0xFF].into_iter().chain(units().flat_map(u16::to_be_bytes)).collect();
        let bom: Vec<u8> = [0xEF, 0xBB, 0xBF].into_iter().chain(text.bytes()).collect();
        for bytes in [le, be, bom, text.as_bytes().to_vec(), b"[bar]\nheight = 44\n# ch\xFA\n".to_vec()] {
            assert_eq!(Config::parse_toml(&decode(&bytes)).height, 44.0);
        }
    }
}
