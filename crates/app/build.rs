//! Nhúng manifest và thông tin phiên bản vào file chạy.

use std::path::Path;

const NAME: &str = "SmallTaskbar";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=taskbar-ui.manifest");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}/taskbar-ui.manifest",
        env!("CARGO_MANIFEST_DIR")
    );
    let res = Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("version.res");
    std::fs::write(&res, version_res()).expect("ghi version.res");
    println!("cargo:rustc-link-arg-bins={}", res.display());
}

fn pad(out: &mut Vec<u8>) {
    out.resize(out.len().next_multiple_of(4), 0);
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// Một nút của `VS_VERSIONINFO`: tổng độ dài, độ dài giá trị, kiểu, tên, giá trị rồi các nút con, mỗi phần chẵn 4 byte.
fn node(key: &str, text: bool, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    // Giá trị chữ đếm theo ký tự, giá trị nhị phân đếm theo byte.
    let value_len = if text { value.len() / 2 } else { value.len() };
    let mut out = vec![0, 0];
    out.extend((value_len as u16).to_le_bytes());
    out.extend(u16::from(text).to_le_bytes());
    out.extend(wide(key));
    pad(&mut out);
    out.extend(value);
    for child in children {
        pad(&mut out);
        out.extend(child);
    }
    let len = out.len() as u16;
    out[..2].copy_from_slice(&len.to_le_bytes());
    out
}

/// Tên mà Windows hiện trong Task Manager và mục Khởi động của Cài đặt. Viết thẳng định dạng `.res` để máy build
/// không cần `rc.exe`.
fn version_res() -> Vec<u8> {
    let version = env!("CARGO_PKG_VERSION");
    let mut parts = version.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    let mut next = || parts.next().unwrap_or(0);
    let (high, low) = (next() << 16 | next(), next() << 16);
    // Chữ ký, phiên bản cấu trúc, phiên bản file và sản phẩm, cờ, hệ điều hành (NT), loại (ứng dụng).
    let fixed: Vec<u8> = [0xFEEF_04BD, 0x1_0000, high, low, high, low, 0x3F, 0, 0x4_0004, 1, 0, 0, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let file = format!("{NAME}.exe");
    let strings = [
        ("FileDescription", NAME),
        ("FileVersion", version),
        ("InternalName", NAME),
        ("OriginalFilename", &file),
        ("ProductName", NAME),
        ("ProductVersion", version),
    ]
    .map(|(key, value)| node(key, true, &wide(value), &[]));
    // 0409 04B0: tiếng Anh (Mỹ), Unicode.
    let table = node("040904B0", true, &[], &strings);
    let translation = node("Translation", false, &[0x09, 0x04, 0xB0, 0x04], &[]);
    let info = node(
        "VS_VERSION_INFO",
        false,
        &fixed,
        &[node("StringFileInfo", true, &[], &[table]), node("VarFileInfo", true, &[], &[translation])],
    );
    let mut out = entry(0, 0, &[]);
    out.extend(entry(16, 1, &info));
    out
}

/// Một tài nguyên trong file `.res`; file luôn mở đầu bằng một tài nguyên rỗng.
fn entry(kind: u16, id: u16, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for number in [kind, id] {
        out.extend([0xFF, 0xFF]);
        out.extend(number.to_le_bytes());
    }
    // Phiên bản dữ liệu, cờ bộ nhớ và ngôn ngữ, phiên bản, đặc điểm.
    out.extend([0; 4]);
    out.extend(if kind == 0 { [0; 4] } else { [0x30, 0, 0x09, 0x04] });
    out.extend([0; 8]);
    out.extend(data);
    pad(&mut out);
    out
}
