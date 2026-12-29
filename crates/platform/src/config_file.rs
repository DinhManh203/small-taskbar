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

pub fn load_or_create() -> Config {
    let Some(path) = config_path() else {
        return Config::default();
    };
    match fs::read_to_string(&path) {
        Ok(text) => Config::parse_toml(&text),
        Err(_) => {
            let cfg = Config::default();
            let _ = save(&cfg);
            cfg
        }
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
