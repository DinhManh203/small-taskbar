//! Thiết bị phát âm thanh và âm lượng từng ứng dụng.

use taskbar_core::data::Pic;
use taskbar_core::pages::{PageRow, RowIcon, RowKind};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{PROPERTYKEY, S_OK};
use windows::Win32::Media::Audio::{
    AudioSessionStateExpired, DEVICE_STATE, DEVICE_STATE_ACTIVE, DEVICE_STATEMASK_ALL, EDataFlow, ERole,
    IAudioSessionControl2, IAudioSessionManager2, IDeviceTopology, IMMDevice, IMMDeviceEnumerator, ISimpleAudioVolume,
    MMDeviceEnumerator, eAll, eCommunications, eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToGUID;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::core::{GUID, HRESULT, HSTRING, IUnknown, Interface, PCWSTR, PWSTR, interface};

use super::Outcome;
use crate::{apps, icons};

const SYSTEM_SOUNDS: &str = "system";
const ICON_PX: u32 = 24;
const CONTAINER: PROPERTYKEY =
    PROPERTYKEY { fmtid: GUID::from_u128(0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c), pid: 2 };
/// Windows không công bố lệnh đổi thiết bị mặc định; đây là giao diện mà bảng âm lượng của nó dùng.
const POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    // Mười hàm đầu không dùng tới, chỉ giữ chỗ trong bảng hàm.
    fn unused0(&self) -> HRESULT;
    fn unused1(&self) -> HRESULT;
    fn unused2(&self) -> HRESULT;
    fn unused3(&self) -> HRESULT;
    fn unused4(&self) -> HRESULT;
    fn unused5(&self) -> HRESULT;
    fn unused6(&self) -> HRESULT;
    fn unused7(&self) -> HRESULT;
    fn unused8(&self) -> HRESULT;
    fn unused9(&self) -> HRESULT;
    fn set_default_endpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
}

/// Sao chép rồi giải phóng chuỗi do COM cấp.
fn take(raw: windows::core::Result<PWSTR>) -> Option<String> {
    let raw = raw.ok()?;
    // SAFETY: `raw` là chuỗi UTF-16 do `CoTaskMemAlloc` cấp cho người gọi.
    unsafe {
        let text = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        text
    }
}

fn enumerator() -> Option<IMMDeviceEnumerator> {
    // SAFETY: COM đã khởi tạo trên luồng xử lý trang.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok()
}

fn devices(flow: EDataFlow, states: DEVICE_STATE) -> Vec<IMMDevice> {
    // SAFETY: Duyệt danh sách thiết bị do COM trả về.
    unsafe {
        let Some(list) = enumerator().and_then(|e| e.EnumAudioEndpoints(flow, states).ok()) else {
            return Vec::new();
        };
        (0..list.GetCount().unwrap_or(0)).filter_map(|i| list.Item(i).ok()).collect()
    }
}

fn container(device: &IMMDevice) -> Option<GUID> {
    // SAFETY: Đọc thuộc tính chỉ đọc của thiết bị.
    unsafe {
        let value = device.OpenPropertyStore(STGM_READ).ok()?.GetValue(&CONTAINER).ok()?;
        PropVariantToGUID(&value).ok()
    }
}

/// Mã phần cứng của mọi thiết bị âm thanh Windows còn nhớ, kể cả đang ngắt.
pub(super) fn containers() -> Vec<GUID> {
    devices(eRender, DEVICE_STATE(DEVICE_STATEMASK_ALL)).iter().filter_map(container).collect()
}

/// Bộ điều khiển trình điều khiển của các thiết bị cùng phần cứng `target`.
pub(super) fn controls<T: Interface>(target: GUID) -> Vec<T> {
    let Some(all) = enumerator() else {
        return Vec::new();
    };
    let same = devices(eAll, DEVICE_STATE(DEVICE_STATEMASK_ALL)).into_iter().filter(|d| container(d) == Some(target));
    // SAFETY: Đi từ thiết bị tới đầu nối phần cứng của nó qua các giao diện COM công bố.
    same.filter_map(|device| unsafe {
        let topology: IDeviceTopology = device.Activate(CLSCTX_ALL, None).ok()?;
        let id = take(topology.GetConnector(0).ok()?.GetDeviceIdConnectedTo())?;
        all.GetDevice(&HSTRING::from(id)).ok()?.Activate(CLSCTX_ALL, None).ok()
    })
    .collect()
}

struct Session {
    key: String,
    title: String,
    icon: Option<Pic>,
    volume: ISimpleAudioVolume,
}

/// Các ứng dụng đang có tiếng trên thiết bị mặc định. `icons` bỏ trống thì đọc nhanh hơn.
fn sessions(with_look: bool) -> Vec<Session> {
    let mut out = Vec::new();
    // SAFETY: Duyệt phiên âm thanh do COM trả về.
    unsafe {
        let list = enumerator()
            .and_then(|e| e.GetDefaultAudioEndpoint(eRender, eConsole).ok())
            .and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None).ok())
            .and_then(|m| m.GetSessionEnumerator().ok());
        let Some(list) = list else {
            return out;
        };
        for i in 0..list.GetCount().unwrap_or(0) {
            let Some(session) = list.GetSession(i).ok().and_then(|s| s.cast::<IAudioSessionControl2>().ok()) else {
                continue;
            };
            if session.GetState() == Ok(AudioSessionStateExpired) {
                continue;
            }
            let Ok(volume) = session.cast::<ISimpleAudioVolume>() else {
                continue;
            };
            if session.IsSystemSoundsSession() == S_OK {
                out.push(Session { key: SYSTEM_SOUNDS.into(), title: "Âm thanh hệ thống".into(), icon: None, volume });
                continue;
            }
            let Some(exe) = session.GetProcessId().ok().and_then(apps::exe_path) else {
                continue;
            };
            let title = if with_look { apps::exe_title(&exe) } else { String::new() };
            let icon = if with_look { icons::path_icon_pair(&exe, (ICON_PX, ICON_PX)).0 } else { None };
            out.push(Session { key: exe.to_lowercase(), title, icon, volume });
        }
    }
    out
}

pub(super) fn rows() -> Vec<PageRow> {
    // SAFETY: Chỉ đọc tên và mã thiết bị.
    let id_of = |device: &IMMDevice| take(unsafe { device.GetId() });
    // SAFETY: Như trên.
    let default = enumerator()
        .and_then(|e| unsafe { e.GetDefaultAudioEndpoint(eRender, eConsole) }.ok())
        .and_then(|d| id_of(&d));
    let mut out = vec![PageRow::heading("Thiết bị phát")];
    for device in devices(eRender, DEVICE_STATE_ACTIVE) {
        // SAFETY: Đọc thuộc tính chỉ đọc của thiết bị.
        let name = unsafe {
            device.OpenPropertyStore(STGM_READ).and_then(|s| s.GetValue(&PKEY_Device_FriendlyName)).map(|v| v.to_string())
        };
        if let (Some(id), Ok(name)) = (id_of(&device), name) {
            let on = Some(&id) == default.as_ref();
            // `Loa (Realtek Audio)`: tên ngắn ở trên, tên phần cứng ở dưới.
            let (title, detail) = match name.strip_suffix(')').and_then(|n| n.split_once(" (")) {
                Some((title, card)) => (title.to_string(), card.to_string()),
                None => (name, String::new()),
            };
            out.push(PageRow::new(id, "\u{E7F5}", title, RowKind::Choice { on }).detail(detail));
        }
    }
    if out.len() == 1 {
        out.push(PageRow::new("", "\u{E74F}", "Không có thiết bị phát", RowKind::Info));
    }

    let mut mixer: Vec<PageRow> = Vec::new();
    for s in sessions(true) {
        if mixer.iter().any(|r| r.id == s.key) {
            continue;
        }
        // SAFETY: Đọc âm lượng của phiên còn sống.
        let (level, muted) = unsafe {
            (s.volume.GetMasterVolume().unwrap_or(1.0), s.volume.GetMute().is_ok_and(|m| m.as_bool()))
        };
        let percent = (level.clamp(0.0, 1.0) * 100.0).round() as u8;
        let mut row = PageRow::new(s.key, "\u{E7F5}", s.title, RowKind::Level { percent, muted });
        if let Some(pic) = s.icon {
            row.icon = Some(RowIcon::Pic(pic));
        }
        mixer.push(row);
    }
    mixer.sort_by_key(|r| (r.id != SYSTEM_SOUNDS, r.title.to_lowercase()));
    if !mixer.is_empty() {
        out.push(PageRow::heading("Âm lượng từng ứng dụng"));
        out.extend(mixer);
    }
    out
}

pub(super) fn pick(id: &str) -> Outcome {
    let failed = "Không chuyển được sang thiết bị này";
    let id = HSTRING::from(id);
    // SAFETY: Giao diện khai đúng thứ tự hàm; `id` sống suốt các lời gọi.
    unsafe {
        let policy: IPolicyConfig = CoCreateInstance(&POLICY_CONFIG, None, CLSCTX_ALL).map_err(|_| failed)?;
        for role in [eConsole, eMultimedia, eCommunications] {
            policy.set_default_endpoint(PCWSTR(id.as_ptr()), role).ok().map_err(|_| failed)?;
        }
    }
    Ok(())
}

/// Đặt âm lượng cho mọi phiên của một ứng dụng (trình duyệt có nhiều phiên).
pub(super) fn set_level(key: &str, percent: u8) {
    for s in sessions(false).iter().filter(|s| s.key == key) {
        // SAFETY: Phiên còn sống; mức nằm trong `[0, 1]`.
        unsafe {
            let _ = s.volume.SetMasterVolume(f32::from(percent.min(100)) / 100.0, std::ptr::null());
            if percent > 0 {
                let _ = s.volume.SetMute(false, std::ptr::null());
            }
        }
    }
}
