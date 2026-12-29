//! Đọc nhanh trạng thái Mạng, Pin và Âm lượng (chỉnh âm lượng, tắt/mở tiếng).

use taskbar_core::data::{AudioStatus, BatteryStatus, NetKind, StatusSnapshot};
use windows::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
use windows::Win32::NetworkManagement::IpHelper::{
    GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_FRIENDLY_NAME,
    GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

const AF_UNSPEC: u32 = 0;
const IF_TYPE_ETHERNET_CSMACD: u32 = 6;
const IF_TYPE_IEEE80211: u32 = 71;

pub fn snapshot() -> StatusSnapshot {
    StatusSnapshot {
        net: read_network(),
        audio: read_audio(),
        battery: read_battery(),
    }
}

/// Mạng đang ra ngoài: chỉ tính card có cổng mặc định, vì card ảo (Hyper-V, WSL, VMware) luôn báo đang nối.
pub fn read_network() -> NetKind {
    let mut size = 16_384u32;
    let mut buf = vec![0u8; size as usize];
    for _ in 0..2 {
        let flags = GAA_FLAG_SKIP_ANYCAST
            | GAA_FLAG_SKIP_MULTICAST
            | GAA_FLAG_SKIP_DNS_SERVER
            | GAA_FLAG_SKIP_FRIENDLY_NAME
            | GAA_FLAG_INCLUDE_GATEWAYS;
        // SAFETY: `buf` có kích thước đúng `size` byte suốt lời gọi.
        let rc = unsafe {
            GetAdaptersAddresses(
                AF_UNSPEC,
                flags,
                None,
                Some(buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>()),
                &mut size,
            )
        };
        if rc == ERROR_BUFFER_OVERFLOW.0 {
            buf.resize(size as usize, 0);
            continue;
        }
        if rc != 0 {
            return NetKind::Offline;
        }
        let mut best: Option<(u32, NetKind)> = None;
        let mut ptr = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        while !ptr.is_null() {
            // SAFETY: Danh sách liên kết hợp lệ nằm trong `buf` do Windows điền.
            let ad = unsafe { &*ptr };
            let kind = match ad.IfType {
                IF_TYPE_ETHERNET_CSMACD => Some(NetKind::Ethernet),
                IF_TYPE_IEEE80211 => Some(NetKind::Wifi),
                _ => None,
            };
            let metric = ad.Ipv4Metric.min(ad.Ipv6Metric);
            if let Some(kind) = kind
                && ad.OperStatus == IfOperStatusUp
                && !ad.FirstUnicastAddress.is_null()
                && !ad.FirstGatewayAddress.is_null()
                && best.is_none_or(|(m, _)| metric < m)
            {
                best = Some((metric, kind));
            }
            ptr = ad.Next;
        }
        return best.map_or(NetKind::Offline, |(_, kind)| kind);
    }
    NetKind::Offline
}

pub fn read_battery() -> Option<BatteryStatus> {
    let mut st = SYSTEM_POWER_STATUS::default();
    // SAFETY: `st` hợp lệ trên stack.
    if unsafe { GetSystemPowerStatus(&mut st) }.is_err() {
        return None;
    }
    // `BatteryFlag == 128` là máy bàn không có pin, `BatteryLifePercent == 255` là không rõ.
    if st.BatteryFlag & 128 != 0 || st.BatteryLifePercent > 100 {
        return None;
    }
    Some(BatteryStatus {
        percent: st.BatteryLifePercent,
        charging: st.ACLineStatus == 1 && st.BatteryFlag & 8 != 0,
        plugged: st.ACLineStatus == 1,
    })
}

fn master_volume() -> Option<IAudioEndpointVolume> {
    // SAFETY: Luồng UI đã khởi tạo COM STA; lấy thiết bị phát âm thanh mặc định.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok()
    }
}

pub fn read_audio() -> AudioStatus {
    let Some(ep) = master_volume() else {
        return AudioStatus::default();
    };
    // SAFETY: `ep` hợp lệ vừa lấy từ `master_volume`.
    unsafe {
        let level = ep
            .GetMasterVolumeLevelScalar()
            .map(|v| (v.clamp(0.0, 1.0) * 100.0).round() as u8)
            .unwrap_or(0);
        let muted = ep.GetMute().map(|b| b.as_bool()).unwrap_or(false);
        AudioStatus { level, muted }
    }
}

pub fn toggle_mute() -> AudioStatus {
    if let Some(ep) = master_volume() {
        // SAFETY: `ep` hợp lệ.
        unsafe {
            let muted = ep.GetMute().map(|b| b.as_bool()).unwrap_or(false);
            let _ = ep.SetMute(!muted, std::ptr::null());
        }
    }
    read_audio()
}

pub fn step_volume(delta_steps: i32) -> AudioStatus {
    if let Some(ep) = master_volume() {
        // SAFETY: Chỉnh âm lượng từng bước 2% trong `[0.0, 1.0]`.
        unsafe {
            let cur = ep.GetMasterVolumeLevelScalar().unwrap_or(0.5);
            let next = (cur + delta_steps as f32 * 0.02).clamp(0.0, 1.0);
            let _ = ep.SetMasterVolumeLevelScalar(next, std::ptr::null());
            if next > 0.0 && ep.GetMute().map(|b| b.as_bool()).unwrap_or(false) {
                let _ = ep.SetMute(false, std::ptr::null());
            }
        }
    }
    read_audio()
}

pub fn set_volume(ratio: f32) -> AudioStatus {
    if let Some(ep) = master_volume() {
        let clamped = ratio.clamp(0.0, 1.0);
        // SAFETY: `ep` hợp lệ, `clamped` trong `[0.0, 1.0]`.
        unsafe {
            let _ = ep.SetMasterVolumeLevelScalar(clamped, std::ptr::null());
            if clamped > 0.0 && ep.GetMute().map(|b| b.as_bool()).unwrap_or(false) {
                let _ = ep.SetMute(false, std::ptr::null());
            }
        }
    }
    read_audio()
}
