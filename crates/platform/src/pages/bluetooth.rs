//! Thiết bị Bluetooth đã ghép đôi, mức pin, và nối/ngắt tai nghe, loa.

use std::collections::HashMap;

use taskbar_core::pages::{LinkNeed, PageRow, RowKind};
use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationKind};
use windows::Foundation::IPropertyValue;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GETIDLIST_FILTER_ENUMERATOR, CM_GETIDLIST_FILTER_PRESENT, CM_Get_DevNode_PropertyW, CM_Get_Device_ID_List_SizeW,
    CM_Get_Device_ID_ListW, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS,
};
use windows::Win32::Devices::Properties::{DEVPKEY_Device_ContainerId, DEVPROPTYPE};
use windows::Win32::Foundation::DEVPROPKEY;
use windows::Win32::Media::KernelStreaming::{
    IKsControl, KSIDENTIFIER, KSIDENTIFIER_0, KSIDENTIFIER_0_0, KSPROPERTY_ONESHOT_DISCONNECT,
    KSPROPERTY_ONESHOT_RECONNECT, KSPROPERTY_TYPE_GET, KSPROPSETID_BtAudio,
};
use windows::core::{Array, GUID, HSTRING, Interface, w};
use windows_collections::IIterable;

use super::{Outcome, sound, wait_until};

/// Thiết bị Bluetooth thường và năng lượng thấp mà Windows đã biết. `IssueInquiry = False` là không đi
/// dò thiết bị mới, việc đó mất tới 30 giây.
const KNOWN: &str = "(System.Devices.Aep.ProtocolId:=\"{e0cbf06c-cd8b-4647-bb8a-263b43f0f974}\" OR \
     System.Devices.Aep.ProtocolId:=\"{bb7bb05e-5972-42b5-94fc-76eaa7084d49}\") AND \
     (System.Devices.Aep.IsPaired:=System.StructuredQueryType.Boolean#True OR \
     System.Devices.Aep.Bluetooth.IssueInquiry:=System.StructuredQueryType.Boolean#False)";
const PAIRED: &str = "System.Devices.Aep.IsPaired";
const CONNECTED: &str = "System.Devices.Aep.IsConnected";
const CONTAINER: &str = "System.Devices.Aep.ContainerId";
const CATEGORY: &str = "System.Devices.Aep.Category";
/// Mức pin mà thiết bị báo cho Windows.
const BATTERY: DEVPROPKEY =
    DEVPROPKEY { fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5), pid: 2 };

struct Gadget {
    name: String,
    container: GUID,
    connected: bool,
    categories: String,
}

fn value(info: &DeviceInformation, key: &str) -> Option<IPropertyValue> {
    info.Properties().ok()?.Lookup(&HSTRING::from(key)).ok()?.cast().ok()
}

fn find(filter: &str, keys: &[&str], kind: DeviceInformationKind) -> Vec<DeviceInformation> {
    let keys: IIterable<HSTRING> = keys.iter().map(|&k| HSTRING::from(k)).collect::<Vec<_>>().into();
    DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(&HSTRING::from(filter), &keys, kind)
        .and_then(|op| op.join())
        .map(|list| list.into_iter().collect())
        .unwrap_or_default()
}

fn gadgets() -> Vec<Gadget> {
    let mut out: Vec<Gadget> = Vec::new();
    let flag = |info: &DeviceInformation, key| value(info, key).and_then(|v| v.GetBoolean().ok()).unwrap_or(false);
    let keys = [PAIRED, CONNECTED, CONTAINER, CATEGORY];
    for info in find(KNOWN, &keys, DeviceInformationKind::AssociationEndpoint) {
        if !flag(&info, PAIRED) {
            continue;
        }
        let name = info.Name().map(|n| n.to_string_lossy()).unwrap_or_default();
        let Some(container) = value(&info, CONTAINER).and_then(|v| v.GetGuid().ok()) else {
            continue;
        };
        let connected = flag(&info, CONNECTED);
        let mut list = Array::<HSTRING>::new();
        if let Some(v) = value(&info, CATEGORY) {
            let _ = v.GetStringArray(&mut list);
        }
        let categories = list.iter().map(|s| s.to_string_lossy()).collect::<Vec<_>>().join(" ");
        // Tai nghe đời mới có mặt ở cả hai chuẩn: gộp làm một.
        match out.iter_mut().find(|g| g.container == container) {
            Some(old) => {
                old.connected |= connected;
                old.categories.push_str(&categories);
            }
            None if name.is_empty() => {}
            None => out.push(Gadget { name, container, connected, categories }),
        }
    }
    out.sort_by_key(|g| (!g.connected, g.name.to_lowercase()));
    out
}

/// Đọc một thuộc tính dài đúng `N` byte của nút thiết bị.
fn node_property<const N: usize>(node: u32, key: &DEVPROPKEY) -> Option<[u8; N]> {
    let (mut data, mut size, mut kind) = ([0u8; N], N as u32, DEVPROPTYPE::default());
    // SAFETY: `data` dài đúng `size` byte và sống suốt lời gọi.
    let code = unsafe { CM_Get_DevNode_PropertyW(node, key, &mut kind, Some(data.as_mut_ptr()), &mut size, 0) };
    (code == CR_SUCCESS && size as usize == N).then_some(data)
}

/// Mức pin theo phần cứng, đọc từ các nút thiết bị Bluetooth đang có mặt.
fn batteries() -> HashMap<GUID, u8> {
    let mut out = HashMap::new();
    let flags = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
    for bus in [w!("BTHENUM"), w!("BTHLE"), w!("BTHLEDEVICE"), w!("BTHHFENUM")] {
        let mut len = 0;
        // SAFETY: `ids` dài đúng số ký tự Windows vừa báo; danh sách gồm các chuỗi kết thúc bằng 0.
        let ids = unsafe {
            if CM_Get_Device_ID_List_SizeW(&mut len, bus, flags) != CR_SUCCESS {
                continue;
            }
            let mut ids = vec![0u16; len as usize];
            if CM_Get_Device_ID_ListW(bus, &mut ids, flags) != CR_SUCCESS {
                continue;
            }
            ids
        };
        for id in ids.split(|&c| c == 0).filter(|id| !id.is_empty()) {
            let mut node = 0;
            // SAFETY: Tên thiết bị sống suốt lời gọi.
            let code = unsafe { CM_Locate_DevNodeW(&mut node, &HSTRING::from_wide(id), CM_LOCATE_DEVNODE_NORMAL) };
            if code != CR_SUCCESS {
                continue;
            }
            let container = node_property::<16>(node, &DEVPKEY_Device_ContainerId);
            if let (Some([percent]), Some(raw)) = (node_property::<1>(node, &BATTERY), container) {
                // SAFETY: `GUID` là 16 byte thuần, mọi giá trị đều hợp lệ.
                out.insert(unsafe { std::mem::transmute::<[u8; 16], GUID>(raw) }, percent.min(100));
            }
        }
    }
    out
}

fn glyph(categories: &str) -> &'static str {
    let has = |word: &str| categories.contains(word);
    if has("Audio") || has("Headset") || has("Headphone") {
        "\u{E7F6}"
    } else if has("Mouse") {
        "\u{E962}"
    } else if has("Keyboard") {
        "\u{E765}"
    } else if has("Phone") {
        "\u{E8EA}"
    } else if has("Game") {
        "\u{E7FC}"
    } else {
        "\u{E702}"
    }
}

pub(super) fn rows() -> Vec<PageRow> {
    let list = gadgets();
    if list.is_empty() {
        return vec![PageRow::new("", "\u{E702}", "Chưa ghép đôi thiết bị nào", RowKind::Info)];
    }
    let batteries = batteries();
    let audio = sound::containers();
    list.iter()
        .map(|g| {
            let mut detail = String::from(if g.connected { "Đã kết nối" } else { "Chưa kết nối" });
            if let Some(percent) = batteries.get(&g.container).filter(|_| g.connected) {
                detail.push_str(&format!(" · Pin {percent}%"));
            }
            // Windows chỉ cho ứng dụng nối/ngắt thiết bị âm thanh; chuột, bàn phím tự nối khi bật lên.
            let need = if audio.contains(&g.container) { LinkNeed::Nothing } else { LinkNeed::Automatic };
            let kind = RowKind::Link { on: g.connected, need };
            PageRow::new(format!("{:?}", g.container), glyph(&g.categories), &g.name, kind).detail(detail)
        })
        .collect()
}

pub(super) fn link(id: &str, on: bool) -> Outcome {
    let same = |g: &Gadget| format!("{:?}", g.container) == id;
    let gadget = gadgets().into_iter().find(same).ok_or("Không còn thấy thiết bị")?;
    let action = if on { KSPROPERTY_ONESHOT_RECONNECT } else { KSPROPERTY_ONESHOT_DISCONNECT };
    let property = KSIDENTIFIER {
        Anonymous: KSIDENTIFIER_0 {
            Anonymous: KSIDENTIFIER_0_0 { Set: KSPROPSETID_BtAudio, Id: action.0 as u32, Flags: KSPROPERTY_TYPE_GET },
        },
    };
    for control in sound::controls::<IKsControl>(gadget.container) {
        let mut returned = 0;
        // SAFETY: `property` sống suốt lời gọi; lệnh này không có dữ liệu kèm theo.
        unsafe {
            let size = size_of::<KSIDENTIFIER>() as u32;
            let _ = control.KsProperty(&property, size, std::ptr::null_mut(), 0, &mut returned);
        }
    }
    if wait_until(8, || gadgets().iter().any(|g| same(g) && g.connected == on)) {
        Ok(())
    } else if on {
        Err("Không kết nối được, hãy bật thiết bị lên")
    } else {
        Err("Không ngắt được")
    }
}
