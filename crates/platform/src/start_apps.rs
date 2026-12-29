//! Quét danh sách ứng dụng Start Menu thật (`.lnk`) kèm icon và lệnh nguồn an toàn.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use taskbar_core::start::{PowerKind, StartApp};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_Programs, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
    ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, w};

use crate::icons;

fn known_dir(id: &windows::core::GUID) -> Option<PathBuf> {
    // SAFETY: Chuỗi đường dẫn do Shell cấp, sao chép xong giải phóng bằng `CoTaskMemFree`.
    unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = PathBuf::from(OsString::from_wide(raw.as_wide()));
        CoTaskMemFree(Some(raw.0.cast()));
        Some(path)
    }
}

fn is_noise(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    ["uninstall", "unins0", "readme", "release notes", "license", "documentation", "manual", "website", "homepage"]
        .iter()
        .any(|pat| low.contains(pat))
}

fn walk_links(dir: &Path, root: &Path, seen: &mut HashSet<String>, out: &mut Vec<StartApp>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_links(&path, root, seen, out);
            continue;
        }
        let is_lnk = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk") || e.eq_ignore_ascii_case("url"));
        if !is_lnk {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let name = stem.trim();
        if name.is_empty() || is_noise(name) {
            continue;
        }
        let key = name.to_lowercase();
        if !seen.insert(key) {
            continue;
        }
        let folder = path
            .parent()
            .and_then(|p| p.strip_prefix(root).ok())
            .and_then(|rel| rel.components().next())
            .and_then(|c| c.as_os_str().to_str())
            .unwrap_or("")
            .to_string();
        let path_str = path.to_string_lossy().into_owned();
        let icon = icons::path_icon_pic(&path_str, 32);
        out.push(StartApp {
            name: name.to_string(),
            path: path_str,
            folder,
            icon,
        });
    }
}

/// Quét toàn bộ shortcut trong Start Menu hệ thống và người dùng, sắp theo bảng chữ cái.
pub fn scan_start_apps() -> Vec<StartApp> {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    // SAFETY: Khởi tạo COM STA trên luồng quét để `SHGetFileInfoW` lấy icon ổn định;
    // chỉ gọi `CoUninitialize` khi chính hàm này khởi tạo thành công.
    let uninit = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for id in [&FOLDERID_Programs, &FOLDERID_CommonPrograms] {
        if let Some(root) = known_dir(id) {
            walk_links(&root, &root, &mut seen, &mut out);
        }
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    if uninit {
        // SAFETY: Khớp 1-1 với `CoInitializeEx` phía trên trên cùng luồng.
        unsafe { CoUninitialize() };
    }
    out
}

pub fn launch(path: &str) {
    let target = HSTRING::from(path);
    // SAFETY: Mở shortcut/ứng dụng người dùng chọn trong Start Menu.
    unsafe {
        let _ = ShellExecuteW(None, w!("open"), &target, None, None, SW_SHOWNORMAL);
    }
}

pub fn open_windows_settings() {
    // SAFETY: Mở trang Cài đặt Windows qua giao thức chuẩn `ms-settings:`.
    unsafe {
        let _ = ShellExecuteW(None, w!("open"), w!("ms-settings:"), None, None, SW_SHOWNORMAL);
    }
}

pub fn lock_pc() {
    let _ = Command::new("rundll32.exe")
        .arg("user32.dll,LockWorkStation")
        .spawn();
}

pub fn run_power(kind: PowerKind) {
    match kind {
        PowerKind::Sleep => {
            let _ = Command::new("rundll32.exe")
                .args(["powrprof.dll,SetSuspendState", "0,1,0"])
                .spawn();
        }
        PowerKind::Restart => {
            let _ = Command::new("shutdown").args(["/r", "/t", "0"]).spawn();
        }
        PowerKind::Shutdown => {
            let _ = Command::new("shutdown").args(["/s", "/t", "0"]).spawn();
        }
    }
}

pub fn username() -> String {
    std::env::var("USERNAME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "User".to_string())
}
