//! Tính bố cục cụm nổi (Trái: CPU/RAM; Giữa: Start và dock; Phải: trạng thái) và hit-testing thuần Rust.

use crate::data::StatusSnapshot;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitTarget {
    Start,
    SysChip,
    App(usize),
    /// Nút `+N`; giá trị là chỉ số nhóm đầu tiên bị ẩn.
    Overflow(usize),
    Net,
    Audio,
    Battery,
    Clock,
    ShowDesktop,
    Empty,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BarLayout {
    pub width: f32,
    pub height: f32,
    pub clustered: bool,
    /// Cụm CPU/RAM; không có khi tắt hoặc màn hình quá hẹp.
    pub left_cluster: Option<RectF>,
    pub center_cluster: RectF,
    pub right_cluster: RectF,
    pub start: RectF,
    pub sys_chip: Option<RectF>,
    pub apps: Vec<RectF>,
    pub overflow: Option<RectF>,
    pub net: RectF,
    pub audio: RectF,
    pub battery: Option<RectF>,
    /// Đồng hồ hai dòng: giờ trên, ngày dưới.
    pub clock: RectF,
    pub show_desktop: RectF,
}

pub const CLUSTER_GAP: f32 = 8.0;
const CLUSTER_PAD_X: f32 = 5.0;
const PAD_Y: f32 = 4.0;
const ITEM_GAP: f32 = 3.0;

pub const START_W: f32 = 40.0;
pub const SYS_CHIP_W: f32 = 132.0;
pub const NET_W: f32 = 25.0;
pub const AUDIO_W: f32 = 25.0;
pub const BATTERY_W: f32 = 54.0;
pub const CLOCK_W: f32 = 72.0;
pub const SHOW_DESKTOP_W: f32 = 8.0;

/// Cỡ icon ứng dụng (DIP) trên thanh và trong Start Menu, bằng taskbar Windows 11. Icon được thu sẵn về
/// đúng số điểm ảnh này nên mọi nơi vẽ phải dùng chung cỡ để giữ nét.
pub const APP_ICON: f32 = 24.0;
/// Từ bề rộng này trở lên nút mới hiện tên cạnh icon.
pub const APP_SLOT_LABEL_MIN: f32 = 96.0;
const APP_SLOT_ICON: f32 = 40.0;
const APP_SLOT_MAX: f32 = 168.0;
const OVERFLOW_W: f32 = 40.0;

impl BarLayout {
    pub fn compute(
        width: f32,
        height: f32,
        app_count: usize,
        labels: bool,
        status: StatusSnapshot,
        clustered: bool,
        show_sys_chip: bool,
    ) -> Self {
        let item_h = (height - PAD_Y * 2.0).max(16.0);
        let y = PAD_Y;

        // ---- Cụm trái: chip CPU/RAM ----
        let left_x = if clustered { 0.0 } else { 4.0 };
        let sys_chip = (show_sys_chip && width >= 620.0).then_some(RectF {
            x: left_x + CLUSTER_PAD_X,
            y,
            w: SYS_CHIP_W,
            h: item_h,
        });
        let left_cluster = sys_chip.map(|r| RectF {
            x: left_x,
            y: 0.0,
            w: r.w + CLUSTER_PAD_X * 2.0,
            h: height,
        });

        // ---- Cụm phải: Mạng + Âm lượng + Pin | Đồng hồ và ngày | Desktop ----
        let mut rx = if clustered { width - CLUSTER_PAD_X } else { width };
        let show_desktop = RectF {
            x: width - SHOW_DESKTOP_W,
            y: 0.0,
            w: SHOW_DESKTOP_W,
            h: height,
        };
        rx = (rx - SHOW_DESKTOP_W).min(width - SHOW_DESKTOP_W - 2.0);

        let clock = RectF {
            x: rx - CLOCK_W,
            y,
            w: CLOCK_W,
            h: item_h,
        };
        rx = clock.x - ITEM_GAP;

        let battery = status.battery.map(|_| {
            let r = RectF {
                x: rx - BATTERY_W,
                y,
                w: BATTERY_W,
                h: item_h,
            };
            rx = r.x;
            r
        });

        let audio = RectF {
            x: rx - AUDIO_W,
            y,
            w: AUDIO_W,
            h: item_h,
        };
        rx = audio.x;

        let net = RectF {
            x: rx - NET_W,
            y,
            w: NET_W,
            h: item_h,
        };
        let avail_x = left_cluster.map_or(left_x, |c| c.x + c.w + CLUSTER_GAP);
        let right_start = (net.x - CLUSTER_PAD_X).max(avail_x);
        let right_cluster = RectF {
            x: right_start,
            y: 0.0,
            w: (width - right_start).max(0.0),
            h: height,
        };

        // ---- Cụm giữa: Start + dock ứng dụng (căn giữa màn hình, trừ khi chạm cụm bên) ----
        let avail_r = (right_cluster.x - CLUSTER_GAP).max(avail_x);
        let avail_w = (avail_r - avail_x).max(0.0);

        let inner_avail = (avail_w - CLUSTER_PAD_X * 2.0 - START_W - ITEM_GAP).max(0.0);
        let (slot_w, visible) = fit_dock(app_count, inner_avail, labels);
        let hidden = visible < app_count;
        let shown = visible as f32 * (slot_w + ITEM_GAP);
        let extra = if hidden { ITEM_GAP + OVERFLOW_W } else { 0.0 };
        let cluster_w = START_W + shown + extra + CLUSTER_PAD_X * 2.0;
        let cx = if clustered {
            ((width - cluster_w) * 0.5).clamp(avail_x, (avail_r - cluster_w).max(avail_x))
        } else {
            avail_x
        }
        .round();
        let start = RectF { x: cx + CLUSTER_PAD_X, y, w: START_W, h: item_h };
        let mut x = start.x + START_W + ITEM_GAP;
        let mut app_rects = Vec::with_capacity(visible);
        for _ in 0..visible {
            app_rects.push(RectF { x, y, w: slot_w, h: item_h });
            x += slot_w + ITEM_GAP;
        }
        let overflow = hidden.then_some(RectF { x, y, w: OVERFLOW_W, h: item_h });
        let center_cluster = RectF { x: cx, y: 0.0, w: cluster_w, h: height };

        Self {
            width,
            height,
            clustered,
            left_cluster,
            center_cluster,
            right_cluster,
            start,
            sys_chip,
            apps: app_rects,
            overflow,
            net,
            audio,
            battery,
            clock,
            show_desktop,
        }
    }

    /// Vùng gộp Mạng + Âm lượng + Pin: một nút duy nhất mở bảng điều khiển nhanh.
    pub fn quick(&self) -> RectF {
        let end = self.battery.unwrap_or(self.audio);
        RectF { w: end.x + end.w - self.net.x, ..self.net }
    }

    pub fn hit_test(&self, x: f32, y: f32) -> HitTarget {
        if self.start.contains(x, y) {
            return HitTarget::Start;
        }
        if self.sys_chip.is_some_and(|r| r.contains(x, y)) {
            return HitTarget::SysChip;
        }
        if self.show_desktop.contains(x, y) {
            return HitTarget::ShowDesktop;
        }
        if self.clock.contains(x, y) {
            return HitTarget::Clock;
        }
        if self.battery.is_some_and(|r| r.contains(x, y)) {
            return HitTarget::Battery;
        }
        if self.audio.contains(x, y) {
            return HitTarget::Audio;
        }
        if self.net.contains(x, y) {
            return HitTarget::Net;
        }
        for (i, r) in self.apps.iter().enumerate() {
            if r.contains(x, y) {
                return HitTarget::App(i);
            }
        }
        if self.overflow.is_some_and(|r| r.contains(x, y)) {
            return HitTarget::Overflow(self.apps.len());
        }
        HitTarget::Empty
    }
}

/// Chọn bề rộng nút và số nút hiện được: mặc định chỉ có icon; bật `labels` và đủ chỗ thì kèm tên.
/// Không đủ chỗ cho mọi icon thì chừa một ô `+N` cho phần còn lại.
fn fit_dock(count: usize, avail: f32, labels: bool) -> (f32, usize) {
    if count == 0 || avail < APP_SLOT_ICON {
        return (APP_SLOT_ICON, 0);
    }
    let n = count as f32;
    let even = (avail - ITEM_GAP * (n - 1.0)) / n;
    if labels && even >= APP_SLOT_LABEL_MIN {
        return (even.min(APP_SLOT_MAX), count);
    }
    if even >= APP_SLOT_ICON {
        return (APP_SLOT_ICON, count);
    }
    let fit = ((avail - OVERFLOW_W) / (APP_SLOT_ICON + ITEM_GAP)).floor().max(0.0) as usize;
    (APP_SLOT_ICON, fit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::NetKind;

    #[test]
    fn clustered_layout_keeps_islands_separated_and_hits_targets() {
        let status = StatusSnapshot {
            net: NetKind::Wifi,
            ..Default::default()
        };
        let l = BarLayout::compute(1440.0, 40.0, 3, true, status, true, true);
        let (left, center) = (l.left_cluster.unwrap(), l.center_cluster);
        assert!(left.x + left.w <= center.x);
        assert!(l.start.x > center.x && l.start.x + l.start.w <= l.apps[0].x);
        assert!((center.x + center.w * 0.5 - 720.0).abs() <= 0.5);
        assert!(l.apps[2].x + l.apps[2].w <= center.x + center.w);
        assert!(center.x + center.w <= l.right_cluster.x);
        assert_eq!(l.apps.len(), 3);
        assert_eq!(l.hit_test(l.start.x + 2.0, 20.0), HitTarget::Start);
        assert_eq!(l.hit_test(l.sys_chip.unwrap().x + 4.0, 20.0), HitTarget::SysChip);
        assert_eq!(l.hit_test(l.apps[1].x + 5.0, 20.0), HitTarget::App(1));
        assert_eq!(l.hit_test(l.net.x + 4.0, 20.0), HitTarget::Net);
        assert_eq!(l.hit_test(l.audio.x + 4.0, 20.0), HitTarget::Audio);
        assert_eq!(l.hit_test(l.clock.x + 4.0, 20.0), HitTarget::Clock);
        assert_eq!(l.hit_test(l.show_desktop.x + 2.0, 20.0), HitTarget::ShowDesktop);
    }

    #[test]
    fn dock_shrinks_to_icons_then_overflows() {
        let dock = |n| BarLayout::compute(1440.0, 40.0, n, true, StatusSnapshot::default(), true, true);
        let few = dock(4);
        assert!(few.apps[0].w >= APP_SLOT_LABEL_MIN && few.overflow.is_none());

        let icons = BarLayout::compute(1440.0, 40.0, 4, false, StatusSnapshot::default(), true, true);
        assert!(icons.apps.iter().all(|r| r.w == APP_SLOT_ICON) && icons.overflow.is_none());

        let many = dock(14);
        assert_eq!(many.apps.len(), 14);
        assert_eq!(many.apps[0].w, APP_SLOT_ICON);

        let packed = dock(60);
        let more = packed.overflow.expect("phải có nút tràn");
        let shown = packed.apps.len();
        assert!(shown > 0 && shown < 60);
        assert_eq!(packed.hit_test(more.x + 2.0, 20.0), HitTarget::Overflow(shown));
        assert!(more.x + more.w <= packed.right_cluster.x);
    }
}
