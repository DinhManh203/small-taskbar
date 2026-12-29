//! Theo dõi `%LOCALAPPDATA%\WirelessBattery\status.json` của ứng dụng BatteryHub (chỉ đọc).

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use taskbar_core::gadgets::{Gadget, parse_status};

use crate::apps;

const EXE: &str = "batteryhub.exe";
/// Nhịp kiểm tra BatteryHub còn chạy không; thoát rồi thì số trong file đã cũ.
const ALIVE_EVERY: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct BatteryHub {
    stamp: Option<SystemTime>,
    pid: Option<u32>,
    checked: Option<Instant>,
    list: Vec<Gadget>,
}

fn status_path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("WirelessBattery").join("status.json"))
}

impl BatteryHub {
    /// Danh sách mới nhất; rỗng khi máy không có hoặc không chạy BatteryHub.
    pub fn poll(&mut self) -> &[Gadget] {
        let stamp = status_path().and_then(|p| std::fs::metadata(p).ok()?.modified().ok());
        if stamp.is_some() && self.checked.is_none_or(|t| t.elapsed() >= ALIVE_EVERY) {
            self.checked = Some(Instant::now());
            self.pid = apps::find_process(EXE);
        }
        if stamp.is_none() || self.pid.is_none() {
            self.stamp = None;
            self.list.clear();
        } else if stamp != self.stamp {
            // Gặp lúc file đang ghi dở thì giữ số cũ và đọc lại ở nhịp sau.
            let text = status_path().and_then(|p| std::fs::read_to_string(p).ok());
            if let Some(list) = text.and_then(|t| parse_status(&t)) {
                self.list = list;
                self.stamp = stamp;
            }
        }
        &self.list
    }

    /// Chương trình BatteryHub đang chạy, để mở khi thiết bị không có icon khay.
    pub fn exe(&self) -> Option<String> {
        apps::exe_path(self.pid?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Chạy tay: `cargo test -p taskbar-platform reads_batteryhub -- --ignored --nocapture`.
    #[test]
    #[ignore = "cần ứng dụng BatteryHub đang chạy"]
    fn reads_batteryhub() {
        let mut hub = BatteryHub::default();
        let start = Instant::now();
        let list = hub.poll().to_vec();
        println!("lần đầu {:?}: {list:?}", start.elapsed());
        let start = Instant::now();
        assert_eq!(hub.poll(), list);
        println!("lần sau {:?}, exe {:?}", start.elapsed(), hub.exe().is_some());
        assert!(!list.is_empty());
    }
}
