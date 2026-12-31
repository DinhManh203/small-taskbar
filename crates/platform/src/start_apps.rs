//! Quét danh sách ứng dụng của Windows (`shell:AppsFolder`) kèm icon, mức hay dùng và lệnh nguồn an toàn.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::mem::size_of;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use taskbar_core::data::Pic;
use taskbar_core::settings;
use taskbar_core::start::{Kind, PowerKind, StartApp, fold_vi};
use windows::Win32::Storage::EnhancedStorage::PKEY_Link_TargetParsingPath;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_PublicDesktop,
    FOLDERID_RoamingAppData, IEnumShellItems, IShellItem, IShellItem2, KF_FLAG_DEFAULT,
    SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC, SHCreateItemFromParsingName, SHELLEXECUTEINFOW,
    SHGetKnownFolderPath, SHOpenFolderAndSelectItems, SHParseDisplayName, SIGDN, SIGDN_NORMALDISPLAY,
    SIGDN_PARENTRELATIVEPARSING, ShellExecuteExW, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY, SW_SHOWNORMAL};
use windows::core::{HSTRING, Interface, PCWSTR, w};

use crate::{icons, usage};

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
    const WORDS: [&str; 7] = ["uninstall", "readme", "license", "documentation", "manual", "website", "homepage"];
    let low = name.to_lowercase();
    // So cả từ: "Revo Uninstaller" là một ứng dụng thật.
    low.contains("release notes")
        || low
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w.starts_with("unins0") || WORDS.contains(&w.strip_suffix('s').unwrap_or(w)))
}

/// Tên các ứng dụng đang ghim trên taskbar Windows, viết thường.
fn pinned_names() -> HashSet<String> {
    let dir = known_dir(&FOLDERID_RoamingAppData)
        .map(|roaming| roaming.join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"));
    let entries = dir.and_then(|d| fs::read_dir(d).ok());
    entries
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some(e.path().file_stem()?.to_str()?.to_lowercase()))
        .collect()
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

/// Mục trong Start Menu nhưng không phải ứng dụng: trang web, tài liệu đi kèm.
fn is_document(id: &str) -> bool {
    let low = id.to_ascii_lowercase();
    low.starts_with("http:")
        || low.starts_with("https:")
        || [".url", ".txt", ".htm", ".html", ".chm", ".pdf", ".rtf"].iter().any(|ext| low.ends_with(ext))
}

/// Công cụ quản trị/lập trình ít dùng: nằm trong thư mục Windows hoặc bộ Windows Kits.
fn is_system_tool(target: &str) -> bool {
    let low = target.to_lowercase();
    let windir = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()).to_lowercase();
    low.starts_with(&format!(r"{windir}\")) || low.contains(r"\windows kits\")
}

/// Trình cài đặt, gỡ và cập nhật Windows còn nhớ đã chạy: không phải ứng dụng để mở lại.
fn is_installer(path: &str) -> bool {
    let low = path.to_lowercase();
    let file = low.rsplit('\\').next().unwrap_or("");
    low.contains(r"\temp\") || file.starts_with("un.") || ["setup", "install", "update"].iter().any(|w| file.contains(w))
}

/// Lối tắt trên Desktop và trong Start Menu đã có mặt trong danh sách ứng dụng.
pub(crate) fn is_app_shortcut(path: &str) -> bool {
    let path = Path::new(path);
    let shortcut = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk") || e.eq_ignore_ascii_case("url"));
    let within = |id| known_dir(id).is_some_and(|dir| path.starts_with(dir));
    let on_desktop = |id| known_dir(id).is_some_and(|dir| path.parent() == Some(dir.as_path()));
    shortcut
        && (within(&FOLDERID_Programs)
            || within(&FOLDERID_CommonPrograms)
            || on_desktop(&FOLDERID_Desktop)
            || on_desktop(&FOLDERID_PublicDesktop))
}

/// Lối tắt mở ra ứng dụng, thư mục hay tệp; địa chỉ như `steam://` không có `target` và là ứng dụng.
fn shortcut_kind(target: Option<&Path>) -> Kind {
    let runs = |e: &std::ffi::OsStr| ["exe", "bat", "cmd", "msc"].iter().any(|x| e.eq_ignore_ascii_case(x));
    match target {
        Some(t) if t.is_dir() => Kind::Folder,
        Some(t) if !t.extension().is_some_and(runs) => Kind::File,
        _ => Kind::App,
    }
}

/// Những thứ `shell:AppsFolder` không có: lối tắt trên Desktop, và chương trình không cài đặt mà Windows
/// nhớ là từng chạy (`used`).
fn loose_apps(known: &[StartApp], used: &[(String, u32)]) -> Vec<StartApp> {
    let mut names: HashSet<String> = known.iter().map(|a| a.name.to_lowercase()).collect();
    let mut targets: HashSet<String> = known.iter().filter_map(|a| Some(a.target.as_ref()?.to_lowercase())).collect();
    let mut out = Vec::new();
    let desktops = [&FOLDERID_Desktop, &FOLDERID_PublicDesktop].into_iter().filter_map(known_dir);
    for entry in desktops.filter_map(|dir| fs::read_dir(dir).ok()).flatten().flatten() {
        let file = entry.path();
        let (Some(name), Some(path)) = (file.file_stem().and_then(|n| n.to_str()), file.to_str()) else {
            continue;
        };
        if !is_app_shortcut(path) || is_noise(name) || !names.insert(name.to_lowercase()) {
            continue;
        }
        let parsed = HSTRING::from(path);
        // SAFETY: Đường dẫn vừa liệt kê; luồng quét đã khởi tạo COM.
        let item = unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(&parsed, None) };
        let target = item.ok().and_then(|i| link_target(&i));
        let kind = shortcut_kind(target.as_deref().map(Path::new));
        // Lối tắt thứ hai tới một ứng dụng (hồ sơ Chrome) không ăn theo mức hay dùng của ứng dụng đó.
        let own = target.as_ref().map(|t| t.to_lowercase()).filter(|t| targets.insert(t.clone()));
        let usage = own.and_then(|t| used.iter().find(|(p, _)| p.to_lowercase() == t)).map_or(0, |u| u.1);
        let (name, path) = (name.to_owned(), path.to_owned());
        out.push(StartApp { name, path, kind, target, usage, loose: true, ..Default::default() });
    }
    let bar = std::env::current_exe().ok();
    for (path, usage) in used {
        let file = Path::new(path);
        let on_disk = path.as_bytes().get(1) == Some(&b':') && path.to_lowercase().ends_with(".exe");
        if !on_disk || is_installer(path) || is_system_tool(path) || bar.as_deref() == Some(file) || !file.is_file() {
            continue;
        }
        let Some(name) = file.file_stem().and_then(|n| n.to_str()) else {
            continue;
        };
        if targets.insert(path.to_lowercase()) && names.insert(name.to_lowercase()) {
            let (name, path) = (name.to_owned(), path.clone());
            out.push(StartApp { name, target: Some(path.clone()), path, usage: *usage, loose: true, ..Default::default() });
        }
    }
    out
}

/// File mà lối tắt trỏ tới; bỏ qua địa chỉ như `steam://`.
fn link_target(item: &IShellItem) -> Option<String> {
    // SAFETY: Chuỗi do Shell cấp, sao chép xong giải phóng bằng `CoTaskMemFree`.
    let target = unsafe {
        let raw = item.cast::<IShellItem2>().ok()?.GetString(&PKEY_Link_TargetParsingPath).ok()?;
        let text = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        text?
    };
    (target.as_bytes().get(1) == Some(&b':')).then_some(target)
}

type Icons = (Option<Pic>, Option<Pic>);
type IconMemory = HashMap<(String, u32, u32), Icons>;

/// Gắn icon cho các ứng dụng thoả `pick`, nhớ lại giữa các lần quét. `load = false` chỉ lấy từ bộ nhớ.
fn attach_icons(apps: &mut [StartApp], sizes: (u32, u32), load: bool, pick: fn(&StartApp) -> bool) {
    static MEMORY: Mutex<Option<IconMemory>> = Mutex::new(None);
    for app in apps.iter_mut().filter(|a| a.icon.is_none() && a.kind != Kind::Setting && pick(a)) {
        let key = (app.path.clone(), sizes.0, sizes.1);
        let known = MEMORY.lock().ok().and_then(|m| m.as_ref()?.get(&key).cloned());
        let icons = match known {
            Some(icons) => icons,
            None if load => {
                let icons = icons::path_icon_pair(&app.path, sizes);
                if icons.0.is_some()
                    && let Ok(mut memory) = MEMORY.lock()
                {
                    memory.get_or_insert_default().insert(key, icons.clone());
                }
                icons
            }
            None => continue,
        };
        (app.icon, app.big_icon) = icons;
    }
}

/// Liệt kê `shell:AppsFolder`, đúng danh sách mà ô tìm kiếm của Windows dùng.
fn scan_apps_folder(all: bool, used: &[(String, u32)]) -> Vec<StartApp> {
    // SAFETY: Duyệt thư mục ảo của Shell trên luồng quét đã khởi tạo COM.
    let items: Option<IEnumShellItems> = unsafe {
        SHCreateItemFromParsingName::<_, _, IShellItem>(w!("shell:AppsFolder"), None)
            .and_then(|folder| folder.BindToHandler(None, &BHID_EnumItems))
            .ok()
    };
    let Some(items) = items else {
        return Vec::new();
    };
    let usage: HashMap<String, u32> = used.iter().map(|(k, v)| (k.to_lowercase(), *v)).collect();
    let pins = if all { pinned_names() } else { HashSet::new() };
    let mut out = Vec::new();
    loop {
        let mut slot = [None];
        // SAFETY: `slot` nhận tối đa một phần tử mỗi lượt.
        if unsafe { items.Next(&mut slot, None) }.is_err() {
            break;
        }
        let Some(item) = slot[0].take() else {
            break;
        };
        let (Some(name), Some(id)) = (
            item_name(&item, SIGDN_NORMALDISPLAY),
            item_name(&item, SIGDN_PARENTRELATIVEPARSING),
        ) else {
            continue;
        };
        if is_noise(&name) || is_document(&id) {
            continue;
        }
        let target = link_target(&item);
        let default = is_default_app(&id);
        let points = |key: &str| usage.get(&key.to_lowercase()).copied().unwrap_or(0);
        out.push(StartApp {
            usage: points(&id).max(target.as_deref().map_or(0, points)),
            pinned: pins.contains(&name.to_lowercase()),
            system: !default && target.as_deref().is_some_and(is_system_tool),
            listed: all || default,
            path: format!(r"shell:AppsFolder\{id}"),
            name,
            target,
            ..Default::default()
        });
    }
    out
}

/// Danh sách cho Start Menu, sắp theo bảng chữ cái không dấu. Lưới chỉ hiện ứng dụng có sẵn của
/// Windows (`all` thì hiện hết), còn tìm kiếm luôn thấy mọi ứng dụng trên máy. Lần đầu nạp icon hơi
/// lâu nên `publish` được gọi hai lần: khi lưới đã đủ icon, rồi khi mọi ứng dụng đã đủ.
pub fn scan_start_apps(all: bool, sizes: (u32, u32), publish: impl Fn(Vec<StartApp>)) {
    // SAFETY: Khởi tạo COM STA trên luồng quét để `SHGetFileInfoW` lấy icon ổn định;
    // chỉ gọi `CoUninitialize` khi chính hàm này khởi tạo thành công.
    let uninit = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() };
    let used = usage::load();
    let mut out = scan_apps_folder(all, &used);
    // Trùng tên thì giữ bản đang hiện trong lưới, rồi tới bản hay dùng hơn.
    out.sort_by_cached_key(|a| (fold_vi(&a.name), !a.listed, Reverse(a.usage)));
    out.dedup_by(|b, a| a.name.to_lowercase() == b.name.to_lowercase());
    out.extend(loose_apps(&out, &used));
    out.extend(settings::pages());
    attach_icons(&mut out, sizes, false, |_| true);
    attach_icons(&mut out, sizes, true, |a| a.listed);
    if out.iter().any(|a| a.icon.is_none() && a.kind != Kind::Setting) {
        publish(out.clone());
        attach_icons(&mut out, sizes, true, |_| true);
    }
    publish(out);
    if uninit {
        // SAFETY: Khớp 1-1 với `CoInitializeEx` phía trên trên cùng luồng.
        unsafe { CoUninitialize() };
    }
}

pub fn launch(path: &str) {
    // Chương trình không cài đặt thường đọc file cạnh nó nên chạy ngay trong thư mục của nó.
    let dir = Path::new(path).parent().filter(|d| d.is_absolute()).map(|d| HSTRING::from(d.as_os_str()));
    execute(path, dir, w!("open"));
}

/// Mở Windows Terminal, hoặc PowerShell trên máy không có nó. `admin` thì Windows tự hỏi xác nhận (UAC).
pub fn open_terminal(admin: bool) {
    let env = |name| std::env::var_os(name).map(std::path::PathBuf::from);
    // `wt.exe` ở đây là một bí danh: `exists` đi theo nó và luôn báo không có.
    let alias = env("LOCALAPPDATA").map(|d| d.join(r"Microsoft\WindowsApps\wt.exe"));
    let has_terminal = alias.is_some_and(|p| p.symlink_metadata().is_ok());
    let home = env("USERPROFILE").map(|d| HSTRING::from(d.as_os_str()));
    execute(if has_terminal { "wt.exe" } else { "powershell.exe" }, home, if admin { w!("runas") } else { w!("open") });
}

fn execute(path: &str, dir: Option<HSTRING>, verb: PCWSTR) {
    // File Explorer, Cài đặt do một tiến trình có sẵn của Windows mở hộ; không nhường quyền thì cửa sổ
    // của chúng hiện ra sau cửa sổ đang dùng. Phải nhường ngay, trước khi menu đóng xong và mất quyền đó.
    // SAFETY: Lời gọi không giữ con trỏ nào; không có quyền để nhường thì Windows chỉ báo lỗi.
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    let target = HSTRING::from(path);
    // `PCWSTR` không chuyển được sang luồng khác; hai động từ dùng ở đây đều là chuỗi tĩnh.
    let verb = verb.0 as usize;
    // Hộp thoại hỏi quyền hay ổ mạng chậm có thể giữ lời gọi rất lâu, không được làm đứng thanh.
    std::thread::spawn(move || {
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC,
            lpVerb: PCWSTR(verb as *const u16),
            lpFile: PCWSTR(target.as_ptr()),
            lpDirectory: dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        // SAFETY: COM khởi tạo/kết thúc theo cặp trên luồng này; các chuỗi sống suốt lời gọi.
        unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let _ = ShellExecuteExW(&mut info);
            if com {
                CoUninitialize();
            }
        }
    });
}

/// Chạy việc của Shell ở luồng riêng: hộp thoại hỏi quyền có thể chờ lâu, không được làm đứng thanh.
fn on_shell_thread(path: &str, work: fn(*const ITEMIDLIST)) {
    let name = HSTRING::from(path);
    std::thread::spawn(move || {
        // SAFETY: COM được khởi tạo/kết thúc theo cặp trên luồng này; `pidl` luôn được giải phóng.
        unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
            if SHParseDisplayName(&name, None, &mut pidl, 0, None).is_ok() {
                work(pidl);
                CoTaskMemFree(Some(pidl.cast()));
            }
            if com {
                CoUninitialize();
            }
        }
    });
}

/// Mở với quyền quản trị; Windows tự hỏi xác nhận (UAC).
pub fn run_as_admin(path: &str) {
    on_shell_thread(path, |pidl| {
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_INVOKEIDLIST | SEE_MASK_NOASYNC,
            lpVerb: w!("runas"),
            lpIDList: pidl.cast_mut().cast(),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        // SAFETY: `info` điền đủ trường, `pidl` sống suốt lời gọi.
        unsafe {
            let _ = ShellExecuteExW(&mut info);
        }
    });
}

/// Mở thư mục chứa file và chọn sẵn file đó.
pub fn open_location(target: &str) {
    on_shell_thread(target, |pidl| {
        // SAFETY: `pidl` là đường dẫn đầy đủ của file, sống suốt lời gọi.
        unsafe {
            let _ = SHOpenFolderAndSelectItems(pidl, None, 0);
        }
    });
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
            // Lời gọi chỉ trả về khi máy thức dậy. Gọi qua `rundll32` thì tham số bị hiểu sai thành ngủ đông.
            std::thread::spawn(|| {
                // SAFETY: Ngủ thường, không ép buộc, vẫn cho hẹn giờ đánh thức.
                unsafe {
                    let _ = SetSuspendState(0, 0, 0);
                }
            });
        }
        PowerKind::Restart => {
            let _ = Command::new("shutdown").args(["/r", "/t", "0"]).spawn();
        }
        PowerKind::Shutdown => {
            let _ = Command::new("shutdown").args(["/s", "/t", "0"]).spawn();
        }
    }
}

/// Đăng xuất bình thường: ứng dụng còn việc chưa lưu vẫn được hỏi.
pub fn sign_out() {
    let _ = Command::new("shutdown").arg("/l").spawn();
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

    #[test]
    fn hides_uninstallers_but_not_apps_named_after_them() {
        for name in ["Uninstall Zoom", "Uninstall", "User Manuals", "License", "7-Zip Documentation", "unins000"] {
            assert!(is_noise(name), "{name}");
        }
        for name in ["Revo Uninstaller", "Geek Uninstaller", "Manually", "Zalo"] {
            assert!(!is_noise(name), "{name}");
        }
    }

    #[test]
    fn skips_documents_and_marks_system_tools() {
        assert!(is_document("https://gitforwindows.org/faq"));
        assert!(is_document(r"{6D809377-6AF0-444B-8957-A3773F02200E}\WinRAR\WinRAR.chm"));
        assert!(!is_document("steam://rungameid/105600"));
        assert!(!is_document(r"C:\Zalo\Zalo.exe"));
        assert!(is_system_tool(r"C:\WINDOWS\regedit.exe"));
        assert!(!is_system_tool(r"C:\Program Files\OBS\obs64.exe"));
        assert!(is_installer(r"C:\Users\a\Downloads\ChromeSetup.exe"));
        assert!(is_installer(r"C:\Users\a\AppData\Local\Temp\~nsu1.tmp\Un.exe"));
        assert!(!is_installer(r"D:\unikey46RC2\UniKeyNT.exe"));
    }

    /// Chạy tay: `cargo test -p taskbar-platform lists_real_apps -- --ignored --nocapture`.
    #[test]
    #[ignore = "đọc danh sách ứng dụng thật của máy"]
    fn lists_real_apps() {
        for round in 0..2 {
            let start = std::time::Instant::now();
            scan_start_apps(false, (24, 48), |apps| {
                let no_icon = apps.iter().filter(|a| a.icon.is_none() && a.kind != Kind::Setting).count();
                println!("lượt {round}: {} ứng dụng, {no_icon} thiếu icon, {:?}", apps.len(), start.elapsed());
                let mut top: Vec<_> = apps.iter().map(|a| (a.usage, a.name.as_str())).collect();
                top.sort_unstable_by(|a, b| b.cmp(a));
                println!("hay dùng: {:?}", &top[..8]);
                assert!(top[0].0 > 0);
                let loose = apps.iter().filter(|a| a.loose).map(|a| (&a.name, a.kind, a.usage));
                println!("ngoài danh sách: {:?}", loose.collect::<Vec<_>>());
                assert!(apps.iter().any(|a| a.listed) && apps.iter().any(|a| !a.listed));
            });
        }
    }
}
