//! Bộ vẽ Direct2D chạy trên thiết bị D3D11 WARP, xuất thẳng lên `CompositionDrawingSurface`.

use taskbar_core::data::Pic;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Foundation::Size;
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::UI::Composition::{
    CompositionDrawingSurface, CompositionGraphicsDevice, Compositor,
};
use windows::Win32::Foundation::{HMODULE, POINT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
    D2D1_BITMAP_PROPERTIES, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
    D2D1CreateFactory, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1, ID2D1RenderTarget,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGIDevice3};
use windows::Win32::System::WinRT::Composition::{
    ICompositionDrawingSurfaceInterop, ICompositorInterop,
};
use windows::core::Interface;

const FEATURE_LEVELS: &[D3D_FEATURE_LEVEL] = &[
    D3D_FEATURE_LEVEL_11_1,
    D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_10_0,
];

pub struct WarpPainter {
    d3d_device: ID3D11Device,
    _d2d_device: ID2D1Device,
    graphics_device: CompositionGraphicsDevice,
}

impl WarpPainter {
    pub fn new(compositor: &Compositor) -> windows::core::Result<Self> {
        // SAFETY: Tạo ID2D1Factory1 đơn luồng cho luồng giao diện.
        let d2d_factory: ID2D1Factory1 =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };

        let mut device = None;
        // SAFETY: Tạo thiết bị D3D11 WARP hỗ trợ BGRA để dùng chung với Direct2D/Composition.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(FEATURE_LEVELS),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )?;
        }
        let d3d_device = device.expect("D3D11CreateDevice trả Ok nhưng thiếu thiết bị");
        let dxgi_device: IDXGIDevice = d3d_device.cast()?;

        // SAFETY: `dxgi_device` có cờ BGRA_SUPPORT nên hợp lệ để tạo ID2D1Device.
        let d2d_device = unsafe { d2d_factory.CreateDevice(&dxgi_device)? };
        // Giới hạn bộ đệm texture D2D ở 1 MiB giống Pilune để giữ RAM thấp.
        // SAFETY: Thiết bị vừa tạo trên luồng UI.
        unsafe { d2d_device.SetMaximumTextureMemory(1 << 20) };

        let interop: ICompositorInterop = compositor.cast()?;
        // SAFETY: Gắn thiết bị Direct2D vào Compositor hiện tại.
        let graphics_device = unsafe { interop.CreateGraphicsDevice(&d2d_device)? };

        Ok(Self {
            d3d_device,
            _d2d_device: d2d_device,
            graphics_device,
        })
    }

    pub fn create_surface(
        &self,
        phys_w: i32,
        phys_h: i32,
    ) -> windows::core::Result<CompositionDrawingSurface> {
        self.graphics_device.CreateDrawingSurface(
            Size {
                Width: phys_w.max(1) as f32,
                Height: phys_h.max(1) as f32,
            },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )
    }

    pub fn repaint(
        &self,
        surface: &CompositionDrawingSurface,
        scale: f32,
        draw: impl FnOnce(&ID2D1RenderTarget),
    ) -> windows::core::Result<()> {
        let s = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
        let interop: ICompositionDrawingSurfaceInterop = surface.cast()?;
        let mut offset = POINT::default();
        // SAFETY: `BeginDraw`/`EndDraw` cân đối trên cùng surface.
        let ctx: ID2D1DeviceContext = unsafe { interop.BeginDraw(None, &mut offset)? };
        // SAFETY: Áp DPI, dịch gốc về atlas offset, vẽ và thả context trước `EndDraw`.
        unsafe {
            ctx.SetDpi(96.0 * s, 96.0 * s);
            ctx.SetTransform(&Matrix3x2::translation(
                offset.x as f32 / s,
                offset.y as f32 / s,
            ));
            ctx.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            ctx.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
            draw(&ctx);
            drop(ctx);
            interop.EndDraw()?;
        }
        Ok(())
    }

    pub fn trim(&self) {
        if let Ok(dxgi3) = self.d3d_device.cast::<IDXGIDevice3>() {
            // SAFETY: `dxgi3` lấy từ thiết bị D3D11 đang sống.
            unsafe { dxgi3.Trim() };
        }
    }
}

/// Vẽ icon vào ô `w × h` DIP, canh theo điểm ảnh; icon đã đúng cỡ thì chép nguyên từng điểm.
pub fn draw_pic(rt: &ID2D1RenderTarget, pic: &Pic, x: f32, y: f32, w: f32, h: f32, opacity: f32) {
    let b = &pic.0;
    if b.w == 0 || b.h == 0 || b.px.len() < (b.w * b.h * 4) as usize {
        return;
    }
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    let (mut dpi, mut dpi_y) = (96.0f32, 96.0f32);
    // SAFETY: Hai con trỏ trỏ tới biến cục bộ hợp lệ.
    unsafe { rt.GetDpi(&mut dpi, &mut dpi_y) };
    let s = dpi / 96.0;
    let snap = |v: f32| (v * s).round() / s;
    let (x, y, w, h) = (snap(x), snap(y), snap(w), snap(h));
    let mut at = Matrix3x2::identity();
    // SAFETY: Như trên.
    unsafe { rt.GetTransform(&mut at) };
    // Đang phóng hay trượt giữa hai điểm ảnh thì phải nội suy, nếu không hình bị răng cưa và giật.
    let whole = |v: f32| (v * s - (v * s).round()).abs() < 0.02;
    let still = at.m11 == 1.0 && at.m12 == 0.0 && whole(at.m31) && whole(at.m32);
    let exact = still && (w * s).round() as u32 == b.w && (h * s).round() as u32 == b.h;
    let mode = if exact { D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR } else { D2D1_BITMAP_INTERPOLATION_MODE_LINEAR };
    // SAFETY: `b.px` chứa đúng dữ liệu PBGRA32 trong suốt lời gọi `CreateBitmap` và `DrawBitmap`.
    unsafe {
        if let Ok(bmp) = rt.CreateBitmap(
            D2D_SIZE_U { width: b.w, height: b.h },
            Some(b.px.as_ptr().cast()),
            b.w * 4,
            &props,
        ) {
            rt.DrawBitmap(
                &bmp,
                Some(&D2D_RECT_F {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + h,
                }),
                opacity.clamp(0.0, 1.0),
                mode,
                None,
            );
        }
    }
}
