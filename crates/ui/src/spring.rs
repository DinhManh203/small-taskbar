//! Lò xo `Windows.UI.Composition` cho vạch chỉ báo ứng dụng đang mở và tôn trọng `reduced_motion`.

use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::Foundation::{IReference, TimeSpan};
use windows::UI::Composition::Compositor;
use windows::core::BOOL;
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

pub fn animations_enabled() -> bool {
    let mut on = BOOL(1);
    // SAFETY: `on` hợp lệ trên stack.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    ok.is_err() || on.as_bool()
}

/// Quy đổi chu kỳ `T` sang `Period = T / (2π)` của `Windows.UI.Composition`.
pub fn period(t_secs: f32) -> TimeSpan {
    TimeSpan {
        duration: ((f64::from(t_secs) / std::f64::consts::TAU) * 10_000_000.0).round() as i64,
    }
}

/// Đặt thẳng vạch chỉ báo vào chỗ, bỏ lò xo đang chạy.
pub fn place_indicator(visual: &windows::UI::Composition::SpriteVisual, x: f32, y: f32, w: f32, h: f32) {
    let _ = visual.StopAnimation(windows::core::h!("Offset"));
    let _ = visual.StopAnimation(windows::core::h!("Size"));
    let _ = visual.SetOffset(Vector3 { x, y, z: 0.0 });
    let _ = visual.SetSize(Vector2 { x: w, y: h });
}

pub fn animate_indicator(
    comp: &Compositor,
    visual: &windows::UI::Composition::SpriteVisual,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    smooth: bool,
) {
    let pos = Vector3 { x, y, z: 0.0 };
    let size = Vector2 { x: w, y: h };
    if !animations_enabled() {
        place_indicator(visual, x, y, w, h);
        return;
    }
    let damping = if smooth { 1.0 } else { 0.78 };
    if let Ok(anim) = comp.CreateSpringVector3Animation() {
        let _ = anim.SetPeriod(period(0.28));
        let _ = anim.SetDampingRatio(damping);
        let target: IReference<Vector3> = pos.into();
        let _ = anim.SetFinalValue(&target);
        let _ = visual.StartAnimation(windows::core::h!("Offset"), &anim);
    } else {
        let _ = visual.SetOffset(pos);
    }
    if let Ok(anim) = comp.CreateSpringVector2Animation() {
        let _ = anim.SetPeriod(period(0.28));
        let _ = anim.SetDampingRatio(damping);
        let target: IReference<Vector2> = size.into();
        let _ = anim.SetFinalValue(&target);
        let _ = visual.StartAnimation(windows::core::h!("Size"), &anim);
    } else {
        let _ = visual.SetSize(size);
    }
}
