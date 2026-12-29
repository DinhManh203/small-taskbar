# TaskbarUI (v0.2.0 — Hoàn chỉnh Mốc 1 → 6)

Taskbar tùy biến cho Windows 11 xây dựng theo đúng hướng công nghệ của **Pilune**: thuần Rust, vẽ bằng **Direct2D + DirectWrite** (trên thiết bị D3D11 WARP giới hạn bộ nhớ đệm 1 MiB), hiệu ứng kính mờ và lò xo trên **`Windows.UI.Composition`**.

## Giao diện & Tính năng

- **Phong cách**: thanh nổi **bo góc `4 px`**, **không viền** (`show_border = false`), nền **Translucent** (`HostBackdropBrush` + Direct2D Gaussian Blur GPU) với lớp phủ tối giữ độ tương phản chữ trắng.
  - Tự động rơi về nền đặc mờ khi chạy game/video toàn màn hình, RDP, Battery Saver, Windows < build 22000 hoặc khi tắt *Transparency effects*.
- **Vùng làm việc (AppBar)**: chừa chỗ bằng `SHAppBarMessage` (`ABM_NEW`/`QUERYPOS`/`SETPOS`/`REMOVE`), tự xử lý `ABN_POSCHANGED`, `ABN_FULLSCREENAPP`, đổi DPI/độ phân giải và `TaskbarCreated` khi Explorer khởi động lại.
- **Ứng dụng đang mở & Icon thật**: theo dõi theo sự kiện (`SetWinEventHook`, không polling), lọc `DWMWA_CLOAKED`, trích icon thật (`WM_GETICON` → `GCLP_HICON` → image list hệ thống), hỗ trợ icon ARGB lẫn mask cũ và icon đơn sắc. Icon được thu một lần bằng Lanczos về đúng 24 px (nhân DPI) và vẽ khớp điểm ảnh.
  - Thanh chỉ hiện icon (`app_labels = true` để kèm tên). Cửa sổ cùng ứng dụng gom vào một nút có số đếm (`group_windows`), không đủ chỗ thì gom vào nút `+N`.
  - Mọi chuyển động bám tần số quét của màn hình (60, 120, 144 Hz...): nền hover, đổi chỗ icon, cuộn, mở và đóng các bảng. Không có gì chuyển động thì không vẽ; Windows tắt "Hiệu ứng hoạt ảnh" thì mọi thứ vào chỗ ngay.
  - Icon ứng dụng chạy nền (khay hệ thống) ở góc phải: icon ghim trong Cài đặt Windows hiện thẳng trên thanh, còn lại nằm trong bảng lưới sau mũi tên `^`. Bấm trái, phải, giữa đều chuyển cho ứng dụng. Mọi gói tin vẫn được chuyển tiếp về Explorer nên thoát thanh thì khay gốc không mất icon. Tắt bằng `show_tray = false`.
  - Thứ tự cố định, không nhảy khi đổi focus. **Kéo thả icon để sắp xếp**; thứ tự lưu ở `%APPDATA%\TaskbarUI\dock-order.txt`.
  - Vạch chỉ báo ứng dụng đang focus trượt bằng **lò xo GPU (`CreateSpringVector2/3Animation`)**.
  - Click để chuyển/thu nhỏ/khôi phục, chuột giữa để đóng cửa sổ, chuột phải mở menu ứng dụng (`Khôi phục/Thu nhỏ`, `Phóng to`, `Mở cửa sổ mới`, `Đóng`), rê chuột 420 ms hiện tooltip đầy đủ tiêu đề.
- **Nút Start & Start Menu riêng**: nút Start đứng đầu cụm giữa, menu mở ở giữa màn hình bằng nút này hoặc phím **Windows** (không làm hiện taskbar gốc). Bố cục Windows 11 thu gọn: ô tìm kiếm tiếng Việt không dấu, lưới 6 cột, phím mũi tên + Enter + Esc, chân menu có Cài đặt và nút Nguồn (Khoá / Ngủ / Tắt máy / Khởi động lại).
  - Chỉ hiện ứng dụng có sẵn của Windows; `start_all_apps = true` để hiện mọi ứng dụng trên máy. Tắt hẳn menu này bằng `custom_start_menu = false`.
- **Hiện desktop**: dải ở mép phải thanh (`Win+D`).
- **Góc trái**: chip CPU / RAM (bấm mở Task Manager).
- **Khu vực trạng thái**: Mạng, Âm lượng, Pin là một nút, bấm mở **bảng điều khiển nhanh** kiểu Windows 11 (Wi-Fi, Bluetooth, chế độ máy bay, trợ năng, nguồn và pin, phụ đề trực tiếp, thanh độ sáng và âm lượng). Lăn chuột chỉnh âm lượng `±2%`, bấm giữa vào loa để tắt/mở tiếng. Đồng hồ hai dòng, bấm mở lịch.
- **Menu chuột phải & cấu hình nóng**: đổi mép `Trên`/`Dưới`, chuyển nền `Translucent` / `Solid` / `Wallpaper`, bật/tắt viền mảnh, giây đồng hồ, ẩn/hiện taskbar Windows, mở/tải lại `%APPDATA%\TaskbarUI\config.toml`.
- **Màu nhấn theo hình nền**: đọc hình nền qua `IDesktopWallpaper`, thu nhỏ `64×36` bằng WIC, gom 18 bin hue và kẹp độ tương phản WCAG 2.1.
- **Phím tắt `Win+1..9`**: chỉ kích hoạt khi taskbar Windows đang ẩn (cấu hình qua `enable_hotkeys`).
- **Ẩn taskbar Windows an toàn**:
  - Lưu trạng thái gốc (`autohide` + `work_areas`) vào `%LOCALAPPDATA%\TaskbarUI\guard.state` **trước khi** ẩn `Shell_TrayWnd`.
  - Khởi chạy tiến trình canh chừng `taskbar-app.exe --guard <pid>`: nếu tiến trình chính bị crash hoặc kill, taskbar Windows tự hiện lại ngay.
  - Khôi phục thủ công bất cứ lúc nào bằng:
    ```powershell
    .\target\release\taskbar-app.exe --restore
    ```

## Cấu trúc workspace

```text
TaskbarUI/
├── Cargo.toml                  # Khai chung features của `windows` = 0.101.0 tại 1 chỗ
└── crates/
    ├── core/                   # State, config TOML tự viết, Translucent/WCAG, layout, clock (0 dependency ngoài)
    ├── platform/               # AppBar, apps, icons, status, wallpaper, hotkeys, taskbar guard
    ├── ui/                     # Glass blur COM interop, spring, WARP/Direct2D, DirectWrite, popup/tooltip, bar
    └── app/                    # main.rs (--guard / --restore), build.rs, manifest SegmentHeap
```

## Build & Chạy

```powershell
cd c:\Users\manhd\Desktop\TaskbarUI
cargo test --workspace
cargo build --release
.\target\release\taskbar-app.exe
```

Hoặc chạy bản debug có console:
```powershell
cargo run
```

File cấu hình nằm tại `%APPDATA%\TaskbarUI\config.toml` (tự tạo ở lần chạy đầu).
*(Lưu ý: vài ứng dụng như NVIDIA, Riot Vanguard hay Brother không đăng ký lại icon khi được yêu cầu, nên icon của chúng chỉ hiện nếu ứng dụng khởi động sau thanh.)*
