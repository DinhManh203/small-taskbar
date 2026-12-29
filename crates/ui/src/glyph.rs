//! Mã ký tự trong bộ icon hệ thống của Windows (`Segoe Fluent Icons` / `Segoe MDL2 Assets`).

use taskbar_core::data::{AudioStatus, NetKind};
use taskbar_core::gadgets::GadgetKind;

pub const MENU: &str = "\u{E700}";
pub const WIFI: &str = "\u{E701}";
pub const BLUETOOTH: &str = "\u{E702}";
pub const BRIGHTNESS: &str = "\u{E706}";
pub const SLEEP: &str = "\u{E708}";
pub const AIRPLANE: &str = "\u{E709}";
pub const SETTINGS: &str = "\u{E713}";
pub const SEARCH: &str = "\u{E721}";
pub const GLOBE: &str = "\u{E774}";
pub const NOTIFICATIONS: &str = "\u{EA8F}";
pub const OPEN: &str = "\u{E8A7}";
pub const SHIELD: &str = "\u{E7EF}";
pub const FOLDER: &str = "\u{E8B7}";
pub const LOCK: &str = "\u{E72E}";
pub const PERSON: &str = "\u{E77B}";
pub const SIGN_OUT: &str = "\u{F3B1}";
pub const CHECK: &str = "\u{E73E}";
pub const BACK: &str = "\u{E72B}";
pub const VIEW: &str = "\u{E7B3}";
pub const HIDE: &str = "\u{ED1A}";
pub const CLOSE: &str = "\u{E8BB}";
pub const CHEVRON_UP: &str = "\u{E70E}";
pub const CHEVRON_DOWN: &str = "\u{E70D}";
pub const CHEVRON: &str = "\u{E76C}";
pub const ACCESSIBILITY: &str = "\u{E776}";
pub const RESTART: &str = "\u{E777}";
pub const POWER: &str = "\u{E7E8}";
pub const BATTERY: &str = "\u{E83F}";
pub const CAPTIONS: &str = "\u{ED1E}";

pub fn gadget(kind: GadgetKind) -> &'static str {
    match kind {
        GadgetKind::Mouse => "\u{E962}",
        GadgetKind::Keyboard => "\u{E765}",
        GadgetKind::Headset => "\u{E7F6}",
        GadgetKind::Gamepad => "\u{E7FC}",
        GadgetKind::Other => BATTERY,
    }
}

pub fn network(net: NetKind) -> &'static str {
    match net {
        NetKind::Wifi => WIFI,
        NetKind::Ethernet => "\u{E839}",
        NetKind::Offline => "\u{F384}",
    }
}

pub fn volume(audio: AudioStatus) -> &'static str {
    match audio.level {
        _ if audio.muted => "\u{E74F}",
        0 => "\u{E992}",
        1..=33 => "\u{E993}",
        34..=66 => "\u{E994}",
        _ => "\u{E995}",
    }
}
