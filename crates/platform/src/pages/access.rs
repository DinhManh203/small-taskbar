//! Bật/tắt nhanh các trợ năng, dùng đúng phím tắt và thiết lập mà Windows công bố.

use taskbar_core::pages::{PageRow, RowKind};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::UI::Accessibility::{SKF_STICKYKEYSON, STICKYKEYS, STICKYKEYS_FLAGS};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_ESCAPE, VK_L, VK_LCONTROL, VK_LWIN, VK_OEM_PLUS, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETSTICKYKEYS, SPI_SETSTICKYKEYS, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SystemParametersInfoW,
};

use super::{Outcome, wait_until};
use crate::apps::press_keys;

/// Trợ năng là một chương trình riêng: tên file, phím bật và phím tắt.
struct Tool {
    id: &'static str,
    exe: &'static str,
    icon: &'static str,
    title: &'static str,
    on: &'static [VIRTUAL_KEY],
    off: &'static [VIRTUAL_KEY],
}

const NARRATOR_KEYS: &[VIRTUAL_KEY] = &[VK_LWIN, VK_LCONTROL, VK_RETURN];
const CAPTION_KEYS: &[VIRTUAL_KEY] = &[VK_LWIN, VK_LCONTROL, VK_L];

const TOOLS: [Tool; 3] = [
    Tool {
        id: "magnifier",
        exe: "magnify.exe",
        icon: "\u{E8A3}",
        title: "Kính lúp",
        on: &[VK_LWIN, VK_OEM_PLUS],
        off: &[VK_LWIN, VK_ESCAPE],
    },
    Tool {
        id: "narrator",
        exe: "narrator.exe",
        icon: "\u{ED4D}",
        title: "Trình tường thuật",
        on: NARRATOR_KEYS,
        off: NARRATOR_KEYS,
    },
    Tool {
        id: "captions",
        exe: "livecaptions.exe",
        icon: "\u{ED1E}",
        title: "Phụ đề trực tiếp",
        on: CAPTION_KEYS,
        off: CAPTION_KEYS,
    },
];

/// Tên các chương trình đang chạy, viết thường.
fn running() -> Vec<String> {
    let mut out = Vec::new();
    // SAFETY: Duyệt ảnh chụp danh sách tiến trình rồi đóng handle.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap, &mut entry).is_ok();
        while more {
            let end = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            out.push(String::from_utf16_lossy(&entry.szExeFile[..end]).to_lowercase());
            more = Process32NextW(snap, &mut entry).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

fn sticky_flags() -> Option<STICKYKEYS> {
    let mut keys = STICKYKEYS { cbSize: size_of::<STICKYKEYS>() as u32, ..Default::default() };
    // SAFETY: `keys` khai đúng kích thước và sống suốt lời gọi.
    unsafe {
        let ptr = Some((&raw mut keys).cast());
        SystemParametersInfoW(SPI_GETSTICKYKEYS, keys.cbSize, ptr, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).ok()?;
    }
    Some(keys)
}

fn sticky_on() -> bool {
    sticky_flags().is_some_and(|k| k.dwFlags.contains(SKF_STICKYKEYSON))
}

pub(super) fn rows() -> Vec<PageRow> {
    let running = running();
    let tools = TOOLS.iter().map(|t| {
        PageRow::new(t.id, t.icon, t.title, RowKind::Switch { on: running.iter().any(|r| r == t.exe) })
    });
    let sticky = PageRow::new("sticky", "\u{E765}", "Phím dính", RowKind::Switch { on: sticky_on() });
    tools.chain([sticky]).collect()
}

pub(super) fn switch(id: &str, on: bool) -> Outcome {
    let failed = "Windows không cho đổi mục này";
    if id == "sticky" {
        let mut keys = sticky_flags().ok_or(failed)?;
        let bit = SKF_STICKYKEYSON.0;
        keys.dwFlags = STICKYKEYS_FLAGS(if on { keys.dwFlags.0 | bit } else { keys.dwFlags.0 & !bit });
        // SAFETY: Ghi lại đúng cấu trúc vừa đọc, chỉ đổi cờ bật.
        return unsafe {
            let ptr = Some((&raw mut keys).cast());
            SystemParametersInfoW(SPI_SETSTICKYKEYS, keys.cbSize, ptr, SPIF_UPDATEINIFILE | SPIF_SENDCHANGE)
        }
        .map_err(|_| failed);
    }
    let tool = TOOLS.iter().find(|t| t.id == id).ok_or(failed)?;
    let is_on = || running().iter().any(|r| r == tool.exe);
    if is_on() == on {
        return Ok(());
    }
    press_keys(if on { tool.on } else { tool.off });
    if wait_until(6, || is_on() == on) { Ok(()) } else { Err(failed) }
}
