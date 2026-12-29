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

    /// Đi `k` (0..=1) quãng đường tới `to`; còn cách chưa tới 1/4 điểm thì tới luôn.
    pub fn toward(self, to: Self, k: f32) -> Self {
        let step = |a: f32, b: f32| if (b - a).abs() < 0.25 { b } else { a + (b - a) * k };
        Self { x: step(self.x, to.x), y: step(self.y, to.y), w: step(self.w, to.w), h: step(self.h, to.h) }
    }

    /// Khung nhỏ nhất chứa cả hai.
    pub fn union(self, o: Self) -> Self {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        let (r, b) = ((self.x + self.w).max(o.x + o.w), (self.y + self.h).max(o.y + o.h));
        Self { x, y, w: r - x, h: b - y }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitTarget {
    Start,
    /// Mở bảng tìm kiếm của thanh.
    Search,
    /// Mở Trung tâm thông báo của Windows.
    Notifications,
    SysChip,
    /// Thiết bị không dây thứ `n` của BatteryHub.
    Gadget(usize),
    App(usize),
    /// Nút `+N`; giá trị là chỉ số nhóm đầu tiên bị ẩn.
    Overflow(usize),
    /// Icon khay hệ thống thứ `n` đang hiện.
    Tray(usize),
    /// Mũi tên mở bảng các icon khay không ghim.
    TrayMore,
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
    /// Cụm CPU/RAM và pin thiết bị; không có khi tắt hoặc màn hình quá hẹp.
    pub left_cluster: Option<RectF>,
    pub center_cluster: RectF,
    pub right_cluster: RectF,
    pub start: RectF,
    pub search: Option<RectF>,
    pub sys_chip: Option<RectF>,
    /// Một ô cho mỗi thiết bị không dây có pin.
    pub gadgets: Vec<RectF>,
    pub apps: Vec<RectF>,
    pub overflow: Option<RectF>,
    /// Một ô cho mỗi icon khay; ô rộng 0 là icon không đủ chỗ hiện.
    pub tray: Vec<RectF>,
    pub tray_more: Option<RectF>,
    pub net: RectF,
    pub audio: RectF,
    pub battery: Option<RectF>,
    /// Đồng hồ hai dòng: giờ trên, ngày dưới.
    pub clock: RectF,
    /// Nút thông báo giữa đồng hồ và dải hiện desktop.
    pub notifications: Option<RectF>,
    pub show_desktop: RectF,
}

pub const CLUSTER_GAP: f32 = 8.0;
const CLUSTER_PAD_X: f32 = 5.0;
const PAD_Y: f32 = 4.0;
const ITEM_GAP: f32 = 3.0;

pub const START_W: f32 = 40.0;
pub const SYS_CHIP_W: f32 = 132.0;
/// Ô pin của một thiết bị: icon và số phần trăm.
pub const GADGET_W: f32 = 58.0;
/// Cỡ icon khay hệ thống (DIP), cũng là cỡ icon được trích sẵn.
pub const TRAY_ICON: f32 = 16.0;
const TRAY_W: f32 = 26.0;
const TRAY_MORE_W: f32 = 18.0;
pub const NET_W: f32 = 25.0;
pub const AUDIO_W: f32 = 25.0;
pub const BATTERY_W: f32 = 54.0;
pub const CLOCK_W: f32 = 72.0;
const NOTIFICATIONS_W: f32 = 28.0;
pub const SHOW_DESKTOP_W: f32 = 8.0;

/// Cỡ icon ứng dụng (DIP) trên thanh và trong Start Menu, bằng taskbar Windows 11. Icon được thu sẵn về
/// đúng số điểm ảnh này nên mọi nơi vẽ phải dùng chung cỡ để giữ nét.
pub const APP_ICON: f32 = 24.0;
/// Icon lớn trong khung chi tiết của ô tìm kiếm.
pub const DETAIL_ICON: f32 = 48.0;
/// Ảnh đại diện ở chân Start.
pub const ACCOUNT_PIC: f32 = 28.0;
/// Từ bề rộng này trở lên nút mới hiện tên cạnh icon.
pub const APP_SLOT_LABEL_MIN: f32 = 96.0;
const APP_SLOT_ICON: f32 = 40.0;
const APP_SLOT_MAX: f32 = 168.0;
const OVERFLOW_W: f32 = 40.0;

/// Những gì cần biết để xếp chỗ trên thanh.
#[derive(Clone, Copy, Debug, Default)]
pub struct BarSpec {
    pub width: f32,
    pub height: f32,
    pub app_count: usize,
    /// Hiện tên cạnh icon ứng dụng khi đủ chỗ.
    pub labels: bool,
    pub status: StatusSnapshot,
    pub tray_count: usize,
    pub tray_more: bool,
    pub clustered: bool,
    pub show_sys_chip: bool,
    pub gadget_count: usize,
    /// Hiện nút Tìm kiếm, Thông báo.
    pub shell_buttons: bool,
    /// Khoảng `(trái, phải)` mà ô Search gốc đang chiếm: Start đứng trước, ứng dụng đứng sau.
    pub search_box: Option<(f32, f32)>,
}

impl BarLayout {
    /// Bố cục trung gian khi thanh trượt từ `self` tới `to`. `apps` và `tray` hai bên phải cùng thứ tự.
    pub fn toward(&self, to: &Self, k: f32) -> Self {
        let opt = |a: Option<RectF>, b: Option<RectF>| match (a, b) {
            (Some(a), Some(b)) => Some(a.toward(b, k)),
            _ => b,
        };
        let all = |a: &[RectF], b: &[RectF]| -> Vec<RectF> {
            b.iter().enumerate().map(|(i, &t)| a.get(i).map_or(t, |f| f.toward(t, k))).collect()
        };
        Self {
            left_cluster: opt(self.left_cluster, to.left_cluster),
            center_cluster: self.center_cluster.toward(to.center_cluster, k),
            right_cluster: self.right_cluster.toward(to.right_cluster, k),
            start: self.start.toward(to.start, k),
            search: opt(self.search, to.search),
            sys_chip: opt(self.sys_chip, to.sys_chip),
            gadgets: all(&self.gadgets, &to.gadgets),
            apps: all(&self.apps, &to.apps),
            overflow: opt(self.overflow, to.overflow),
            tray: all(&self.tray, &to.tray),
            tray_more: opt(self.tray_more, to.tray_more),
            net: self.net.toward(to.net, k),
            audio: self.audio.toward(to.audio, k),
            battery: opt(self.battery, to.battery),
            clock: self.clock.toward(to.clock, k),
            notifications: opt(self.notifications, to.notifications),
            show_desktop: self.show_desktop.toward(to.show_desktop, k),
            ..to.clone()
        }
    }

    pub fn compute(spec: BarSpec) -> Self {
        let BarSpec { width, height, app_count, labels, status, tray_count, tray_more, clustered, show_sys_chip, .. } =
            spec;
        let shell_buttons = spec.shell_buttons && width >= 620.0;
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
        // Pin thiết bị nối sau CPU/RAM; cụm trái không lấn quá một phần ba thanh.
        let mut left_end = sys_chip.map_or(left_x + CLUSTER_PAD_X, |r| r.x + r.w);
        let mut gadgets = Vec::new();
        while gadgets.len() < spec.gadget_count && left_end + ITEM_GAP + GADGET_W <= width / 3.0 {
            let x = if left_end > left_x + CLUSTER_PAD_X { left_end + ITEM_GAP } else { left_end };
            gadgets.push(RectF { x, y, w: GADGET_W, h: item_h });
            left_end = x + GADGET_W;
        }
        let left_cluster = (sys_chip.is_some() || !gadgets.is_empty()).then_some(RectF {
            x: left_x,
            y: 0.0,
            w: left_end + CLUSTER_PAD_X - left_x,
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

        let notifications = shell_buttons.then(|| {
            rx -= NOTIFICATIONS_W;
            RectF { x: rx, y, w: NOTIFICATIONS_W, h: item_h }
        });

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

        // Khay hệ thống đứng trước nút mạng; chừa chỗ cho Start và vài ứng dụng, thiếu thì bỏ icon ngoài cùng.
        rx = net.x;
        // Start, rồi tới Tìm kiếm.
        let mut lead_w = START_W + if shell_buttons { START_W + ITEM_GAP } else { 0.0 };
        let keep = avail_x + CLUSTER_PAD_X * 3.0 + CLUSTER_GAP + lead_w + APP_SLOT_ICON * 3.0 + TRAY_MORE_W;
        let fits = ((rx - keep) / TRAY_W).max(0.0) as usize;
        let mut tray = vec![RectF::default(); tray_count];
        for slot in tray.iter_mut().rev().take(fits) {
            rx -= TRAY_W;
            *slot = RectF { x: rx, y, w: TRAY_W, h: item_h };
        }
        let tray_more = tray_more.then(|| {
            rx -= TRAY_MORE_W;
            RectF { x: rx, y, w: TRAY_MORE_W, h: item_h }
        });
        let right_start = (rx - CLUSTER_PAD_X).max(avail_x);
        let right_cluster = RectF {
            x: right_start,
            y: 0.0,
            w: (width - right_start).max(0.0),
            h: height,
        };

        // ---- Cụm giữa: Start + dock ứng dụng (căn giữa màn hình, trừ khi chạm cụm bên) ----
        let avail_r = (right_cluster.x - CLUSTER_GAP).max(avail_x);
        // Ô Search gốc đang mở: chừa đúng chỗ của nó trong dock như taskbar thật. Thiếu chỗ thì giữ dock tại chỗ.
        let box_at = |(from, _): (f32, f32)| (from - ITEM_GAP - START_W - CLUSTER_PAD_X).round();
        let search_box = spec.search_box.filter(|&(from, to)| {
            box_at((from, to)) >= avail_x && to + (ITEM_GAP + APP_SLOT_ICON) * 3.0 + CLUSTER_PAD_X <= avail_r
        });
        let dock_x = search_box.map_or(avail_x, box_at);
        if let Some((_, to)) = search_box {
            lead_w = to - dock_x - CLUSTER_PAD_X;
        }
        let avail_w = (avail_r - dock_x).max(0.0);

        let inner_avail = (avail_w - CLUSTER_PAD_X * 2.0 - lead_w - ITEM_GAP).max(0.0);
        let (slot_w, visible) = fit_dock(app_count, inner_avail, labels);
        let hidden = visible < app_count;
        let shown = visible as f32 * (slot_w + ITEM_GAP);
        let extra = if hidden { ITEM_GAP + OVERFLOW_W } else { 0.0 };
        let cluster_w = lead_w + shown + extra + CLUSTER_PAD_X * 2.0;
        let cx = if search_box.is_some() {
            dock_x
        } else if clustered {
            ((width - cluster_w) * 0.5).clamp(avail_x, (avail_r - cluster_w).max(avail_x))
        } else {
            avail_x
        }
        .round();
        let start = RectF { x: cx + CLUSTER_PAD_X, y, w: START_W, h: item_h };
        let mut x = start.x + START_W + ITEM_GAP;
        let search = if let Some((from, to)) = search_box {
            x = to + ITEM_GAP;
            Some(RectF { x: from, w: to - from, ..start })
        } else {
            shell_buttons.then(|| {
                x += START_W + ITEM_GAP;
                RectF { x: x - START_W - ITEM_GAP, ..start }
            })
        };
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
            search,
            sys_chip,
            gadgets,
            apps: app_rects,
            overflow,
            tray,
            tray_more,
            net,
            audio,
            battery,
            clock,
            notifications,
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
        let shell = [
            (self.search, HitTarget::Search),
            (self.notifications, HitTarget::Notifications),
        ];
        if let Some((_, target)) = shell.into_iter().find(|(r, _)| r.is_some_and(|r| r.contains(x, y))) {
            return target;
        }
        if self.sys_chip.is_some_and(|r| r.contains(x, y)) {
            return HitTarget::SysChip;
        }
        if let Some(i) = self.gadgets.iter().position(|r| r.contains(x, y)) {
            return HitTarget::Gadget(i);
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
        if self.tray_more.is_some_and(|r| r.contains(x, y)) {
            return HitTarget::TrayMore;
        }
        if let Some(i) = self.tray.iter().position(|r| r.contains(x, y)) {
            return HitTarget::Tray(i);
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
    use crate::data::{AudioStatus, NetKind};

    const BASE: BarSpec = BarSpec {
        width: 1440.0,
        height: 40.0,
        app_count: 0,
        labels: false,
        status: StatusSnapshot { net: NetKind::Offline, audio: AudioStatus { level: 0, muted: false }, battery: None },
        tray_count: 0,
        tray_more: false,
        clustered: true,
        show_sys_chip: true,
        gadget_count: 0,
        shell_buttons: false,
        search_box: None,
    };

    #[test]
    fn clustered_layout_keeps_islands_separated_and_hits_targets() {
        let status = StatusSnapshot {
            net: NetKind::Wifi,
            ..Default::default()
        };
        let l = BarLayout::compute(BarSpec { app_count: 3, labels: true, status, ..BASE });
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
    fn tray_sits_before_network_and_yields_to_dock() {
        let l = BarLayout::compute(BarSpec { app_count: 5, tray_count: 3, tray_more: true, ..BASE });
        let more = l.tray_more.unwrap();
        assert!(l.right_cluster.x < more.x && more.x + more.w <= l.tray[0].x);
        assert_eq!(l.tray[2].x + l.tray[2].w, l.net.x);
        assert_eq!(l.hit_test(l.tray[1].x + 3.0, 20.0), HitTarget::Tray(1));
        assert_eq!(l.hit_test(more.x + 3.0, 20.0), HitTarget::TrayMore);
        assert!(l.center_cluster.x + l.center_cluster.w <= l.right_cluster.x);

        let tight = BarLayout::compute(BarSpec { width: 800.0, app_count: 9, tray_count: 30, tray_more: true, ..BASE });
        assert!(tight.tray[0].w == 0.0 && tight.tray[29].w > 0.0);
        assert!(!tight.apps.is_empty() && tight.overflow.is_some());
        assert!(tight.center_cluster.x + tight.center_cluster.w <= tight.right_cluster.x);
    }

    #[test]
    fn windows_buttons_fit_between_neighbours() {
        let l = BarLayout::compute(BarSpec { app_count: 4, shell_buttons: true, ..BASE });
        let (search, bell) = (l.search.unwrap(), l.notifications.unwrap());
        assert!(l.start.x + l.start.w <= search.x && search.x + search.w <= l.apps[0].x);
        assert!(l.apps[3].x + l.apps[3].w <= l.center_cluster.x + l.center_cluster.w);
        assert!(l.clock.x + l.clock.w <= bell.x && bell.x + bell.w <= l.show_desktop.x);
        assert_eq!(l.hit_test(search.x + 3.0, 20.0), HitTarget::Search);
        assert_eq!(l.hit_test(bell.x + 3.0, 20.0), HitTarget::Notifications);
        assert!(BarLayout::compute(BASE).search.is_none());
    }

    #[test]
    fn device_batteries_extend_the_left_cluster() {
        let l = BarLayout::compute(BarSpec { gadget_count: 2, app_count: 3, ..BASE });
        let (chip, left) = (l.sys_chip.unwrap(), l.left_cluster.unwrap());
        assert!(chip.x + chip.w <= l.gadgets[0].x && l.gadgets[0].x + GADGET_W <= l.gadgets[1].x);
        assert!(l.gadgets[1].x + GADGET_W <= left.x + left.w && left.x + left.w <= l.center_cluster.x);
        assert_eq!(l.hit_test(l.gadgets[1].x + 3.0, 20.0), HitTarget::Gadget(1));

        let alone = BarLayout::compute(BarSpec { gadget_count: 1, show_sys_chip: false, ..BASE });
        assert_eq!(alone.left_cluster.unwrap().w, GADGET_W + CLUSTER_PAD_X * 2.0);
        let many = BarLayout::compute(BarSpec { gadget_count: 50, app_count: 9, ..BASE });
        assert!(many.gadgets.len() < 50 && many.left_cluster.unwrap().w <= 1440.0 / 3.0 + CLUSTER_PAD_X);
        assert!(!many.apps.is_empty());
    }

    #[test]
    fn dock_opens_a_gap_for_the_native_search_box() {
        let spec = BarSpec { app_count: 5, shell_buttons: true, ..BASE };
        let l = BarLayout::compute(BarSpec { search_box: Some((500.0, 720.0)), ..spec });
        let search = l.search.unwrap();
        assert_eq!((search.x, search.w), (500.0, 220.0));
        assert!(l.start.x + l.start.w <= 500.0 && l.apps[0].x >= 720.0);
        assert_eq!(l.apps.len(), 5);
        let end = l.apps[4].x + l.apps[4].w;
        assert!(end <= l.center_cluster.x + l.center_cluster.w);

        // Nhiều ứng dụng thì dồn vào nút tràn chứ không đè lên cụm phải.
        let full = BarLayout::compute(BarSpec { app_count: 60, search_box: Some((500.0, 720.0)), ..spec });
        assert!(full.overflow.is_some());
        assert!(full.center_cluster.x + full.center_cluster.w <= full.right_cluster.x);
        // Không đủ chỗ thì dock giữ nguyên.
        for search_box in [(20.0, 240.0), (1200.0, 1420.0)] {
            let l = BarLayout::compute(BarSpec { search_box: Some(search_box), ..spec });
            assert_eq!(l.start, BarLayout::compute(spec).start);
        }
    }

    #[test]
    fn layout_glides_to_target_and_stops() {
        let a = BarLayout::compute(BarSpec { app_count: 3, ..BASE });
        let b = BarLayout::compute(BarSpec { app_count: 5, tray_count: 2, ..BASE });
        let mid = a.toward(&b, 0.5);
        assert_eq!(mid.apps.len(), 5);
        assert!(mid.start.x < a.start.x && mid.start.x > b.start.x);
        assert_eq!(a.toward(&b, 1.0), b);
        let mut now = a;
        let steps = (0..200).take_while(|_| { now = now.toward(&b, 0.12); now != b }).count();
        assert!(steps < 100);
    }

    #[test]
    fn dock_shrinks_to_icons_then_overflows() {
        let dock = |n| BarLayout::compute(BarSpec { app_count: n, labels: true, ..BASE });
        let few = dock(4);
        assert!(few.apps[0].w >= APP_SLOT_LABEL_MIN && few.overflow.is_none());

        let icons = BarLayout::compute(BarSpec { app_count: 4, ..BASE });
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
