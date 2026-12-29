//! Trích icon thật của ứng dụng (`HICON` → `Pic` BGRA nhân sẵn alpha) và bộ nhớ đệm gọn.

use std::collections::HashMap;
use std::mem::size_of;
use std::sync::Arc;

use taskbar_core::data::{IconBitmap, Pic};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GCLP_HICON, GCLP_HICONSM, GetClassLongPtrW, GetIconInfo, HICON, ICON_BIG,
    ICON_SMALL, ICON_SMALL2, ICONINFO, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_GETICON,
};
use windows::core::PCWSTR;

struct OwnedBitmap(HBITMAP);
impl Drop for OwnedBitmap {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: `HBITMAP` thuộc quyền sở hữu của `OwnedBitmap`.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0.0));
            }
        }
    }
}

struct OwnedDc(HDC);
impl Drop for OwnedDc {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: Memory DC tạo bởi `CreateCompatibleDC`.
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

struct OwnedIcon(HICON);
impl Drop for OwnedIcon {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: `HICON` do `SHGetFileInfoW` cấp riêng.
            unsafe {
                let _ = DestroyIcon(self.0);
            }
        }
    }
}

#[derive(Default)]
pub struct IconCache {
    by_exe: HashMap<String, Option<Pic>>,
    by_hwnd: HashMap<isize, Pic>,
}

impl IconCache {
    pub fn get(&mut self, hwnd: HWND, exe_path: &str) -> Option<Pic> {
        let key = hwnd.0 as isize;
        if let Some(pic) = self.by_hwnd.get(&key) {
            return Some(pic.clone());
        }
        if let Some(pic) = window_hicon(hwnd).and_then(|h| hicon_to_pic(h, 24)) {
            if self.by_hwnd.len() >= 96 {
                self.by_hwnd.clear();
            }
            self.by_hwnd.insert(key, pic.clone());
            return Some(pic);
        }
        let exe_key = exe_path.to_ascii_lowercase();
        if exe_key.is_empty() {
            return None;
        }
        if let Some(cached) = self.by_exe.get(&exe_key) {
            return cached.clone();
        }
        let pic = exe_icon(exe_path).and_then(|h| hicon_to_pic(h.0, 24));
        if self.by_exe.len() >= 128 {
            self.by_exe.clear();
        }
        self.by_exe.insert(exe_key, pic.clone());
        pic
    }

    pub fn prune(&mut self, live_hwnds: &[isize]) {
        self.by_hwnd.retain(|k, _| live_hwnds.contains(k));
    }
}

fn window_hicon(hwnd: HWND) -> Option<HICON> {
    for kind in [ICON_BIG, ICON_SMALL2, ICON_SMALL] {
        let mut res = 0usize;
        // SAFETY: Chờ tối đa 40 ms để app treo không làm khựng thanh taskbar.
        let ok = unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_GETICON,
                WPARAM(kind as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                40,
                Some(&mut res),
            )
        };
        if ok.0 != 0 && res != 0 {
            return Some(HICON(res as *mut _));
        }
    }
    for idx in [GCLP_HICON, GCLP_HICONSM] {
        // SAFETY: Đọc handle icon lớp cửa sổ từ HWND hợp lệ.
        let raw = unsafe { GetClassLongPtrW(hwnd, idx) };
        if raw != 0 {
            return Some(HICON(raw as *mut _));
        }
    }
    None
}

/// Trích icon từ đường dẫn file/shortcut (`.exe`, `.lnk`, ...), trả về `Pic` BGRA cỡ `target_px`.
pub fn path_icon_pic(path: &str, target_px: u32) -> Option<Pic> {
    exe_icon(path).and_then(|h| hicon_to_pic(h.0, target_px))
}

fn exe_icon(path: &str) -> Option<OwnedIcon> {
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let mut info = SHFILEINFOW::default();
    // SAFETY: Truy vấn icon file exe; `hIcon` trả về cần giải phóng bằng `DestroyIcon`.
    let res = unsafe {
        SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            Default::default(),
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if res != 0 && !info.hIcon.0.is_null() {
        Some(OwnedIcon(info.hIcon))
    } else {
        None
    }
}

fn read_dib_bgra(dc: HDC, bmp: HBITMAP, w: u32, h: u32) -> Option<Vec<u8>> {
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut buf = vec![0u8; (w * h * 4) as usize];
    // SAFETY: `buf` đủ `w * h * 4` byte; `dc` và `bmp` hợp lệ.
    let rows = unsafe {
        GetDIBits(
            dc,
            bmp,
            0,
            h,
            Some(buf.as_mut_ptr().cast()),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    (rows > 0).then_some(buf)
}

fn hicon_to_pic(hicon: HICON, target_px: u32) -> Option<Pic> {
    let mut info = ICONINFO::default();
    // SAFETY: `GetIconInfo` cấp phát `hbmMask` và `hbmColor`, bọc `OwnedBitmap` để luôn giải phóng.
    if unsafe { GetIconInfo(hicon, &mut info) }.is_err() {
        return None;
    }
    let color_bmp = OwnedBitmap(info.hbmColor);
    let mask_bmp = OwnedBitmap(info.hbmMask);

    // SAFETY: Tạo memory DC tạm để đọc pixel.
    let dc = unsafe { CreateCompatibleDC(None) };
    if dc.0.is_null() {
        return None;
    }
    let dc = OwnedDc(dc);

    let (w, h, mut px) = if !color_bmp.0.0.is_null() {
        let mut bm = BITMAP::default();
        // SAFETY: `color_bmp` hợp lệ.
        if unsafe { GetObjectW(color_bmp.0.into(), size_of::<BITMAP>() as i32, Some((&raw mut bm).cast())) } == 0 {
            return None;
        }
        let (w, h) = (bm.bmWidth.unsigned_abs(), bm.bmHeight.unsigned_abs());
        if w == 0 || h == 0 || w > 512 || h > 512 {
            return None;
        }
        let mut px = read_dib_bgra(dc.0, color_bmp.0, w, h)?;
        let has_alpha = px.as_chunks::<4>().0.iter().any(|c| c[3] != 0);
        if !has_alpha && !mask_bmp.0.0.is_null() {
            if let Some(mask) = read_dib_bgra(dc.0, mask_bmp.0, w, h) {
                for (p, m) in px.as_chunks_mut::<4>().0.iter_mut().zip(mask.as_chunks::<4>().0) {
                    // Trong mask: đen (0) là đặc, trắng (>0) là trong suốt.
                    p[3] = if m[0] == 0 { 255 } else { 0 };
                    if p[3] == 0 {
                        p[0] = 0;
                        p[1] = 0;
                        p[2] = 0;
                    }
                }
            } else {
                for p in px.as_chunks_mut::<4>().0 {
                    p[3] = 255;
                }
            }
        } else {
            // Nhân sẵn alpha cho Direct2D `PREMULTIPLIED`.
            for p in px.as_chunks_mut::<4>().0 {
                let a = u16::from(p[3]);
                p[0] = ((u16::from(p[0]) * a + 127) / 255) as u8;
                p[1] = ((u16::from(p[1]) * a + 127) / 255) as u8;
                p[2] = ((u16::from(p[2]) * a + 127) / 255) as u8;
            }
        }
        (w, h, px)
    } else if !mask_bmp.0.0.is_null() {
        let mut bm = BITMAP::default();
        // SAFETY: `mask_bmp` hợp lệ (icon đơn sắc cao gấp đôi: AND trên, XOR dưới).
        if unsafe { GetObjectW(mask_bmp.0.into(), size_of::<BITMAP>() as i32, Some((&raw mut bm).cast())) } == 0 {
            return None;
        }
        let w = bm.bmWidth.unsigned_abs();
        let h = bm.bmHeight.unsigned_abs() / 2;
        if w == 0 || h == 0 || w > 512 || h > 512 {
            return None;
        }
        let raw = read_dib_bgra(dc.0, mask_bmp.0, w, h * 2)?;
        let half = (w * h * 4) as usize;
        let mut out = vec![0u8; half];
        for (i, out_p) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let and_v = raw[i * 4];
            let xor_v = raw[half + i * 4];
            if and_v == 0 {
                *out_p = [xor_v, xor_v, xor_v, 255];
            }
        }
        (w, h, out)
    } else {
        return None;
    };

    if w != target_px || h != target_px {
        px = downscale_area(w, h, &px, target_px, target_px);
    }
    Some(Pic(Arc::new(IconBitmap {
        w: target_px,
        h: target_px,
        px,
    })))
}

fn downscale_area(sw: u32, sh: u32, src: &[u8], dw: u32, dh: u32) -> Vec<u8> {
    let mut dst = vec![0u8; (dw * dh * 4) as usize];
    for y in 0..dh {
        let y0 = (y * sh / dh) as usize;
        let y1 = (((y + 1) * sh).div_ceil(dh) as usize).clamp(y0 + 1, sh as usize);
        for x in 0..dw {
            let x0 = (x * sw / dw) as usize;
            let x1 = (((x + 1) * sw).div_ceil(dw) as usize).clamp(x0 + 1, sw as usize);
            let mut sum = [0u32; 4];
            let mut count = 0u32;
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let i = (sy * sw as usize + sx) * 4;
                    for c in 0..4 {
                        sum[c] += u32::from(src[i + c]);
                    }
                    count += 1;
                }
            }
            let di = (y * dw + x) as usize * 4;
            for c in 0..4 {
                dst[di + c] = (sum[c] / count.max(1)) as u8;
            }
        }
    }
    dst
}
