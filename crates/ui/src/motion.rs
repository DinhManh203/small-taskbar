//! Nhịp chuyển động dùng chung: khung hình bám vsync cho phần tự vẽ, hiệu ứng mở/đóng chạy trong DWM.
//!
//! Cửa sổ nào còn chuyển động thì gọi [`request_frame`] sau mỗi lần vẽ, và nhận [`WM_APP_FRAME`] ở lần
//! quét màn hình kế tiếp. Không còn gì chuyển động thì không ai gọi, luồng nhịp ngủ hẳn.

use std::cell::{Cell, RefCell};
use std::sync::{Condvar, Mutex, Once, PoisonError};
use std::time::{Duration, Instant};

use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::Foundation::{IReference, TimeSpan};
use windows::UI::Composition::{Compositor, Visual};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, PostMessageW, SW_HIDE, SetTimer, ShowWindow, WM_APP};
use windows::core::{HSTRING, Interface, h};

use crate::spring::{self, animations_enabled};

/// Tới lượt vẽ khung hình kế tiếp.
pub const WM_APP_FRAME: u32 = WM_APP + 10;
/// Bộ hẹn ẩn hẳn cửa sổ sau khi mờ xong; cửa sổ dùng [`fade_out`] phải chuyển nó cho [`finish_fade_out`].
pub const TIMER_FADE_OUT: usize = 90;

/// Hằng số thời gian (giây) của các chuyển động tự vẽ: sau 3 lần khoảng này là gần như xong.
pub const TAU_HOVER: f32 = 0.035;
pub const TAU_MOVE: f32 = 0.055;
pub const TAU_SCROLL: f32 = 0.060;

const FADE_IN_MS: i64 = 130;
const FADE_OUT_MS: i64 = 90;

static WAITING: Mutex<Vec<isize>> = Mutex::new(Vec::new());
static WAKE: Condvar = Condvar::new();
static START: Once = Once::new();

pub fn request_frame(hwnd: HWND) {
    START.call_once(|| {
        std::thread::spawn(run_clock);
    });
    let id = hwnd.0 as isize;
    let mut list = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    if !list.contains(&id) {
        list.push(id);
        WAKE.notify_one();
    }
}

fn run_clock() {
    loop {
        let list = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
        drop(WAKE.wait_while(list, |l| l.is_empty()).unwrap_or_else(PoisonError::into_inner));
        // SAFETY: Chờ tới lần quét kế tiếp; DWM không trả lời thì tự giữ nhịp khoảng 144 Hz.
        if unsafe { DwmFlush() }.is_err() {
            std::thread::sleep(Duration::from_millis(7));
        }
        let ready = std::mem::take(&mut *WAITING.lock().unwrap_or_else(PoisonError::into_inner));
        for id in ready {
            // SAFETY: `PostMessageW` không chặn; cửa sổ đã huỷ thì Windows bỏ qua.
            unsafe {
                let _ = PostMessageW(Some(HWND(id as *mut _)), WM_APP_FRAME, WPARAM(0), LPARAM(0));
            }
        }
    }
}

/// Đo thời gian giữa hai khung hình liên tiếp của một cửa sổ.
#[derive(Default)]
pub struct Lap(Cell<Option<Instant>>);

impl Lap {
    /// Giây kể từ lần vẽ trước; `0` khi vừa bắt đầu chuyển động, vô cực khi Windows tắt hiệu ứng
    /// (mọi thứ tới đích ngay).
    pub fn next(&self) -> f32 {
        if !animations_enabled() {
            return f32::INFINITY;
        }
        let now = Instant::now();
        self.0.replace(Some(now)).map_or(0.0, |t| (now - t).as_secs_f32().min(0.05))
    }

    /// Kết thúc lượt vẽ: hẹn khung kế tiếp nếu còn chuyển động.
    pub fn finish(&self, hwnd: HWND, moving: bool) {
        if moving {
            request_frame(hwnd);
        } else {
            self.0.set(None);
        }
    }
}

/// Phần quãng đường đi được sau `dt` giây khi tiến dần tới đích; không phụ thuộc tần số quét.
pub fn progress(dt: f32, tau: f32) -> f32 {
    1.0 - (-dt / tau).exp()
}

/// Độ sáng nền hover của từng nút, sáng lên và tắt dần thay vì nhảy tức thì.
pub struct Glow<T>(RefCell<Vec<(T, f32)>>);

impl<T> Default for Glow<T> {
    fn default() -> Self {
        Self(RefCell::default())
    }
}

impl<T: Copy + PartialEq> Glow<T> {
    /// Tiến `dt` giây, `hot` là các nút đang được trỏ tới. Trả về `true` nếu còn đang đổi.
    pub fn step(&self, hot: &[T], dt: f32) -> bool {
        let mut list = self.0.borrow_mut();
        for &t in hot {
            if !list.iter().any(|&(k, _)| k == t) {
                list.push((t, 0.0));
            }
        }
        let k = progress(dt, TAU_HOVER);
        let mut moving = false;
        for (t, level) in list.iter_mut() {
            let goal = if hot.contains(t) { 1.0 } else { 0.0 };
            *level += (goal - *level) * k;
            if (goal - *level).abs() < 0.02 {
                *level = goal;
            }
            moving |= *level != goal;
        }
        list.retain(|&(t, level)| level > 0.0 || hot.contains(&t));
        moving
    }

    pub fn of(&self, t: T) -> f32 {
        self.0.borrow().iter().find(|&&(k, _)| k == t).map_or(0.0, |&(_, level)| level)
    }

    pub fn clear(&self) {
        self.0.borrow_mut().clear();
    }
}

fn animate_opacity(comp: &Compositor, visual: &Visual, from: Option<f32>, to: f32, ms: i64) -> windows::core::Result<()> {
    let ease = comp.CreateCubicBezierEasingFunction(Vector2 { x: 0.2, y: 0.0 }, Vector2 { x: 0.0, y: 1.0 })?;
    let anim = comp.CreateScalarKeyFrameAnimation()?;
    anim.SetDuration(TimeSpan { duration: ms * 10_000 })?;
    if let Some(from) = from {
        anim.InsertKeyFrame(0.0, from)?;
    }
    anim.InsertKeyFrameWithEasingFunction(1.0, to, &ease)?;
    visual.StartAnimation(h!("Opacity"), &anim)
}

/// Đổi độ mờ của một lớp hình, có chuyển tiếp nếu Windows bật hiệu ứng.
pub fn fade_to(comp: &Compositor, visual: &impl Interface, to: f32) {
    let Ok(visual) = &visual.cast::<Visual>() else {
        return;
    };
    if !animations_enabled() || animate_opacity(comp, visual, None, to, FADE_IN_MS).is_err() {
        let _ = visual.StopAnimation(h!("Opacity"));
        let _ = visual.SetOpacity(to);
    }
}

/// Mở cửa sổ nổi: hiện dần và trượt `slide` điểm ảnh về đúng chỗ. Gọi ngay trước `ShowWindow`.
pub fn reveal(hwnd: HWND, comp: &Compositor, root: &impl Interface, slide: f32, smooth: bool) {
    // SAFETY: Huỷ lần ẩn đang hẹn dở của chính cửa sổ này.
    unsafe {
        let _ = KillTimer(Some(hwnd), TIMER_FADE_OUT);
    }
    enter(comp, root, (0.0, slide), smooth);
}

/// Cho một lớp hình hiện dần và trượt từ `(x, y)` điểm ảnh về đúng chỗ.
pub fn enter(comp: &Compositor, root: &impl Interface, (x, y): (f32, f32), smooth: bool) {
    let Ok(root) = &root.cast::<Visual>() else {
        return;
    };
    let offset: &HSTRING = h!("Offset");
    let _ = root.StopAnimation(offset);
    if !animations_enabled() || animate_opacity(comp, root, Some(0.0), 1.0, FADE_IN_MS).is_err() {
        let _ = root.StopAnimation(h!("Opacity"));
        let _ = root.SetOpacity(1.0);
        let _ = root.SetOffset(Vector3::zero());
        return;
    }
    let _ = root.SetOffset(Vector3 { x, y, z: 0.0 });
    let slid = comp.CreateSpringVector3Animation().and_then(|anim| {
        anim.SetPeriod(spring::period(0.24))?;
        anim.SetDampingRatio(if smooth { 1.0 } else { 0.80 })?;
        let target: IReference<Vector3> = Vector3::zero().into();
        anim.SetFinalValue(&target)?;
        root.StartAnimation(offset, &anim)
    });
    if slid.is_err() {
        let _ = root.SetOffset(Vector3::zero());
    }
}

/// Đóng cửa sổ nổi: mờ dần rồi mới ẩn hẳn.
pub fn fade_out(hwnd: HWND, comp: &Compositor, root: &impl Interface) {
    let fade = |root: Visual| animate_opacity(comp, &root, None, 0.0, FADE_OUT_MS);
    let fading = animations_enabled() && root.cast::<Visual>().and_then(fade).is_ok();
    // SAFETY: Hẹn giờ và ẩn chính cửa sổ này.
    unsafe {
        if !fading || SetTimer(Some(hwnd), TIMER_FADE_OUT, FADE_OUT_MS as u32 + 10, None) == 0 {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

/// Xử lý [`TIMER_FADE_OUT`].
pub fn finish_fade_out(hwnd: HWND) {
    // SAFETY: Như trên; bộ hẹn chỉ dùng một lần.
    unsafe {
        let _ = KillTimer(Some(hwnd), TIMER_FADE_OUT);
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_does_not_depend_on_refresh_rate() {
        let run = |hz: u32| {
            let (mut x, dt) = (0.0f32, 1.0 / hz as f32);
            for _ in 0..hz / 10 {
                x += (1.0 - x) * progress(dt, TAU_MOVE);
            }
            x
        };
        assert!((run(60) - run(120)).abs() < 0.001 && (run(120) - run(240)).abs() < 0.001);
        assert_eq!(progress(f32::INFINITY, TAU_MOVE), 1.0);
    }

    #[test]
    fn glow_fades_in_and_out_then_rests() {
        let glow = Glow::default();
        assert!(glow.step(&[1], 0.0));
        assert!(glow.step(&[1], 0.02) && glow.of(1) > 0.2 && glow.of(1) < 0.9);
        while glow.step(&[1], 0.007) {}
        assert_eq!(glow.of(1), 1.0);
        assert!(glow.step(&[2], 0.007) && glow.of(1) < 1.0);
        while glow.step(&[2], 0.007) {}
        assert_eq!((glow.of(1), glow.of(2)), (0.0, 1.0));
        assert!(!glow.step(&[], f32::INFINITY));
        assert_eq!(glow.of(2), 0.0);
    }
}
