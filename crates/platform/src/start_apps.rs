//! Quét danh sách ứng dụng Start Menu thật (`.lnk` và app Store) kèm icon và lệnh nguồn an toàn.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use taskbar_core::start::{PowerKind, StartApp, fold_vi};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_CommonPrograms, FOLDERID_Programs, FOLDERID_RoamingAppData, IEnumShellItems, IShellItem,
    KF_FLAG_DEFAULT, SHCreateItemFromParsingName, SHGetKnownFolderPath, SIGDN,
    SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING, ShellExecuteW,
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

fn walk_links(dir: &Path, root: &Path, icon_px: u32, seen: &mut HashSet<String>, out: &mut Vec<StartApp>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_links(&path, root, icon_px, seen, out);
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
        let icon = icons::path_icon_pic(&path_str, icon_px);
        out.push(StartApp {
            name: name.to_string(),
            path: path_str,
            system: is_system_tool(name, &folder),
            pinned: false,
            folder,
            icon,
        });
    }
}

fn is_system_tool(name: &str, folder: &str) -> bool {
    const FOLDERS: [&str; 6] = [
        "Administrative Tools",
        "System Tools",
        "Windows Kits",
        "Windows PowerShell",
        "Accessibility",
        "Windows System",
    ];
    name == "Administrative Tools" || FOLDERS.contains(&folder)
}

/// Đánh dấu app đang ghim trên taskbar Windows; app chỉ có ở đó (File Explorer) được thêm mới.
fn mark_pinned(icon_px: u32, out: &mut Vec<StartApp>) {
    let Some(roaming) = known_dir(&FOLDERID_RoamingAppData) else {
        return;
    };
    let dir = roaming.join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar");
    let mut pins = Vec::new();
    walk_links(&dir, &dir, icon_px, &mut HashSet::new(), &mut pins);
    for pin in pins {
        match out.iter_mut().find(|a| a.name.eq_ignore_ascii_case(&pin.name)) {
            Some(app) => app.pinned = true,
            None => out.push(StartApp { pinned: true, ..pin }),
        }
    }
}

fn item_name(item: &IShellItem, kind: SIGDN) -> Option<String> {
    // SAFETY: Chuỗi do Shell cấp, sao chép xong giải phóng bằng `CoTaskMemFree`.
    unsafe {
        let raw = item.GetDisplayName(kind).ok()?;
        let text = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        text
    }
}

/// Ứng dụng đi kèm Windows 11, nhận ra bằng AUMID (gói Store ghi phần đứng trước `_`) nên không phụ
/// thuộc ngôn ngữ máy. Công cụ quản trị nằm gọn trong "Windows Tools".
const DEFAULT_APPS: [&str; 24] = [
    "Microsoft.Windows.Explorer",
    "windows.immersivecontrolpanel",
    "MSEdge",
    "Microsoft.WindowsStore",
    "Microsoft.WindowsCalculator",
    "Microsoft.WindowsCamera",
    "Microsoft.WindowsNotepad",
    "Microsoft.Paint",
    "Microsoft.ScreenSketch",
    "Microsoft.Windows.Photos",
    "Microsoft.ZuneMusic",
    "Microsoft.WindowsAlarms",
    "Microsoft.WindowsSoundRecorder",
    "Microsoft.MicrosoftStickyNotes",
    "Microsoft.BingWeather",
    "Microsoft.OutlookForWindows",
    "Microsoft.WindowsTerminal",
    "Microsoft.YourPhone",
    "Microsoft.SecHealthUI",
    "Microsoft.GetHelp",
    "Microsoft.GamingApp",
    "MicrosoftCorporationII.QuickAssist",
    "Microsoft.Windows.ControlPanel",
    "Microsoft.Windows.AdministrativeTools",
];

fn is_default_app(aumid: &str) -> bool {
    let package = aumid.split_once('!').and_then(|(family, _)| family.rsplit_once('_')).map_or(aumid, |(name, _)| name);
    DEFAULT_APPS.iter().any(|id| id.eq_ignore_ascii_case(package))
}

/// App Store/UWP: có `!` trong AUMID và không kèm file `.lnk`.
fn is_store_app(aumid: &str) -> bool {
    aumid.contains('!')
}

/// Liệt kê `shell:AppsFolder`, chỉ lấy ứng dụng có AUMID thoả `keep`.
fn scan_apps_folder(keep: fn(&str) -> bool, icon_px: u32, seen: &mut HashSet<String>, out: &mut Vec<StartApp>) {
    // SAFETY: Duyệt thư mục ảo của Shell trên luồng quét đã khởi tạo COM.
    let items: Option<IEnumShellItems> = unsafe {
        SHCreateItemFromParsingName::<_, _, IShellItem>(w!("shell:AppsFolder"), None)
            .and_then(|folder| folder.BindToHandler(None, &BHID_EnumItems))
            .ok()
    };
    let Some(items) = items else {
        return;
    };
    loop {
        let mut slot = [None];
        // SAFETY: `slot` nhận tối đa một phần tử mỗi lượt.
        if unsafe { items.Next(&mut slot, None) }.is_err() {
            return;
        }
        let Some(item) = slot[0].take() else {
            return;
        };
        let (Some(name), Some(aumid)) = (
            item_name(&item, SIGDN_NORMALDISPLAY),
            item_name(&item, SIGDN_PARENTRELATIVEPARSING),
        ) else {
            continue;
        };
        if !keep(&aumid) || is_noise(&name) || !seen.insert(name.to_lowercase()) {
            continue;
        }
        let path = format!(r"shell:AppsFolder\{aumid}");
        let icon = icons::path_icon_pic(&path, icon_px);
        out.push(StartApp { name, path, folder: String::new(), icon, pinned: false, system: false });
    }
}

/// Danh sách cho Start Menu, sắp theo bảng chữ cái không dấu: chỉ ứng dụng có sẵn của Windows, hoặc
/// (`all`) mọi shortcut trong Start Menu hệ thống/người dùng cùng app Store.
pub fn scan_start_apps(all: bool, icon_px: u32) -> Vec<StartApp> {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    // SAFETY: Khởi tạo COM STA trên luồng quét để `SHGetFileInfoW` lấy icon ổn định;
    // chỉ gọi `CoUninitialize` khi chính hàm này khởi tạo thành công.
    let uninit = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    if all {
        for id in [&FOLDERID_Programs, &FOLDERID_CommonPrograms] {
            if let Some(root) = known_dir(id) {
                walk_links(&root, &root, icon_px, &mut seen, &mut out);
            }
        }
        scan_apps_folder(is_store_app, icon_px, &mut seen, &mut out);
        mark_pinned(icon_px, &mut out);
    } else {
        scan_apps_folder(is_default_app, icon_px, &mut seen, &mut out);
    }
    out.sort_by_cached_key(|a| fold_vi(&a.name));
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

/// Mở một trang Cài đặt Windows, ví dụ `ms-settings:bluetooth`.
pub fn open_settings(page: &str) {
    launch(page);
}

pub fn open_task_manager() {
    // SAFETY: Khởi chạy Task Manager mặc định của Windows.
    unsafe {
        let _ = ShellExecuteW(None, w!("open"), w!("taskmgr.exe"), None, None, SW_SHOWNORMAL);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_apps_shipped_with_windows() {
        for id in [
            "Microsoft.Windows.Explorer",
            "MSEdge",
            "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
            "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel",
        ] {
            assert!(is_default_app(id), "{id}");
        }
        for id in ["Chrome", "Microsoft.VisualStudioCode", "Claude_pzs8sxrjxfjjc!Claude", "com.vng.zalo"] {
            assert!(!is_default_app(id), "{id}");
        }
    }
}
