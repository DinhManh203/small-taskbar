//! Trích icon thật của ứng dụng (`HICON` → `Pic` BGRA nhân sẵn alpha) và bộ nhớ đệm gọn.

use std::collections::HashMap;
use std::mem::size_of;
use std::sync::Arc;
use std::time::{Duration, Instant};

use taskbar_core::data::{IconBitmap, Pic};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    SHFILEINFOW, SHGFI_PIDL, SHGFI_SYSICONINDEX, SHGetFileInfoW, SHGetImageList, SHIL_EXTRALARGE,
    SHParseDisplayName,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GCLP_HICON, GCLP_HICONSM, GetClassLongPtrW, GetIconInfo, HICON, ICON_BIG,
    ICON_SMALL, ICON_SMALL2, ICONINFO, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_GETICON,
};
use windows::core::HSTRING;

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
            // SAFETY: `HICON` do `IImageList::GetIcon` cấp riêng.
            unsafe {
                let _ = DestroyIcon(self.0);
            }
        }
    }
}

/// Icon tạm được hỏi lại trong khoảng này, tính từ lúc thấy cửa sổ.
const SETTLE: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct IconCache {
    /// Cỡ icon (điểm ảnh) đang lưu; đổi DPI thì phải trích lại.
    px: u32,
    by_exe: HashMap<String, Option<Pic>>,
    /// Icon của cửa sổ. Có mốc thời gian là icon tạm, cửa sổ có thể đặt icon riêng muộn hơn một chút.
    by_hwnd: HashMap<isize, (Pic, Option<Instant>)>,
}

impl IconCache {
    pub fn set_size(&mut self, px: u32) {
        if self.px != px {
            self.px = px;
            self.by_exe.clear();
            self.by_hwnd.clear();
        }
    }

    pub fn get(&mut self, hwnd: HWND, exe_path: &str) -> Option<Pic> {
        let key = hwnd.0 as isize;
        let since = match self.by_hwnd.get(&key) {
            Some((pic, None)) => return Some(pic.clone()),
            Some((pic, Some(at))) if at.elapsed() > SETTLE => return Some(pic.clone()),
            Some((_, at)) => *at,
            None => Some(Instant::now()),
        };
        if let Some((h, own)) = window_hicon(hwnd)
            && let Some(pic) = hicon_to_pic(h, self.px)
        {
            if self.by_hwnd.len() >= 96 {
                self.by_hwnd.clear();
            }
            self.by_hwnd.insert(key, (pic.clone(), since.filter(|_| !own)));
            return Some(pic);
        }
        let exe_key = exe_path.to_ascii_lowercase();
        if exe_key.is_empty() {
            return None;
        }
        if let Some(cached) = self.by_exe.get(&exe_key) {
            return cached.clone();
        }
        let pic = exe_icon(exe_path).and_then(|h| hicon_to_pic(h.0, self.px));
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

/// Icon của cửa sổ, và có phải do chính cửa sổ đặt không (`false` là icon chung của lớp).
fn window_hicon(hwnd: HWND) -> Option<(HICON, bool)> {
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
            return Some((HICON(res as *mut _), true));
        }
    }
    for idx in [GCLP_HICON, GCLP_HICONSM] {
        // SAFETY: Đọc handle icon lớp cửa sổ từ HWND hợp lệ.
        let raw = unsafe { GetClassLongPtrW(hwnd, idx) };
        if raw != 0 {
            return Some((HICON(raw as *mut _), false));
        }
    }
    None
}

/// Trích icon từ đường dẫn file/shortcut hoặc tên `shell:AppsFolder\...` ở hai cỡ (điểm ảnh).
pub(crate) fn path_icon_pair(path: &str, (small, big): (u32, u32)) -> (Option<Pic>, Option<Pic>) {
    exe_icon(path).map_or((None, None), |h| (hicon_to_pic(h.0, small), hicon_to_pic(h.0, big)))
}

/// Icon 48 px của một mục Shell, lấy từ image list hệ thống nên không dính mũi tên shortcut.
fn exe_icon(path: &str) -> Option<OwnedIcon> {
    let name = HSTRING::from(path);
    // SAFETY: `pidl` do Shell cấp và luôn được giải phóng; `HICON` trả về là bản sao riêng của ta.
    unsafe {
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        SHParseDisplayName(&name, None, &mut pidl, 0, None).ok()?;
        let mut info = SHFILEINFOW::default();
        let found = SHGetFileInfoW(
            windows::core::PCWSTR(pidl.cast()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_PIDL | SHGFI_SYSICONINDEX,
        );
        CoTaskMemFree(Some(pidl.cast()));
        if found == 0 {
            return None;
        }
        let list: IImageList = SHGetImageList(SHIL_EXTRALARGE as i32).ok()?;
        list.GetIcon(info.iIcon, ILD_TRANSPARENT.0)
            .ok()
            .filter(|h| !h.0.is_null())
            .map(OwnedIcon)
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

pub(crate) fn hicon_to_pic(hicon: HICON, target_px: u32) -> Option<Pic> {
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
        px = resample(w, h, &px, target_px, target_px);
    }
    Some(Pic(Arc::new(IconBitmap {
        w: target_px,
        h: target_px,
        px,
    })))
}

/// Thu/phóng ảnh PBGRA bằng Lanczos-3: lọc riêng từng chiều nên giữ được cạnh sắc ở cỡ icon nhỏ.
fn resample(sw: u32, sh: u32, src: &[u8], dw: u32, dh: u32) -> Vec<u8> {
    let (sw, sh, dw, dh) = (sw as usize, sh as usize, dw as usize, dh as usize);
    let mut rows = vec![[0f32; 4]; dw * sh];
    for (x, (first, weights)) in lanczos_weights(sw, dw).iter().enumerate() {
        for y in 0..sh {
            let out = &mut rows[y * dw + x];
            for (k, w) in weights.iter().enumerate() {
                let at = (y * sw + first + k) * 4;
                for (o, &c) in out.iter_mut().zip(&src[at..at + 4]) {
                    *o += w * f32::from(c);
                }
            }
        }
    }
    let mut dst = Vec::with_capacity(dw * dh * 4);
    for (first, weights) in lanczos_weights(sh, dh) {
        for x in 0..dw {
            let mut sum = [0f32; 4];
            for (k, w) in weights.iter().enumerate() {
                for (o, c) in sum.iter_mut().zip(rows[(first + k) * dw + x]) {
                    *o += w * c;
                }
            }
            // Lanczos có thể vọt lố; màu nhân sẵn không được vượt alpha.
            let alpha = sum[3].round().clamp(0.0, 255.0);
            dst.extend(sum[..3].iter().map(|c| c.round().clamp(0.0, alpha) as u8));
            dst.push(alpha as u8);
        }
    }
    dst
}

/// Với mỗi điểm đích: điểm nguồn đầu tiên và các trọng số (tổng bằng 1).
fn lanczos_weights(src: usize, dst: usize) -> Vec<(usize, Vec<f32>)> {
    const LOBES: f32 = 3.0;
    let sinc = |x: f32| {
        let p = std::f32::consts::PI * x;
        if p.abs() < 1e-4 { 1.0 } else { p.sin() / p }
    };
    let ratio = src as f32 / dst as f32;
    let stretch = ratio.max(1.0);
    (0..dst)
        .map(|i| {
            let center = (i as f32 + 0.5) * ratio - 0.5;
            let first = (center - LOBES * stretch).ceil().max(0.0) as usize;
            let last = ((center + LOBES * stretch).floor() as usize).min(src - 1);
            let mut weights: Vec<f32> = (first..=last)
                .map(|s| {
                    let t = (s as f32 - center) / stretch;
                    if t.abs() < LOBES { sinc(t) * sinc(t / LOBES) } else { 0.0 }
                })
                .collect();
            let total: f32 = weights.iter().sum();
            weights.iter_mut().for_each(|w| *w /= total);
            (first, weights)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_keeps_flat_color_and_valid_premultiplied_pixels() {
        let flat = [40u8, 80, 120, 200].repeat(32 * 32);
        assert_eq!(resample(32, 32, &flat, 24, 24), [40u8, 80, 120, 200].repeat(24 * 24));

        // Nửa trái đặc, nửa phải trong suốt: cạnh chỉ nhoè quanh ranh giới.
        let edge: Vec<u8> = (0..48 * 48).flat_map(|i| if i % 48 < 24 { [255u8; 4] } else { [0; 4] }).collect();
        let out = resample(48, 48, &edge, 24, 24);
        assert!(out.as_chunks::<4>().0.iter().all(|p| p[..3].iter().all(|&c| c <= p[3])));
        assert_eq!((out[4 * 4 + 3], out[19 * 4 + 3]), (255, 0));
    }
}
