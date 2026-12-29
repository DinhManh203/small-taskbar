//! Đo tải CPU % (`GetSystemTimes`) và RAM (`GlobalMemoryStatusEx`) không dùng crate ngoài.

use taskbar_core::data::SystemMetrics;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

#[derive(Default)]
pub struct SysMonitor {
    prev_idle: u64,
    prev_kernel: u64,
    prev_user: u64,
    has_prev: bool,
}

impl SysMonitor {
    pub fn sample(&mut self) -> SystemMetrics {
        let cpu_pct = self.sample_cpu();
        let (ram_pct, ram_used_gb, ram_total_gb) = sample_memory();
        SystemMetrics {
            cpu_pct,
            ram_pct,
            ram_used_gb,
            ram_total_gb,
        }
    }

    fn sample_cpu(&mut self) -> u8 {
        let mut idle = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        // SAFETY: Ba con trỏ hợp lệ trên stack nhận thời gian hệ thống dạng FILETIME.
        if unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.is_err() {
            return 0;
        }
        let idle_v = ft_u64(idle);
        let kernel_v = ft_u64(kernel);
        let user_v = ft_u64(user);
        if !self.has_prev {
            self.prev_idle = idle_v;
            self.prev_kernel = kernel_v;
            self.prev_user = user_v;
            self.has_prev = true;
            return 0;
        }
        let d_idle = idle_v.saturating_sub(self.prev_idle);
        let d_kernel = kernel_v.saturating_sub(self.prev_kernel);
        let d_user = user_v.saturating_sub(self.prev_user);
        self.prev_idle = idle_v;
        self.prev_kernel = kernel_v;
        self.prev_user = user_v;
        // `kernel` của Windows đã bao gồm cả thời gian `idle`.
        let total = d_kernel.saturating_add(d_user);
        if total == 0 {
            return 0;
        }
        let busy = total.saturating_sub(d_idle);
        ((busy as f64 / total as f64) * 100.0).round().clamp(0.0, 100.0) as u8
    }
}

fn ft_u64(ft: FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

fn sample_memory() -> (u8, f32, f32) {
    let mut ms = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `ms.dwLength` đã gán đúng kích thước trước khi gọi API.
    if unsafe { GlobalMemoryStatusEx(&mut ms) }.is_err() || ms.ullTotalPhys == 0 {
        return (0, 0.0, 0.0);
    }
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let total = ms.ullTotalPhys as f64 / GIB;
    let avail = ms.ullAvailPhys as f64 / GIB;
    let used = (total - avail).max(0.0);
    let pct = ms.dwMemoryLoad.min(100) as u8;
    (pct, used as f32, total as f32)
}
