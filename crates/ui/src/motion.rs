//! Nhịp chuyển động dùng chung: khung hình bám vsync cho phần tự vẽ, hiệu ứng mở/đóng chạy trong DWM.
//!
//! Cửa sổ nào còn chuyển động thì gọi [`request_frame`] sau mỗi lần vẽ, và nhận [`WM_APP_FRAME`] ở lần
//! quét màn hình kế tiếp. Không còn gì chuyển động thì không ai gọi, luồng nhịp ngủ hẳn.

use std::cell::{Cell, RefCell};
use std::sync::{Condvar, Mutex, Once, PoisonError};
use std::time::{Duration, Instant};

use windows::Foundation::Numerics::{Matrix3x2, Vector2, Vector3};
use windows::Foundation::{IReference, TimeSpan};
use windows::UI::Composition::{Compositor, Visual};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Direct2D::ID2D1RenderTarget;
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

/// Hai nhịp gần hơn khoảng này là cùng một lần quét: `DwmFlush` đôi lúc trả về sớm, vẽ thêm chỉ phí CPU.
const TICK_MIN: Duration = Duration::from_micros(3500);

fn run_clock() {
    let mut last = Instant::now();
    loop {
        let list = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
        drop(WAKE.wait_while(list, |l| l.is_empty()).unwrap_or_else(PoisonError::into_inner));
        loop {
            // SAFETY: Chờ tới lần quét kế tiếp; DWM không trả lời thì tự giữ nhịp khoảng 144 Hz.
            if unsafe { DwmFlush() }.is_err() {
                std::thread::sleep(Duration::from_millis(7));
            }
            if last.elapsed() >= TICK_MIN {
                break;
            }
        }
        last = Instant::now();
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

/// Lò xo một chiều cho phần tự vẽ: tới đích thì nảy nhẹ một nhịp rồi dừng hẳn.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bounce {
    pub x: f32,
    v: f32,
}

/// Tần số góc (rad/s) và độ tắt dần: dừng sau khoảng một phần tư giây, vượt đích chừng 9%.
const BOUNCE_SPEED: f32 = 30.0;
const BOUNCE_DAMPING: f32 = 0.6;

impl Bounce {
    pub const fn at(x: f32) -> Self {
        Self { x, v: 0.0 }
    }

    /// Tiến `dt` giây tới `goal`; `true` nếu còn đang chuyển động.
    pub fn step(&mut self, goal: f32, dt: f32) -> bool {
        if !dt.is_finite() {
            *self = Self::at(goal);
            return false;
        }
        // Chia nhỏ để kết quả không đổi theo tần số quét và không bao giờ vọt xa.
        let mut left = dt;
        while left > 0.0 {
            let h = left.min(0.004);
            self.v += ((goal - self.x) * BOUNCE_SPEED - 2.0 * BOUNCE_DAMPING * self.v) * BOUNCE_SPEED * h;
            self.x += self.v * h;
            left -= h;
        }
        let rest = (goal - self.x).abs() < 0.004 && self.v.abs() < 0.08;
        if rest {
            *self = Self::at(goal);
        }
        !rest
    }
}

/// Nút đang được trỏ tới và bị nhấn tới mức nào, để vẽ nội dung của nó nhấc lên hay lún xuống.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Touch {
    lift: f32,
    press: f32,
}

/// Quãng nhấc lên (DIP) của biểu tượng đang được trỏ tới.
const LIFT: f32 = 2.0;

impl Touch {
    /// Tỉ lệ của nút rộng `size` DIP; nút càng lớn lún càng ít để quãng dịch ở mép vẫn như nhau.
    pub fn scale(self, size: f32) -> f32 {
        1.0 - self.press * (6.0 / size.max(1.0)).min(0.14)
    }

    /// Bánh răng cài đặt xoay một nấc răng khi được trỏ tới; đứng yên thì hình trùng như cũ nên không cần xoay.
    pub fn spin(self) -> f32 {
        if self.lift == 1.0 { 0.0 } else { self.lift * 0.25 }
    }

    pub fn pressed(self) -> f32 {
        self.press
    }

    /// Độ dời dọc; lúc đứng yên khớp đúng điểm ảnh cạnh `px` DIP để biểu tượng giữ nét.
    pub fn rise(self, px: f32) -> f32 {
        let y = -LIFT * self.lift;
        if self.lift == 1.0 { (y / px).round() * px } else { y }
    }
}

struct Lit<T> {
    key: T,
    level: f32,
    lift: Bounce,
    press: Bounce,
    /// Vừa nhấn: phải lún gần hết rồi mới bật lại, nếu không cú bấm nhanh chẳng thấy gì.
    tap: bool,
}

/// Phản hồi của từng nút: nền hover sáng lên và tắt dần, nội dung nhấc lên khi trỏ và lún khi nhấn.
pub struct Glow<T> {
    list: RefCell<Vec<Lit<T>>>,
    held: Cell<Option<T>>,
}

impl<T> Default for Glow<T> {
    fn default() -> Self {
        Self { list: RefCell::default(), held: Cell::new(None) }
    }
}

impl<T: Copy + PartialEq> Glow<T> {
    fn entry(list: &mut Vec<Lit<T>>, key: T) -> &mut Lit<T> {
        let at = list.iter().position(|l| l.key == key).unwrap_or_else(|| {
            list.push(Lit { key, level: 0.0, lift: Bounce::default(), press: Bounce::default(), tap: false });
            list.len() - 1
        });
        &mut list[at]
    }

    /// Nhấn xuống một nút; bên gọi tự hẹn khung hình kế tiếp.
    pub fn press(&self, key: T) {
        self.held.set(Some(key));
        Self::entry(&mut self.list.borrow_mut(), key).tap = true;
    }

    /// Nhả nút đang nhấn; `true` nếu có.
    pub fn release(&self) -> bool {
        self.held.take().is_some()
    }

    /// Tiến `dt` giây, `hot` là các nút đang được trỏ tới. Trả về `true` nếu còn đang đổi.
    pub fn step(&self, hot: &[T], dt: f32) -> bool {
        let mut list = self.list.borrow_mut();
        for &t in hot {
            Self::entry(&mut list, t);
        }
        let k = progress(dt, TAU_HOVER);
        let held = self.held.get();
        let mut moving = false;
        for l in list.iter_mut() {
            let goal = if hot.contains(&l.key) { 1.0 } else { 0.0 };
            l.level += (goal - l.level) * k;
            if (goal - l.level).abs() < 0.02 {
                l.level = goal;
            }
            let down = dt.is_finite() && (l.tap || held == Some(l.key));
            moving |= l.level != goal;
            moving |= l.lift.step(goal, dt);
            moving |= l.press.step(if down { 1.0 } else { 0.0 }, dt);
            if l.press.x > 0.7 || !down {
                l.tap = false;
                moving |= down && held != Some(l.key);
            }
        }
        list.retain(|l| {
            let still = l.level == 0.0 && l.lift == Bounce::default() && l.press == Bounce::default();
            !still || l.tap || hot.contains(&l.key) || held == Some(l.key)
        });
        moving
    }

    pub fn of(&self, t: T) -> f32 {
        self.list.borrow().iter().find(|l| l.key == t).map_or(0.0, |l| l.level)
    }

    pub fn touch(&self, t: T) -> Touch {
        let list = self.list.borrow();
        list.iter().find(|l| l.key == t).map_or(Touch::default(), |l| Touch { lift: l.lift.x, press: l.press.x })
    }

    /// Sáng sẵn đúng các nút này, không chuyển tiếp.
    pub fn snap(&self, hot: &[T]) {
        self.clear();
        self.step(hot, f32::INFINITY);
    }

    pub fn clear(&self) {
        self.list.borrow_mut().clear();
        self.held.set(None);
    }
}

/// Các hàng của bảng trượt vào chỗ nối đuôi nhau khi bảng vừa mở.
#[derive(Default)]
pub struct Intro {
    start: Cell<Option<Instant>>,
    down: Cell<bool>,
}

const INTRO_ROW: f32 = 0.028;
const INTRO_TIME: f32 = 0.26;
const INTRO_SHIFT: f32 = 16.0;
/// Hàng chậm nhất; bảng dài tới đâu cũng xong trong khoảng nửa giây.
const INTRO_ROWS: f32 = 7.0;

impl Intro {
    /// Bắt đầu; `above` là bảng mở lên trên thanh nên các hàng trượt từ dưới lên.
    pub fn begin(&self, above: bool) {
        self.down.set(!above);
        self.start.set(animations_enabled().then(Instant::now));
    }

    fn time(&self) -> Option<f32> {
        self.start.get().map(|t| t.elapsed().as_secs_f32())
    }

    /// Còn hàng nào chưa vào chỗ.
    pub fn moving(&self) -> bool {
        let on = self.time().is_some_and(|t| t < INTRO_TIME + INTRO_ROW * INTRO_ROWS);
        if !on {
            self.start.set(None);
        }
        on
    }

    /// Độ dời dọc hiện tại (DIP) của hàng `row`.
    pub fn shift(&self, row: f32) -> f32 {
        let y = self.time().map_or(0.0, |t| intro_shift(t, row));
        if self.down.get() { -y } else { y }
    }
}

fn intro_shift(t: f32, row: f32) -> f32 {
    let left = 1.0 - ((t - row.min(INTRO_ROWS) * INTRO_ROW) / INTRO_TIME).clamp(0.0, 1.0);
    INTRO_SHIFT * left * left * left
}

/// Chuông rung tắt dần: góc nghiêng (phần của nửa vòng) sau `t` giây.
pub const RING_TIME: f32 = 0.9;

pub fn ring_turn(t: f32) -> f32 {
    let left = (1.0 - t / RING_TIME).clamp(0.0, 1.0);
    0.11 * left * left * (t * 22.0).sin()
}

/// Vẽ `draw` được phóng quanh `center` theo `scale`, xoay `turn` (phần của nửa vòng) rồi dời dọc `dy` DIP.
pub fn placed(rt: &ID2D1RenderTarget, center: (f32, f32), (scale, turn, dy): (f32, f32, f32), draw: impl FnOnce()) {
    if scale == 1.0 && turn == 0.0 && dy == 0.0 {
        return draw();
    }
    let (sin, cos) = (turn * std::f32::consts::PI).sin_cos();
    let (a, b) = (scale * cos, scale * sin);
    let (cx, cy) = center;
    let (x, y) = (cx - cx * a + cy * b, cy - cx * b - cy * a + dy);
    let mut base = Matrix3x2::identity();
    // SAFETY: `rt` đang trong `BeginDraw`; phép biến đổi cũ được trả lại ngay sau khi vẽ.
    unsafe {
        rt.GetTransform(&mut base);
        rt.SetTransform(&Matrix3x2 {
            m11: a * base.m11 + b * base.m21,
            m12: a * base.m12 + b * base.m22,
            m21: a * base.m21 - b * base.m11,
            m22: a * base.m22 - b * base.m12,
            m31: x * base.m11 + y * base.m21 + base.m31,
            m32: x * base.m12 + y * base.m22 + base.m32,
        });
        draw();
        rt.SetTransform(&base);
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
    if slide != 0.0 {
        let _ = grow(comp, root, slide > 0.0, GROW_FROM, 1.0, GROW_MS);
    }
}

/// Bảng nở ra từ phía thanh khi mở và thu lại về đó khi đóng.
const GROW_FROM: f32 = 0.94;
const SHRINK_TO: f32 = 0.97;
const GROW_MS: i64 = 260;

/// Phóng lớp hình từ `from` tới `to`, giữ yên cạnh dưới (`bottom`) hoặc cạnh trên.
fn grow(comp: &Compositor, root: &impl Interface, bottom: bool, from: f32, to: f32, ms: i64) -> windows::core::Result<()> {
    let root: Visual = root.cast()?;
    let size = root.Size()?;
    root.SetCenterPoint(Vector3 { x: size.x * 0.5, y: if bottom { size.y } else { 0.0 }, z: 0.0 })?;
    root.StopAnimation(h!("Scale"))?;
    let at = |s| Vector3 { x: s, y: s, z: 1.0 };
    root.SetScale(at(1.0))?;
    if !animations_enabled() {
        return Ok(());
    }
    let ease = comp.CreateCubicBezierEasingFunction(Vector2 { x: 0.1, y: 0.9 }, Vector2 { x: 0.2, y: 1.0 })?;
    let anim = comp.CreateVector3KeyFrameAnimation()?;
    anim.SetDuration(TimeSpan { duration: ms * 10_000 })?;
    anim.InsertKeyFrame(0.0, at(from))?;
    anim.InsertKeyFrameWithEasingFunction(1.0, at(to), &ease)?;
    root.StartAnimation(h!("Scale"), &anim)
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
    // Chỉ lớp nào đã nở ra khi mở mới có tâm để thu lại; ảnh cửa sổ do DWM vẽ riêng nên bảng ảnh không co giãn.
    if fading && let Ok(c) = root.cast::<Visual>().and_then(|v| v.CenterPoint()) && c.x > 0.0 {
        let _ = grow(comp, root, c.y > 0.0, 1.0, SHRINK_TO, FADE_OUT_MS);
    }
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

    #[test]
    fn bounce_overshoots_a_little_then_rests() {
        for hz in [60.0, 120.0, 240.0] {
            let (mut b, mut peak, mut frames) = (Bounce::default(), 0.0f32, 0);
            while b.step(1.0, 1.0 / hz) {
                peak = peak.max(b.x);
                frames += 1;
                assert!(frames < hz as i32, "phải dừng trong một giây");
            }
            assert!((1.02..1.2).contains(&peak), "{peak}");
            assert_eq!(b, Bounce::at(1.0));
        }
    }

    #[test]
    fn quick_tap_still_sinks_and_everything_settles() {
        let glow = Glow::default();
        glow.press(3);
        assert!(glow.release() && !glow.release());
        let (mut deepest, mut frames) = (1.0f32, 0);
        while glow.step(&[], 1.0 / 120.0) {
            deepest = deepest.min(glow.touch(3).scale(20.0));
            frames += 1;
            assert!(frames < 120);
        }
        assert!(deepest < 0.91);
        assert_eq!(glow.touch(3), Touch::default());
        // Windows tắt hiệu ứng thì nhấn không làm gì cả.
        glow.press(3);
        assert!(!glow.step(&[], f32::INFINITY));
        assert_eq!(glow.touch(3).scale(20.0), 1.0);
    }

    #[test]
    fn lifted_icon_rests_on_whole_pixels() {
        let glow = Glow::default();
        glow.snap(&[1]);
        for scale in [1.0f32, 1.25, 1.5, 1.75] {
            let y = glow.touch(1).rise(1.0 / scale) * scale;
            assert!((y - y.round()).abs() < 1e-4 && y < 0.0);
        }
    }

    #[test]
    fn intro_rows_follow_each_other_and_end_in_place() {
        assert_eq!(intro_shift(0.0, 0.0), INTRO_SHIFT);
        assert!(intro_shift(0.1, 0.0) < intro_shift(0.1, 3.0));
        assert_eq!(intro_shift(INTRO_TIME + INTRO_ROW * INTRO_ROWS, 50.0), 0.0);
    }
}
