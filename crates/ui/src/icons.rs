//! Thư viện biểu tượng vector Direct2D viết mới cho TaskbarUI:
//! sắc nét ở mọi mức DPI, không phụ thuộc ảnh bitmap hay gói icon ngoài.

use std::f32::consts::PI;

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW,
    D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_CAP_STYLE_ROUND,
    D2D1_ELLIPSE, D2D1_LINE_JOIN_ROUND, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE, ID2D1Brush,
    ID2D1Factory, ID2D1RenderTarget, ID2D1StrokeStyle,
};

fn pt(x: f32, y: f32) -> Vector2 {
    Vector2 { x, y }
}

fn round_stroke(rt: &ID2D1RenderTarget) -> Option<ID2D1StrokeStyle> {
    // SAFETY: Truy vấn ID2D1Factory sở hữu render target và tạo stroke style bo tròn đầu nét.
    unsafe {
        let factory: ID2D1Factory = rt.GetFactory().ok()?;
        let props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 2.0,
            ..Default::default()
        };
        factory.CreateStrokeStyle(&props, None).ok()
    }
}

fn d2d_factory(rt: &ID2D1RenderTarget) -> Option<ID2D1Factory> {
    // SAFETY: Render target đang sống luôn trả về factory hợp lệ.
    unsafe { rt.GetFactory().ok() }
}

/// Nút Start: 4 ô vuông bo nhẹ 1.2 px xếp lưới 2×2.
pub fn draw_start(rt: &ID2D1RenderTarget, cx: f32, cy: f32, size: f32, brush: &ID2D1Brush) {
    let gap = (size * 0.1).max(1.5);
    let cell = (size - gap) * 0.5;
    let x0 = cx - size * 0.5;
    let y0 = cy - size * 0.5;
    let rad = (size * 0.08).clamp(0.8, 1.5);
    for row in 0..2 {
        for col in 0..2 {
            let x = x0 + col as f32 * (cell + gap);
            let y = y0 + row as f32 * (cell + gap);
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: x,
                    top: y,
                    right: x + cell,
                    bottom: y + cell,
                },
                radiusX: rad,
                radiusY: rad,
            };
            // SAFETY: `brush` và `rt` hợp lệ.
            unsafe { rt.FillRoundedRectangle(&rr, brush) };
        }
    }
}

pub fn draw_search(rt: &ID2D1RenderTarget, cx: f32, cy: f32, size: f32, brush: &ID2D1Brush) {
    let ss = round_stroke(rt);
    let sw = (size * 0.11).max(1.25);
    let r = size * 0.30;
    let ccx = cx - size * 0.08;
    let ccy = cy - size * 0.08;
    // SAFETY: Vẽ vòng tròn kính lúp và tay cầm.
    unsafe {
        rt.DrawEllipse(
            &D2D1_ELLIPSE {
                point: pt(ccx, ccy),
                radiusX: r,
                radiusY: r,
            },
            brush,
            sw,
            ss.as_ref(),
        );
        let d = r * 0.72;
        rt.DrawLine(
            pt(ccx + d, ccy + d),
            pt(cx + size * 0.36, cy + size * 0.36),
            brush,
            sw,
            ss.as_ref(),
        );
    }
}

pub fn draw_wifi(rt: &ID2D1RenderTarget, cx: f32, cy: f32, size: f32, brush: &ID2D1Brush) {
    let Some(factory) = d2d_factory(rt) else {
        return;
    };
    let ss = round_stroke(rt);
    let sw = (size * 0.105).max(1.2);
    let base_y = cy + size * 0.28;
    for k in [0.28f32, 0.50, 0.72] {
        let r = size * k * 0.85;
        let dx = r * (PI / 4.0).cos();
        let dy = r * (PI / 4.0).sin();
        // SAFETY: Dựng cung quạt đối xứng 90° qua `ID2D1PathGeometry`.
        unsafe {
            if let Ok(path) = factory.CreatePathGeometry()
                && let Ok(sink) = path.Open()
            {
                sink.BeginFigure(pt(cx - dx, base_y - dy), D2D1_FIGURE_BEGIN_HOLLOW);
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: pt(cx + dx, base_y - dy),
                    size: windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F {
                        width: r,
                        height: r,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
                let _ = sink.Close();
                rt.DrawGeometry(&path, brush, sw, ss.as_ref());
            }
        }
    }
    // SAFETY: Chấm tròn gốc sóng Wi-Fi.
    unsafe {
        let dot_r = (size * 0.085).max(1.1);
        rt.FillEllipse(
            &D2D1_ELLIPSE {
                point: pt(cx, base_y - dot_r * 0.15),
                radiusX: dot_r,
                radiusY: dot_r,
            },
            brush,
        );
    }
}

pub fn draw_ethernet(rt: &ID2D1RenderTarget, cx: f32, cy: f32, size: f32, brush: &ID2D1Brush) {
    let ss = round_stroke(rt);
    let sw = (size * 0.095).max(1.2);
    let hw = size * 0.34;
    let top = cy - size * 0.28;
    let bot = cy + size * 0.06;
    // SAFETY: Vẽ màn hình nhỏ và đường bus mạng bên dưới.
    unsafe {
        rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: cx - hw,
                    top,
                    right: cx + hw,
                    bottom: bot,
                },
                radiusX: 1.5,
                radiusY: 1.5,
            },
            brush,
            sw,
            ss.as_ref(),
        );
        rt.DrawLine(pt(cx, bot), pt(cx, cy + size * 0.28), brush, sw, ss.as_ref());
        rt.DrawLine(
            pt(cx - size * 0.32, cy + size * 0.28),
            pt(cx + size * 0.32, cy + size * 0.28),
            brush,
            sw,
            ss.as_ref(),
        );
    }
}

pub fn draw_offline(rt: &ID2D1RenderTarget, cx: f32, cy: f32, size: f32, brush: &ID2D1Brush) {
    let ss = round_stroke(rt);
    let sw = (size * 0.11).max(1.2);
    let r = size * 0.34;
    // SAFETY: Vòng tròn kèm gạch chéo báo mất mạng.
    unsafe {
        rt.DrawEllipse(
            &D2D1_ELLIPSE {
                point: pt(cx, cy),
                radiusX: r,
                radiusY: r,
            },
            brush,
            sw,
            ss.as_ref(),
        );
        let d = r * 0.72;
        rt.DrawLine(pt(cx - d, cy + d), pt(cx + d, cy - d), brush, sw, ss.as_ref());
    }
}

pub fn draw_speaker(
    rt: &ID2D1RenderTarget,
    cx: f32,
    cy: f32,
    size: f32,
    level: u8,
    muted: bool,
    brush: &ID2D1Brush,
) {
    let Some(factory) = d2d_factory(rt) else {
        return;
    };
    let ss = round_stroke(rt);
    let sw = (size * 0.105).max(1.2);
    let x0 = cx - size * 0.36;
    // SAFETY: Dựng thân loa dạng đa giác đặc.
    unsafe {
        if let Ok(path) = factory.CreatePathGeometry()
            && let Ok(sink) = path.Open()
        {
            sink.BeginFigure(pt(x0, cy - size * 0.14), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(pt(x0 + size * 0.16, cy - size * 0.14));
            sink.AddLine(pt(x0 + size * 0.34, cy - size * 0.31));
            sink.AddLine(pt(x0 + size * 0.34, cy + size * 0.31));
            sink.AddLine(pt(x0 + size * 0.16, cy + size * 0.14));
            sink.AddLine(pt(x0, cy + size * 0.14));
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            let _ = sink.Close();
            rt.FillGeometry(&path, brush, None);
        }
        if muted || level == 0 {
            let xx = cx + size * 0.22;
            let d = size * 0.15;
            rt.DrawLine(pt(xx - d, cy - d), pt(xx + d, cy + d), brush, sw, ss.as_ref());
            rt.DrawLine(pt(xx - d, cy + d), pt(xx + d, cy - d), brush, sw, ss.as_ref());
        } else {
            let waves: &[f32] = if level > 50 { &[0.20, 0.36] } else { &[0.20] };
            for wr in waves {
                let r = size * wr;
                if let Ok(path) = factory.CreatePathGeometry()
                    && let Ok(sink) = path.Open()
                {
                    let wx = x0 + size * 0.42;
                    let dx = r * 0.55;
                    let dy = r * 0.80;
                    sink.BeginFigure(pt(wx + dx, cy - dy), D2D1_FIGURE_BEGIN_HOLLOW);
                    sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: pt(wx + dx, cy + dy),
                        size: windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F {
                            width: r,
                            height: r,
                        },
                        rotationAngle: 0.0,
                        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                        arcSize: D2D1_ARC_SIZE_SMALL,
                    });
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    let _ = sink.Close();
                    rt.DrawGeometry(&path, brush, sw, ss.as_ref());
                }
            }
        }
    }
}

pub fn draw_battery(
    rt: &ID2D1RenderTarget,
    cx: f32,
    cy: f32,
    size: f32,
    bat: taskbar_core::data::BatteryStatus,
    accent: D2D1_COLOR_F,
    brush: &ID2D1Brush,
) {
    let percent = bat.percent;
    let charging = bat.charging;
    let w = size * 0.86;
    let h = size * 0.50;
    let x0 = cx - w * 0.5 - 1.0;
    let y0 = cy - h * 0.5;
    let sw = 1.25;
    // SAFETY: Vẽ thân pin, đầu cực dương và mức dung lượng bên trong.
    unsafe {
        rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: x0,
                    top: y0,
                    right: x0 + w,
                    bottom: y0 + h,
                },
                radiusX: 2.0,
                radiusY: 2.0,
            },
            brush,
            sw,
            None,
        );
        rt.FillRectangle(
            &D2D_RECT_F {
                left: x0 + w + 1.0,
                top: cy - h * 0.22,
                right: x0 + w + 2.8,
                bottom: cy + h * 0.22,
            },
            brush,
        );
        let pad = 2.0;
        let max_fw = (w - pad * 2.0).max(1.0);
        let fw = max_fw * (f32::from(percent.min(100)) / 100.0);
        if fw > 0.5 {
            let fill_color = if charging {
                D2D1_COLOR_F { r: 0.30, g: 0.82, b: 0.55, a: 1.0 }
            } else if percent <= 20 {
                D2D1_COLOR_F { r: 0.96, g: 0.36, b: 0.33, a: 1.0 }
            } else {
                accent
            };
            if let Ok(fill) = rt.CreateSolidColorBrush(&fill_color, None) {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: x0 + pad,
                            top: y0 + pad,
                            right: x0 + pad + fw,
                            bottom: y0 + h - pad,
                        },
                        radiusX: 1.0,
                        radiusY: 1.0,
                    },
                    &fill,
                );
            }
        }
    }
}

pub fn draw_sliders(rt: &ID2D1RenderTarget, cx: f32, cy: f32, size: f32, brush: &ID2D1Brush) {
    let ss = round_stroke(rt);
    let sw = (size * 0.10).max(1.2);
    let hw = size * 0.38;
    let rows = [(cy - size * 0.22, cx + size * 0.12), (cy, cx - size * 0.15), (cy + size * 0.22, cx + size * 0.20)];
    let kr = (size * 0.11).max(1.4);
    // SAFETY: Vẽ 3 thanh trượt của nút Trung tâm điều khiển.
    unsafe {
        for (ry, kx) in rows {
            rt.DrawLine(pt(cx - hw, ry), pt(cx + hw, ry), brush, sw, ss.as_ref());
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: pt(kx, ry),
                    radiusX: kr,
                    radiusY: kr,
                },
                brush,
            );
        }
    }
}

pub fn draw_menu(rt: &ID2D1RenderTarget, cx: f32, cy: f32, size: f32, brush: &ID2D1Brush) {
    let ss = round_stroke(rt);
    let sw = (size * 0.105).max(1.25);
    let hw = size * 0.34;
    let dy = size * 0.24;
    // SAFETY: Vẽ 3 gạch ngang đều nhau.
    unsafe {
        for y in [cy - dy, cy, cy + dy] {
            rt.DrawLine(pt(cx - hw, y), pt(cx + hw, y), brush, sw, ss.as_ref());
        }
    }
}

pub fn draw_cpu(rt: &ID2D1RenderTarget, cx: f32, cy: f32, size: f32, brush: &ID2D1Brush) {
    let ss = round_stroke(rt);
    let sw = (size * 0.10).max(1.1);
    let r = size * 0.26;
    let pin = size * 0.14;
    // SAFETY: Vẽ lõi chip và các chân chip 4 cạnh.
    unsafe {
        rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: cx - r,
                    top: cy - r,
                    right: cx + r,
                    bottom: cy + r,
                },
                radiusX: 1.5,
                radiusY: 1.5,
            },
            brush,
            sw,
            ss.as_ref(),
        );
        for d in [-r * 0.45, r * 0.45] {
            rt.DrawLine(pt(cx + d, cy - r - pin), pt(cx + d, cy - r), brush, sw, ss.as_ref());
            rt.DrawLine(pt(cx + d, cy + r), pt(cx + d, cy + r + pin), brush, sw, ss.as_ref());
            rt.DrawLine(pt(cx - r - pin, cy + d), pt(cx - r, cy + d), brush, sw, ss.as_ref());
            rt.DrawLine(pt(cx + r, cy + d), pt(cx + r + pin, cy + d), brush, sw, ss.as_ref());
        }
    }
}

pub fn draw_settings(rt: &ID2D1RenderTarget, cx: f32, cy: f32, size: f32, brush: &ID2D1Brush) {
    let ss = round_stroke(rt);
    let sw = (size * 0.105).max(1.2);
    let outer = size * 0.30;
    let tooth = size * 0.11;
    // SAFETY: Vẽ bánh răng tối giản với 8 răng đều nhau.
    unsafe {
        rt.DrawEllipse(
            &D2D1_ELLIPSE {
                point: pt(cx, cy),
                radiusX: outer,
                radiusY: outer,
            },
            brush,
            sw,
            ss.as_ref(),
        );
        for i in 0..8 {
            let a = i as f32 * PI * 0.25;
            rt.DrawLine(
                pt(cx + a.cos() * outer, cy + a.sin() * outer),
                pt(cx + a.cos() * (outer + tooth), cy + a.sin() * (outer + tooth)),
                brush,
                sw,
                ss.as_ref(),
            );
        }
        let inner = size * 0.11;
        rt.DrawEllipse(
            &D2D1_ELLIPSE {
                point: pt(cx, cy),
                radiusX: inner,
                radiusY: inner,
            },
            brush,
            sw,
            ss.as_ref(),
        );
    }
}

pub fn draw_lock(rt: &ID2D1RenderTarget, cx: f32, cy: f32, size: f32, brush: &ID2D1Brush) {
    let Some(factory) = d2d_factory(rt) else {
        return;
    };
    let ss = round_stroke(rt);
    let sw = (size * 0.105).max(1.2);
    let bw = size * 0.56;
    let bh = size * 0.40;
    let bx = cx - bw * 0.5;
    let by = cy - size * 0.04;
    let sr = size * 0.17;
    // SAFETY: Vẽ thân ổ khoá và càng khoá dạng vòm.
    unsafe {
        rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: bx,
                    top: by,
                    right: bx + bw,
                    bottom: by + bh,
                },
                radiusX: 2.0,
                radiusY: 2.0,
            },
            brush,
            sw,
            ss.as_ref(),
        );
        if let Ok(path) = factory.CreatePathGeometry()
            && let Ok(sink) = path.Open()
        {
            sink.BeginFigure(pt(cx - sr, by), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddLine(pt(cx - sr, by - sr * 0.65));
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: pt(cx + sr, by - sr * 0.65),
                size: windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F {
                    width: sr,
                    height: sr,
                },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
            sink.AddLine(pt(cx + sr, by));
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            let _ = sink.Close();
            rt.DrawGeometry(&path, brush, sw, ss.as_ref());
        }
    }
}

pub fn draw_sleep(rt: &ID2D1RenderTarget, cx: f32, cy: f32, size: f32, brush: &ID2D1Brush) {
    let Some(factory) = d2d_factory(rt) else {
        return;
    };
    let ss = round_stroke(rt);
    let sw = (size * 0.105).max(1.2);
    let r = size * 0.34;
    let p1 = pt(cx + r * 0.25, cy - r * 0.92);
    let p2 = pt(cx + r * 0.92, cy + r * 0.25);
    // SAFETY: Dựng trăng khuyết bằng 2 cung đối chiều.
    unsafe {
        if let Ok(path) = factory.CreatePathGeometry()
            && let Ok(sink) = path.Open()
        {
            sink.BeginFigure(p1, D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: p2,
                size: windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F {
                    width: r,
                    height: r,
                },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_LARGE,
            });
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: p1,
                size: windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F {
                    width: r * 0.78,
                    height: r * 0.78,
                },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            let _ = sink.Close();
            rt.DrawGeometry(&path, brush, sw, ss.as_ref());
        }
    }
}

pub fn draw_restart(rt: &ID2D1RenderTarget, cx: f32, cy: f32, size: f32, brush: &ID2D1Brush) {
    let Some(factory) = d2d_factory(rt) else {
        return;
    };
    let ss = round_stroke(rt);
    let sw = (size * 0.105).max(1.2);
    let r = size * 0.32;
    let p_start = pt(cx + r, cy);
    let p_end = pt(cx + r * 0.35, cy - r * 0.92);
    // SAFETY: Dựng cung mũi tên xoay ngược 300°.
    unsafe {
        if let Ok(path) = factory.CreatePathGeometry()
            && let Ok(sink) = path.Open()
        {
            sink.BeginFigure(p_start, D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: p_end,
                size: windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F {
                    width: r,
                    height: r,
                },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_LARGE,
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            let _ = sink.Close();
            rt.DrawGeometry(&path, brush, sw, ss.as_ref());
        }
        rt.DrawLine(p_end, pt(p_end.x - size * 0.18, p_end.y + size * 0.02), brush, sw, ss.as_ref());
        rt.DrawLine(p_end, pt(p_end.x - size * 0.02, p_end.y + size * 0.18), brush, sw, ss.as_ref());
    }
}

pub fn draw_power(rt: &ID2D1RenderTarget, cx: f32, cy: f32, size: f32, brush: &ID2D1Brush) {
    let Some(factory) = d2d_factory(rt) else {
        return;
    };
    let ss = round_stroke(rt);
    let sw = (size * 0.11).max(1.25);
    let r = size * 0.31;
    let dx = r * 0.62;
    let dy = r * 0.78;
    // SAFETY: Dựng vòng hở nút nguồn và vạch đứng ở đỉnh.
    unsafe {
        if let Ok(path) = factory.CreatePathGeometry()
            && let Ok(sink) = path.Open()
        {
            sink.BeginFigure(pt(cx + dx, cy - dy), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: pt(cx - dx, cy - dy),
                size: windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F {
                    width: r,
                    height: r,
                },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_LARGE,
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            let _ = sink.Close();
            rt.DrawGeometry(&path, brush, sw, ss.as_ref());
        }
        rt.DrawLine(pt(cx, cy - r * 1.15), pt(cx, cy - r * 0.08), brush, sw, ss.as_ref());
    }
}

pub fn draw_chevron_right(rt: &ID2D1RenderTarget, cx: f32, cy: f32, size: f32, brush: &ID2D1Brush) {
    let ss = round_stroke(rt);
    let sw = (size * 0.13).max(1.2);
    let dx = size * 0.18;
    let dy = size * 0.28;
    // SAFETY: Vẽ dấu mũi tên `>`.
    unsafe {
        rt.DrawLine(pt(cx - dx, cy - dy), pt(cx + dx, cy), brush, sw, ss.as_ref());
        rt.DrawLine(pt(cx + dx, cy), pt(cx - dx, cy + dy), brush, sw, ss.as_ref());
    }
}

pub fn draw_app_fallback(rt: &ID2D1RenderTarget, cx: f32, cy: f32, size: f32, brush: &ID2D1Brush) {
    let r = size * 0.34;
    // SAFETY: Khung bo 3 px tối giản khi ứng dụng không trả về icon.
    unsafe {
        rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: cx - r,
                    top: cy - r,
                    right: cx + r,
                    bottom: cy + r,
                },
                radiusX: 3.0,
                radiusY: 3.0,
            },
            brush,
            1.3,
            None,
        );
    }
}
