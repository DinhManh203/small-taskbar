//! Đọc hình nền màn hình chính (`IDesktopWallpaper`) và trích tông màu qua WIC.

use taskbar_core::color::{WallpaperTint, tint_from_bgra};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::{DesktopWallpaper, IDesktopWallpaper};

pub fn primary_wallpaper_tint() -> Option<WallpaperTint> {
    let path = primary_wallpaper_path()?;
    decode_tint(&path)
}

fn primary_wallpaper_path() -> Option<String> {
    // SAFETY: Truy vấn đường dẫn hình nền màn hình đầu tiên qua `IDesktopWallpaper`.
    unsafe {
        let wp: IDesktopWallpaper = CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL).ok()?;
        let id = wp.GetMonitorDevicePathAt(0).ok()?;
        let path_pw = wp.GetWallpaper(id).ok()?;
        let s = path_pw.to_string().ok();
        CoTaskMemFree(Some(id.0.cast()));
        CoTaskMemFree(Some(path_pw.0.cast()));
        s.filter(|p| !p.is_empty())
    }
}

fn decode_tint(path: &str) -> Option<WallpaperTint> {
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: Giải mã ảnh nền bằng WIC, thu nhỏ tối đa 64×36 để tốn ít RAM nhất có thể.
    unsafe {
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let decoder = wic
            .CreateDecoderFromFilename(
                windows::core::PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnLoad,
            )
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let scaler = wic.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(&frame, 64, 36, WICBitmapInterpolationModeFant)
            .ok()?;
        let conv = wic.CreateFormatConverter().ok()?;
        conv.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .ok()?;
        let mut px = vec![0u8; 64 * 36 * 4];
        conv.CopyPixels(std::ptr::null(), 64 * 4, &mut px).ok()?;
        tint_from_bgra(64, 36, &px)
    }
}
