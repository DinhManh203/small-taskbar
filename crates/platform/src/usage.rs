//! Mức hay dùng của từng ứng dụng, đọc từ `UserAssist` mà Windows tự ghi (chỉ đọc, không gửi đi đâu).

use std::collections::HashMap;

use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegEnumValueW, RegOpenKeyExW,
};
use windows::core::{PCWSTR, PWSTR, w};

const KEY: PCWSTR = w!(
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\UserAssist\{CEBFF5CD-ACE2-4F4F-9178-9926F41749EA}\Count"
);

/// Tên trong registry được ghi bằng ROT13.
fn rot13(c: char) -> char {
    let turn = |base: u8| char::from((c as u8 - base + 13) % 26 + base);
    match c {
        'a'..='z' => turn(b'a'),
        'A'..='Z' => turn(b'A'),
        _ => c,
    }
}

/// Số lần mở (byte 4) nặng hơn số lần chuyển tới cửa sổ (byte 8).
fn score(data: &[u8]) -> u32 {
    let at = |i: usize| data.get(i..i + 4).and_then(|b| b.try_into().ok()).map_or(0, u32::from_le_bytes);
    at(4).saturating_mul(4).saturating_add(at(8))
}

/// Điểm theo mã ứng dụng hoặc đường dẫn file chạy, viết thường.
pub fn load() -> HashMap<String, u32> {
    let mut out = HashMap::new();
    let mut key = HKEY::default();
    // SAFETY: `key` nhận handle và được đóng ở cuối hàm.
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, KEY, None, KEY_READ, &mut key) } != ERROR_SUCCESS {
        return out;
    }
    for index in 0.. {
        let mut name = [0u16; 1024];
        let mut data = [0u8; 256];
        let (mut name_len, mut data_len) = (name.len() as u32, data.len() as u32);
        // SAFETY: Hai bộ đệm khớp độ dài khai báo và sống suốt lời gọi.
        let code = unsafe {
            RegEnumValueW(
                key,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &mut name_len,
                None,
                None,
                Some(data.as_mut_ptr()),
                Some(&mut data_len),
            )
        };
        // Mục tổng kết phiên dài hơn bộ đệm: bỏ qua, các mục sau vẫn đọc được.
        if code == ERROR_MORE_DATA {
            continue;
        }
        if code != ERROR_SUCCESS {
            break;
        }
        let name: String = String::from_utf16_lossy(&name[..name_len as usize]).chars().map(rot13).collect();
        let points = score(&data[..data_len as usize]);
        if points > 0 {
            out.insert(name.to_lowercase(), points);
        }
    }
    // SAFETY: Đóng đúng handle vừa mở.
    unsafe {
        let _ = RegCloseKey(key);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_names_and_scores() {
        assert_eq!("Puebzr 1".chars().map(rot13).collect::<String>(), "Chrome 1");
        let mut data = [0u8; 72];
        data[4] = 2;
        data[8] = 5;
        assert_eq!(score(&data), 13);
        assert_eq!(score(&data[..6]), 0);
    }
}
