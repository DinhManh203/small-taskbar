//! Khởi động cùng Windows, không cần quyền quản trị. Khoá `Run` là nơi người dùng bật tắt (cả trong Task Manager).
//! Riêng nó thì chậm: Windows mở từng mục một sau khi taskbar gốc đã hiện vài giây. Vì vậy có thêm một tác vụ
//! đăng nhập trong Task Scheduler, chạy cùng lúc với Explorer. Tác vụ hỏng hay bị xoá thì khoá `Run` vẫn mở thanh.

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, GetLastError, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::Win32::System::TaskScheduler::{
    ITaskFolder, ITaskService, TASK_CREATE_OR_UPDATE, TASK_LOGON_INTERACTIVE_TOKEN, TaskScheduler,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{BSTR, HSTRING, PCWSTR, w};

use crate::account;

const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
/// Nơi Task Manager ghi việc người dùng tắt một mục khởi động.
const APPROVED_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
const VALUE: PCWSTR = w!("SmallTaskbar");
/// Tên trước khi đổi.
const OLD_VALUE: PCWSTR = w!("TaskbarUI");

/// Đối số của tác vụ đăng nhập.
pub const LOGON_ARG: &str = "--logon";

fn command() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(format!("\"{}\"", exe.display()))
}

/// Lệnh trong khoá `Run` ở mục mang tên này.
fn saved_command(name: PCWSTR) -> Option<String> {
    let mut path = [0u16; 1024];
    let mut size = size_of_val(&path) as u32;
    let buffer = Some(path.as_mut_ptr().cast());
    // SAFETY: Bộ đệm và kích thước (byte) khớp nhau, sống suốt lời gọi.
    let read = unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, name, RRF_RT_REG_SZ, None, buffer, Some(&mut size)) };
    (read == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&path[..(size as usize / 2).saturating_sub(1)]))
}

/// Mục khởi động đang trỏ đúng bản này và không bị tắt trong Task Manager.
pub fn is_enabled() -> bool {
    let same = |saved: String| command().is_some_and(|c| c.to_lowercase() == saved.to_lowercase());
    saved_command(VALUE).is_some_and(same) && !blocked_by_user(VALUE)
}

fn blocked_by_user(name: PCWSTR) -> bool {
    let mut flags = [0u8; 12];
    let mut size = flags.len() as u32;
    let buffer = Some(flags.as_mut_ptr().cast());
    // SAFETY: Như trên.
    let read = unsafe { RegGetValueW(HKEY_CURRENT_USER, APPROVED_KEY, name, RRF_RT_REG_BINARY, None, buffer, Some(&mut size)) };
    read == ERROR_SUCCESS && flags[0] & 1 == 1
}

/// Bản trước mang tên khác: chuyển lựa chọn khởi động cùng Windows sang tên mới rồi bỏ mục cũ.
pub fn adopt_old_entry() -> windows::core::Result<()> {
    if saved_command(OLD_VALUE).is_none() {
        return Ok(());
    }
    if !blocked_by_user(OLD_VALUE) {
        set_enabled(true)?;
    }
    remove_entry(OLD_VALUE)
}

fn remove_entry(name: PCWSTR) -> windows::core::Result<()> {
    // SAFETY: Chỉ xoá giá trị mang tên của ứng dụng này; tên là chuỗi tĩnh.
    unsafe {
        ignore_missing(RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, name))?;
        ignore_missing(RegDeleteKeyValueW(HKEY_CURRENT_USER, APPROVED_KEY, name))
    }
}

pub fn set_enabled(on: bool) -> windows::core::Result<()> {
    if on {
        let Some(cmd) = command().map(HSTRING::from) else {
            return Err(ERROR_FILE_NOT_FOUND.into());
        };
        let bytes = (cmd.len() as u32 + 1) * 2;
        // SAFETY: `HSTRING` luôn kết thúc bằng 0 nên đọc `len + 1` ký tự là hợp lệ.
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE, REG_SZ.0, Some(cmd.as_ptr().cast()), bytes) }.ok()?;
        // Bật lại thì bỏ cả dấu "đã tắt" của Task Manager.
        // SAFETY: Như trên.
        ignore_missing(unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, APPROVED_KEY, VALUE) })
    } else {
        remove_entry(VALUE)
    }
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

/// Tên tác vụ kèm tên đăng nhập, vì mọi tài khoản trên máy dùng chung một danh sách.
fn task_name(app: &str) -> BSTR {
    BSTR::from(format!("{app} ({})", account::login_name()))
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Mức ưu tiên mặc định của tác vụ thấp hơn bình thường, và nó không chạy khi máy dùng pin, nên phải ghi rõ.
fn task_xml(exe: &str, sid: &str) -> String {
    let exe = escape(exe);
    format!(
        r#"<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
<Triggers><LogonTrigger><UserId>{sid}</UserId></LogonTrigger></Triggers>
<Principals><Principal id="Author"><UserId>{sid}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
<Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><Priority>4</Priority></Settings>
<Actions Context="Author"><Exec><Command>{exe}</Command><Arguments>{LOGON_ARG}</Arguments></Exec></Actions>
</Task>"#
    )
}

fn with_tasks<T>(run: impl FnOnce(&ITaskFolder) -> windows::core::Result<T>) -> windows::core::Result<T> {
    // SAFETY: Mọi đối tượng COM chỉ sống trong `open` và `run`, trước khi `CoUninitialize` cân lại đúng lần khởi tạo này.
    unsafe {
        let ready = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let none = VARIANT::default();
        let open = || {
            let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
            service.Connect(&none, &none, &none, &none)?;
            service.GetFolder(&BSTR::from("\\"))
        };
        let result = open().and_then(|root| run(&root));
        if ready {
            CoUninitialize();
        }
        result
    }
}

/// Đưa tác vụ đăng nhập về đúng với lựa chọn của người dùng. Có thể chậm nên gọi ngoài luồng giao diện.
pub fn sync_logon_task() -> windows::core::Result<()> {
    let (name, old_name) = (task_name("SmallTaskbar"), task_name("TaskbarUI"));
    let wanted = is_enabled();
    with_tasks(|root| {
        // SAFETY: Chỉ đọc, ghi hay xoá tác vụ mang tên của ứng dụng này; mọi chuỗi sống suốt lời gọi.
        unsafe {
            // Tên trước khi đổi; không có thì thôi.
            let _ = root.DeleteTask(&old_name, 0);
            let current = root.GetTask(&name).and_then(|t| t.Xml()).ok().map(|x| String::from_utf16_lossy(&x));
            let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
            let ours = current.is_some_and(|xml| xml.contains(&format!("<Command>{}<", escape(&exe))));
            if !wanted {
                // Tác vụ trỏ tới bản khác của chương trình thì không phải việc của bản này.
                return if ours { root.DeleteTask(&name, 0) } else { Ok(()) };
            }
            // Đã trỏ đúng bản này thì để nguyên, kể cả khi người dùng đã tắt nó trong Task Scheduler.
            if exe.is_empty() || ours {
                return Ok(());
            }
            let Some(sid) = account::user_sid() else {
                return Err(ERROR_FILE_NOT_FOUND.into());
            };
            let (xml, none) = (BSTR::from(task_xml(&exe, &sid)), VARIANT::default());
            root.RegisterTask(&name, &xml, TASK_CREATE_OR_UPDATE.0, &none, &none, TASK_LOGON_INTERACTIVE_TOKEN, &none)?;
            Ok(())
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logon_task_escapes_the_path_and_runs_at_normal_priority() {
        let xml = task_xml(r"C:\A & B\SmallTaskbar.exe", "S-1-5-21-1");
        assert!(xml.contains(r"<Command>C:\A &amp; B\SmallTaskbar.exe</Command><Arguments>--logon</Arguments>"));
        assert!(xml.contains("<Priority>4</Priority>"));
        assert_eq!(xml.matches("<UserId>S-1-5-21-1</UserId>").count(), 2);
    }
}
