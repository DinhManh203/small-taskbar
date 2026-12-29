//! Danh sách mạng Wi-Fi và kết nối qua WLAN API của Windows.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use taskbar_core::pages::{LinkNeed, PageRow, RowKind};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, HANDLE};
use windows::Win32::NetworkManagement::WiFi::{
    DOT11_AUTH_ALGO_80211_OPEN, DOT11_AUTH_ALGO_OWE, DOT11_AUTH_ALGO_RSNA_PSK, DOT11_AUTH_ALGO_WPA_PSK,
    DOT11_AUTH_ALGO_WPA3_SAE, DOT11_AUTH_ALGORITHM, WLAN_AVAILABLE_NETWORK_CONNECTED,
    WLAN_AVAILABLE_NETWORK_HAS_PROFILE, WLAN_AVAILABLE_NETWORK_LIST, WLAN_CONNECTION_PARAMETERS,
    WLAN_INTERFACE_INFO, WLAN_INTERFACE_INFO_LIST, WlanCloseHandle, WlanConnect, WlanDeleteProfile, WlanDisconnect, WlanEnumInterfaces,
    WlanFreeMemory, WlanGetAvailableNetworkList, WlanOpenHandle, WlanScan, WlanSetProfile,
    dot11_BSS_type_infrastructure, wlan_connection_mode_profile, wlan_interface_state_connected,
};
use windows::core::{GUID, HSTRING, PCWSTR};

use super::{Outcome, wait_until};

const SETTINGS: &str = "ms-settings:network-wifi";
const LOCATION: &str = "ms-settings:privacy-location";
/// `WLAN_PROFILE_USER`: hồ sơ chỉ của người dùng này, dùng khi máy không cho lưu chung.
const PROFILE_USER: u32 = 2;

struct Client {
    handle: HANDLE,
    card: GUID,
}

impl Drop for Client {
    fn drop(&mut self) {
        // SAFETY: Đóng đúng handle đã mở trong `open`.
        unsafe {
            WlanCloseHandle(self.handle, None);
        }
    }
}

#[derive(Clone)]
struct Network {
    name: String,
    /// Tên gốc trên sóng, có thể không phải UTF-8.
    ssid: Vec<u8>,
    profile: Option<String>,
    auth: DOT11_AUTH_ALGORITHM,
    secure: bool,
    connected: bool,
    signal: u32,
}

impl Client {
    fn open() -> Option<Self> {
        let mut version = 0;
        let mut handle = HANDLE::default();
        // SAFETY: Danh sách card do Windows cấp, đọc xong giải phóng bằng `WlanFreeMemory`.
        unsafe {
            if WlanOpenHandle(2, None, &mut version, &mut handle) != 0 {
                return None;
            }
            let mut client = Self { handle, card: GUID::zeroed() };
            let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
            if WlanEnumInterfaces(handle, None, &mut list) != 0 || list.is_null() {
                return None;
            }
            // Mảng dài `dwNumberOfItems` nằm liền sau phần đầu. Nhiều card thì lấy card đang nối.
            let first = (&raw const (*list).InterfaceInfo).cast::<WLAN_INTERFACE_INFO>();
            let cards = std::slice::from_raw_parts(first, (*list).dwNumberOfItems as usize);
            let card = cards.iter().find(|c| c.isState == wlan_interface_state_connected).or(cards.first());
            let found = card.is_some();
            if let Some(card) = card {
                client.card = card.InterfaceGuid;
            }
            WlanFreeMemory(list.cast());
            found.then_some(client)
        }
    }

    /// Mạng đang thấy, mỗi tên một dòng: đang nối trước, rồi tới sóng mạnh. Lỗi là mã của Windows.
    fn networks(&self) -> Result<Vec<Network>, u32> {
        let mut raw: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
        // SAFETY: `raw` nhận danh sách do Windows cấp; mảng dài `dwNumberOfItems` nằm liền sau phần đầu.
        let entries = unsafe {
            let code = WlanGetAvailableNetworkList(self.handle, &self.card, 0, None, &mut raw);
            if code != 0 || raw.is_null() {
                return Err(code);
            }
            let first = (&raw const (*raw).Network).cast::<windows::Win32::NetworkManagement::WiFi::WLAN_AVAILABLE_NETWORK>();
            let copy = std::slice::from_raw_parts(first, (*raw).dwNumberOfItems as usize).to_vec();
            WlanFreeMemory(raw.cast());
            copy
        };
        let mut out: Vec<Network> = Vec::new();
        for e in entries {
            let len = (e.dot11Ssid.uSSIDLength as usize).min(e.dot11Ssid.ucSSID.len());
            let ssid = e.dot11Ssid.ucSSID[..len].to_vec();
            let name = String::from_utf8_lossy(&ssid).into_owned();
            if name.trim_matches('\0').is_empty() {
                continue;
            }
            let end = e.strProfileName.iter().position(|&c| c == 0).unwrap_or(e.strProfileName.len());
            let saved = e.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0 && end > 0;
            let item = Network {
                profile: saved.then(|| String::from_utf16_lossy(&e.strProfileName[..end])),
                auth: e.dot11DefaultAuthAlgorithm,
                secure: e.bSecurityEnabled.as_bool(),
                connected: e.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
                signal: e.wlanSignalQuality,
                name,
                ssid,
            };
            match out.iter_mut().find(|n| n.name == item.name) {
                Some(old) => {
                    old.connected |= item.connected;
                    old.signal = old.signal.max(item.signal);
                    old.profile = old.profile.take().or(item.profile);
                }
                None => out.push(item),
            }
        }
        out.sort_by_key(|n| (!n.connected, std::cmp::Reverse(n.signal)));
        Ok(out)
    }

    fn find(&self, name: &str) -> Option<Network> {
        self.networks().ok()?.into_iter().find(|n| n.name == name)
    }

    fn start_connect(&self, profile: &str) -> bool {
        let profile = HSTRING::from(profile);
        let params = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: wlan_connection_mode_profile,
            strProfile: PCWSTR(profile.as_ptr()),
            dot11BssType: dot11_BSS_type_infrastructure,
            ..Default::default()
        };
        // SAFETY: `profile` sống suốt lời gọi.
        unsafe { WlanConnect(self.handle, &self.card, &params, None) == 0 }
    }

    fn save_profile(&self, xml: &str) -> bool {
        let xml = HSTRING::from(xml);
        let mut reason = 0;
        [0, PROFILE_USER].into_iter().any(|flags| {
            // SAFETY: Chuỗi XML sống suốt lời gọi; `reason` nhận mã lý do.
            unsafe { WlanSetProfile(self.handle, &self.card, flags, &xml, None, true, None, &mut reason) == 0 }
        })
    }
}

/// Nhờ Windows dò lại mạng quanh đây, nhiều nhất mười giây một lần.
pub(super) fn scan() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if last.is_some_and(|t| t.elapsed() < Duration::from_secs(10)) {
        return;
    }
    *last = Some(Instant::now());
    if let Some(client) = Client::open() {
        // SAFETY: Yêu cầu quét nền, không chờ kết quả.
        unsafe {
            WlanScan(client.handle, &client.card, None, None, None);
        }
    }
}

const fn signal_glyph(percent: u32) -> &'static str {
    match percent {
        0..=25 => "\u{E872}",
        26..=50 => "\u{E873}",
        51..=75 => "\u{E874}",
        _ => "\u{E701}",
    }
}

fn need(n: &Network) -> LinkNeed {
    if n.connected || n.profile.is_some() || !n.secure {
        LinkNeed::Nothing
    } else if security(n.auth).is_some() {
        LinkNeed::Password
    } else {
        LinkNeed::Settings(SETTINGS)
    }
}

pub(super) fn rows() -> Vec<PageRow> {
    let Some(client) = Client::open() else {
        return vec![PageRow::new("", "\u{E774}", "Máy không có Wi-Fi", RowKind::Info)];
    };
    match client.networks() {
        Ok(list) => list
            .iter()
            .map(|n| {
                let detail = match (n.connected, n.secure) {
                    (true, true) => "Đã kết nối, bảo mật",
                    (true, false) => "Đã kết nối, không bảo mật",
                    (false, _) if n.profile.is_some() => "Đã lưu",
                    (false, true) => "Bảo mật",
                    (false, false) => "Không bảo mật",
                };
                let kind = RowKind::Link { on: n.connected, need: need(n) };
                PageRow::new(&n.name, signal_glyph(n.signal), &n.name, kind).detail(detail)
            })
            .collect(),
        Err(code) if code == ERROR_ACCESS_DENIED.0 => {
            let kind = RowKind::Link { on: false, need: LinkNeed::Settings(LOCATION) };
            vec![PageRow::new("location", "\u{E707}", "Windows đang chặn xem mạng Wi-Fi", kind).detail("Cần bật quyền Vị trí")]
        }
        Err(_) => Vec::new(),
    }
}

/// Tên kiểu xác thực và mã hoá trong hồ sơ WLAN; `None` là kiểu chỉ Cài đặt mới nối được.
fn security(auth: DOT11_AUTH_ALGORITHM) -> Option<(&'static str, &'static str)> {
    match auth {
        DOT11_AUTH_ALGO_80211_OPEN => Some(("open", "none")),
        DOT11_AUTH_ALGO_OWE => Some(("OWE", "AES")),
        DOT11_AUTH_ALGO_WPA_PSK => Some(("WPAPSK", "TKIP")),
        DOT11_AUTH_ALGO_RSNA_PSK => Some(("WPA2PSK", "AES")),
        DOT11_AUTH_ALGO_WPA3_SAE => Some(("WPA3SAE", "AES")),
        _ => None,
    }
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

fn profile_xml(name: &str, ssid: &[u8], (auth, cipher): (&str, &str), password: Option<&str>) -> String {
    let hex: String = ssid.iter().map(|b| format!("{b:02X}")).collect();
    let name = escape(name);
    let key = password.map_or(String::new(), |p| {
        let p = escape(p);
        format!("<sharedKey><keyType>passPhrase</keyType><protected>false</protected><keyMaterial>{p}</keyMaterial></sharedKey>")
    });
    format!(
        "<?xml version=\"1.0\"?><WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\">\
         <name>{name}</name><SSIDConfig><SSID><hex>{hex}</hex><name>{name}</name></SSID></SSIDConfig>\
         <connectionType>ESS</connectionType><connectionMode>auto</connectionMode><MSM><security>\
         <authEncryption><authentication>{auth}</authentication><encryption>{cipher}</encryption>\
         <useOneX>false</useOneX></authEncryption>{key}</security></MSM></WLANProfile>"
    )
}

pub(super) fn connect(name: &str, password: Option<&str>) -> Outcome {
    let client = Client::open().ok_or("Máy không có Wi-Fi")?;
    let network = client.find(name).ok_or("Không còn thấy mạng này")?;
    let fresh = network.profile.is_none();
    if fresh {
        let kind = security(network.auth).ok_or("Mạng này cần kết nối trong Cài đặt")?;
        let password = password.filter(|_| network.secure && network.auth != DOT11_AUTH_ALGO_OWE);
        if !client.save_profile(&profile_xml(name, &network.ssid, kind, password)) {
            return Err("Mật khẩu không đúng định dạng");
        }
    }
    let profile = network.profile.as_deref().unwrap_or(name);
    let joined = client.start_connect(profile)
        && wait_until(12, || client.find(name).is_some_and(|n| n.connected));
    if joined {
        return Ok(());
    }
    if fresh {
        // Không giữ lại hồ sơ có mật khẩu sai.
        // SAFETY: Chỉ xoá hồ sơ vừa tạo ở trên.
        unsafe {
            WlanDeleteProfile(client.handle, &client.card, &HSTRING::from(profile), None);
        }
        return Err(if network.secure { "Không kết nối được, kiểm tra lại mật khẩu" } else { "Không kết nối được" });
    }
    Err("Không kết nối được")
}

pub(super) fn disconnect() -> Outcome {
    let client = Client::open().ok_or("Máy không có Wi-Fi")?;
    // SAFETY: Ngắt mạng của card Wi-Fi này.
    let code = unsafe { WlanDisconnect(client.handle, &client.card, None) };
    let gone = || client.networks().is_ok_and(|list| list.iter().all(|n| !n.connected));
    if code == 0 && wait_until(5, gone) { Ok(()) } else { Err("Không ngắt được") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_escapes_name_and_password() {
        let xml = profile_xml("Nhà & <Quán>", "Nhà & <Quán>".as_bytes(), ("WPA2PSK", "AES"), Some("a<b&\"c'"));
        assert!(xml.contains("<name>Nhà &amp; &lt;Quán&gt;</name>"));
        assert!(xml.contains("<keyMaterial>a&lt;b&amp;&quot;c&apos;</keyMaterial>"));
        assert!(xml.contains("<hex>4E68C3A0"));
        assert!(!profile_xml("Cafe", b"Caf\xE9", ("open", "none"), None).contains("sharedKey"));
    }

    #[test]
    fn known_networks_need_no_password() {
        let net = |auth, secure, saved: bool| Network {
            name: "A".into(),
            ssid: b"A".to_vec(),
            profile: saved.then(|| "A".into()),
            auth,
            secure,
            connected: false,
            signal: 50,
        };
        assert_eq!(need(&net(DOT11_AUTH_ALGO_RSNA_PSK, true, false)), LinkNeed::Password);
        assert_eq!(need(&net(DOT11_AUTH_ALGO_RSNA_PSK, true, true)), LinkNeed::Nothing);
        assert_eq!(need(&net(DOT11_AUTH_ALGO_80211_OPEN, false, false)), LinkNeed::Nothing);
        // Mạng doanh nghiệp (802.1X) cần trang cài đặt của Windows.
        assert_eq!(need(&net(DOT11_AUTH_ALGORITHM(6), true, false)), LinkNeed::Settings(SETTINGS));
    }
}
