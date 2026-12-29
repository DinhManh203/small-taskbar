//! Tính bố cục các vùng trên thanh và hit-testing thuần Rust.

use crate::data::{StatusSnapshot, WindowEntry};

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
    App(usize),
    Audio,
    Menu,
    ShowDesktop,
    Empty,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BarLayout {
    pub width: f32,
    pub height: f32,
    pub start: RectF,
    pub apps_area: RectF,
    pub apps: Vec<RectF>,
    pub net: RectF,
    pub audio: RectF,
    pub battery: Option<RectF>,
    pub clock: RectF,
    pub date: RectF,
    pub menu: RectF,
    pub show_desktop: RectF,
}

pub const START_W: f32 = 38.0;
pub const SHOW_DESKTOP_W: f32 = 8.0;
pub const MENU_W: f32 = 30.0;
pub const CLOCK_W: f32 = 66.0;
pub const DATE_W: f32 = 96.0;
pub const NET_W: f32 = 28.0;
pub const AUDIO_W: f32 = 52.0;
pub const BATTERY_W: f32 = 50.0;
const APP_MIN_W: f32 = 42.0;
const APP_MAX_W: f32 = 168.0;
const GAP: f32 = 3.0;
const PAD_Y: f32 = 4.0;

impl BarLayout {
    pub fn compute(width: f32, height: f32, apps: &[WindowEntry], status: StatusSnapshot) -> Self {
        let item_h = (height - PAD_Y * 2.0).max(16.0);
        let y = PAD_Y;

        let start = RectF {
            x: 4.0,
            y,
            w: START_W,
            h: item_h,
        };

        let mut right = width;
        let show_desktop = RectF {
            x: right - SHOW_DESKTOP_W,
            y: 0.0,
            w: SHOW_DESKTOP_W,
            h: height,
        };
        right -= SHOW_DESKTOP_W + 2.0;

        let menu = RectF {
            x: right - MENU_W,
            y,
            w: MENU_W,
            h: item_h,
        };
        right -= MENU_W + GAP;

        let clock = RectF {
            x: right - CLOCK_W,
            y,
            w: CLOCK_W,
            h: item_h,
        };
        right -= CLOCK_W + 2.0;

        let date = RectF {
            x: right - DATE_W,
            y,
            w: DATE_W,
            h: item_h,
        };
        right -= DATE_W + 6.0;

        let battery = status.battery.map(|_| {
            let r = RectF {
                x: right - BATTERY_W,
                y,
                w: BATTERY_W,
                h: item_h,
            };
            right -= BATTERY_W + 2.0;
            r
        });

        let audio = RectF {
            x: right - AUDIO_W,
            y,
            w: AUDIO_W,
            h: item_h,
        };
        right -= AUDIO_W + 2.0;

        let net = RectF {
            x: right - NET_W,
            y,
            w: NET_W,
            h: item_h,
        };
        right -= NET_W + 10.0;

        let apps_x = start.x + start.w + 8.0;
        let apps_w = (right - apps_x).max(0.0);
        let apps_area = RectF {
            x: apps_x,
            y,
            w: apps_w,
            h: item_h,
        };

        let mut app_rects = Vec::with_capacity(apps.len());
        if !apps.is_empty() && apps_w >= APP_MIN_W {
            let n = apps.len();
            let raw_w = (apps_w - GAP * (n.saturating_sub(1) as f32)) / n as f32;
            let btn_w = raw_w.clamp(APP_MIN_W, APP_MAX_W);
            let mut x = apps_x;
            for _ in 0..n {
                if x + APP_MIN_W > apps_x + apps_w + 0.5 {
                    break;
                }
                let clipped_w = btn_w.min(apps_x + apps_w - x);
                app_rects.push(RectF {
                    x,
                    y,
                    w: clipped_w,
                    h: item_h,
                });
                x += clipped_w + GAP;
            }
        }

        Self {
            width,
            height,
            start,
            apps_area,
            apps: app_rects,
            net,
            audio,
            battery,
            clock,
            date,
            menu,
            show_desktop,
        }
    }

    pub fn hit_test(&self, x: f32, y: f32) -> HitTarget {
        if self.start.contains(x, y) {
            return HitTarget::Start;
        }
        if self.show_desktop.contains(x, y) {
            return HitTarget::ShowDesktop;
        }
        if self.menu.contains(x, y) {
            return HitTarget::Menu;
        }
        if self.audio.contains(x, y) {
            return HitTarget::Audio;
        }
        for (i, r) in self.apps.iter().enumerate() {
            if r.contains(x, y) {
                return HitTarget::App(i);
            }
        }
        HitTarget::Empty
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::NetKind;

    fn win(hwnd: isize) -> WindowEntry {
        WindowEntry {
            hwnd,
            title: "App".into(),
            exe: "app.exe".into(),
            icon: None,
            active: false,
            minimized: false,
        }
    }

    #[test]
    fn layout_does_not_overlap_and_hits_expected_targets() {
        let apps = vec![win(1), win(2), win(3)];
        let status = StatusSnapshot {
            net: NetKind::Wifi,
            ..Default::default()
        };
        let l = BarLayout::compute(1200.0, 40.0, &apps, status);
        assert_eq!(l.apps.len(), 3);
        assert!(l.apps.last().unwrap().x + l.apps.last().unwrap().w <= l.net.x);
        assert_eq!(l.hit_test(l.start.x + 2.0, 20.0), HitTarget::Start);
        assert_eq!(l.hit_test(l.apps[1].x + 5.0, 20.0), HitTarget::App(1));
        assert_eq!(l.hit_test(l.audio.x + 5.0, 20.0), HitTarget::Audio);
        assert_eq!(l.hit_test(l.menu.x + 5.0, 20.0), HitTarget::Menu);
        assert_eq!(l.hit_test(l.show_desktop.x + 2.0, 20.0), HitTarget::ShowDesktop);
    }
}
