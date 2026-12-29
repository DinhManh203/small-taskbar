//! Tên hiển thị và ảnh đại diện của tài khoản Windows đang đăng nhập.

use std::mem::size_of;
use std::sync::{Arc, Mutex};

use taskbar_core::data::{IconBitmap, Pic};
use taskbar_core::start::Account;
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, GENERIC_READ, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapDitherTypeNone,
    WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::NetworkManagement::NetManagement::{NetApiBufferFree, NetUserGetInfo, USER_INFO_10};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{HSTRING, PCWSTR, PWSTR};

const PICTURES: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\AccountPicture\Users";
/// Các cỡ Windows lưu sẵn, đủ cho ảnh nhỏ ở mọi tỉ lệ màn hình.
const SIZES: [u32; 4] = [48, 64, 96, 192];

/// Ảnh vừa đọc, theo đường dẫn và cỡ. Đổi ảnh tài khoản thì Windows đổi luôn đường dẫn.
static LAST: Mutex<Option<(String, u32, Pic)>> = Mutex::new(None);

/// Gọi ở luồng nền: có đọc file ảnh.
pub fn load(px: u32) -> Account {
    let login = login_name();
    Account { name: full_name(&login).unwrap_or(login), pic: picture(px) }
}

/// Tên đăng nhập, dùng tạm trong lúc chờ đọc tên hiển thị.
pub fn login_name() -> String {
    std::env::var("USERNAME").ok().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "User".to_string())
}

/// Tên hiển thị của tài khoản trên máy này; tài khoản miền không có thì dùng tên đăng nhập.
fn full_name(login: &str) -> Option<String> {
    let mut buf = std::ptr::null_mut::<u8>();
    // SAFETY: Mức 10 trả về một `USER_INFO_10` do hệ thống cấp, sao chép xong thì giải phóng.
    unsafe {
        let status = NetUserGetInfo(PCWSTR::null(), &HSTRING::from(login), 10, &mut buf);
        if status != 0 || buf.is_null() {
            return None;
        }
        let raw = (*buf.cast::<USER_INFO_10>()).usri10_full_name;
        let name = if raw.is_null() { None } else { raw.to_string().ok() };
        NetApiBufferFree(Some(buf.cast()));
        name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty())
    }
}

pub(crate) fn user_sid() -> Option<String> {
    // SAFETY: Token chỉ mở để đọc; bộ đệm `u64` đủ thẳng hàng cho `TOKEN_USER` và đủ lớn cho mọi SID.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut buf = [0u64; 16];
        let mut len = 0;
        let read = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            size_of_val(&buf) as u32,
            &mut len,
        );
        let _ = CloseHandle(token);
        read.ok()?;
        let mut text = PWSTR::null();
        ConvertSidToStringSidW((*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut text).ok()?;
        let sid = text.to_string().ok();
        LocalFree(Some(HLOCAL(text.0.cast())));
        sid
    }
}

fn picture_path(px: u32) -> Option<String> {
    let key = HSTRING::from(format!(r"{PICTURES}\{}", user_sid()?));
    // Cỡ nhỏ nhất không phải phóng to; thiếu thì lùi về các cỡ còn lại.
    let fit = SIZES.iter().filter(|s| **s >= px);
    let small = SIZES.iter().rev().filter(|s| **s < px);
    fit.chain(small).find_map(|size| {
        let mut path = [0u16; 512];
        let mut bytes = size_of_val(&path) as u32;
        // SAFETY: Bộ đệm và kích thước (byte) khớp nhau, sống suốt lời gọi.
        let read = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                &key,
                &HSTRING::from(format!("Image{size}")),
                RRF_RT_REG_SZ,
                None,
                Some(path.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        let path = String::from_utf16_lossy(&path[..(bytes as usize / size_of::<u16>()).saturating_sub(1).min(511)]);
        (read == ERROR_SUCCESS && std::path::Path::new(&path).is_file()).then_some(path)
    })
}

fn picture(px: u32) -> Option<Pic> {
    let path = picture_path(px)?;
    let mut last = LAST.lock().ok()?;
    if let Some((p, size, pic)) = last.as_ref()
        && *p == path
        && *size == px
    {
        return Some(pic.clone());
    }
    let mut data = decode(&path, px)?;
    cut_circle(&mut data, px);
    let pic = Pic(Arc::new(IconBitmap { w: px, h: px, px: data }));
    *last = Some((path, px, pic.clone()));
    Some(pic)
}

fn decode(path: &str, px: u32) -> Option<Vec<u8>> {
    // SAFETY: Chỉ gọi `CoUninitialize` khi chính hàm này khởi tạo thành công; mọi đối tượng COM nằm
    // trong `decode_wic` nên đã nhả trước đó.
    unsafe {
        let uninit = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let data = decode_wic(path, px);
        if uninit {
            CoUninitialize();
        }
        data
    }
}

fn decode_wic(path: &str, px: u32) -> Option<Vec<u8>> {
    // SAFETY: COM đã khởi tạo trên luồng này; bộ đệm đủ `px * px` điểm ảnh 4 byte.
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let decoder = wic
            .CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnLoad)
            .ok()?;
        let scaler = wic.CreateBitmapScaler().ok()?;
        scaler.Initialize(&decoder.GetFrame(0).ok()?, px, px, WICBitmapInterpolationModeFant).ok()?;
        let conv = wic.CreateFormatConverter().ok()?;
        let format = &GUID_WICPixelFormat32bppPBGRA;
        conv.Initialize(&scaler, format, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).ok()?;
        let mut data = vec![0u8; (px * px * 4) as usize];
        conv.CopyPixels(std::ptr::null(), px * 4, &mut data).ok()?;
        Some(data)
    }
}

/// Cắt ảnh vuông thành hình tròn, mép mịn. Alpha nhân sẵn nên nhân đều cả bốn kênh.
fn cut_circle(data: &mut [u8], px: u32) {
    let half = px as f32 * 0.5;
    for (i, dot) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (i as u32 % px, i as u32 / px);
        let away = (x as f32 + 0.5 - half).hypot(y as f32 + 0.5 - half);
        let cover = (half - away + 0.5).clamp(0.0, 1.0);
        for c in dot {
            *c = (f32::from(*c) * cover).round() as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circle_keeps_centre_and_clears_corners() {
        let mut data = vec![255u8; 32 * 32 * 4];
        cut_circle(&mut data, 32);
        let at = |x: usize, y: usize| data[(y * 32 + x) * 4 + 3];
        assert_eq!([at(0, 0), at(31, 0), at(0, 31), at(31, 31)], [0; 4]);
        assert_eq!([at(16, 16), at(16, 1), at(1, 16)], [255; 3]);
    }

    /// Chạy tay: `cargo test -p taskbar-platform reads_account -- --ignored --nocapture`.
    #[test]
    #[ignore = "đọc tài khoản thật của máy"]
    fn reads_account() {
        let account = load(42);
        println!("tên dài {} ký tự, khác tên đăng nhập: {}", account.name.chars().count(), account.name != login_name());
        let pic = account.pic.expect("có ảnh đại diện");
        assert_eq!((pic.0.w, pic.0.px.len()), (42, 42 * 42 * 4));
        assert_eq!(load(42).pic, Some(pic));
    }
}
