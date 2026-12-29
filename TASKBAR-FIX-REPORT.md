# Khôi phục chức năng taskbar gốc của Windows

Ngày 29/12/2026, Windows 11 Pro 10.0.26300, một màn hình chính 1920×1080 và một màn hình phụ.

**Trạng thái: đã sửa code, chưa thử xong trên máy thật.** Những mục ghi "chưa thử" ở phần Kết quả chưa được tính là hoàn thành.

## Nguyên nhân

TaskbarUI ẩn cửa sổ taskbar của Explorer (`Shell_TrayWnd`) để thay bằng thanh riêng. Đo trước khi sửa cho thấy các bảng gốc (Start, Tìm kiếm, Task View, Trung tâm thông báo, Quick Settings, menu Win+X, thông báo nổi) vẫn chạy và nằm trên thanh mới. Cái bị mất là đường vào và một số tương tác.

| Lỗi | Loại | Nguyên nhân |
|---|---|---|
| Không có nút Tìm kiếm, Task View, Thông báo; chuột phải vào Start không ra menu Win+X | Tích hợp Shell | Các nút này nằm trên taskbar bị ẩn, thanh mới không có nút thay thế |
| Phím Windows không mở Start gốc | Chặn đầu vào | Hook bàn phím nuốt phím Windows để mở Start riêng |
| Gõ phím không có tác dụng sau Win+X, Win+B, Win+T | Tích hợp Shell | Windows trả focus cho taskbar đang ẩn |
| Ô nhập của Tìm kiếm gốc đè lên icon trên dock | Chồng lớp | Windows vẽ ô này đúng chỗ taskbar cũ |
| Bấm nút Tìm kiếm không mở gì | Chặn đầu vào, Tích hợp Shell | Windows chặn chương trình quyền thường khi cửa sổ quyền quản trị giữ focus; lệnh `ms-search:` cũng có lúc không mở được |
| Task View và Alt+Tab bị coi là ứng dụng toàn màn hình | Chồng lớp | Cửa sổ của chúng phủ kín màn hình. Lỗi này tìm ra khi đọc code, chưa đo trước khi sửa |

## Cách sửa

- **Nút mới:** Tìm kiếm cạnh Start, chuông thông báo cạnh đồng hồ. Chuông mở bảng thông báo riêng của thanh (gom theo ứng dụng, xoá từng cái, từng ứng dụng hoặc tất cả) và hiện số chưa xem; đồng hồ mở lịch, có nút đổi tháng. Windows không cho đọc thông báo thì chuông mở bảng gốc. Nút Task View đã làm rồi bỏ theo yêu cầu; mở bằng Win+Tab.
- **Phím Windows** và nút Start đều mở Start gọn của TaskbarUI. Ô tài khoản ở chân Start hiện tên và ảnh Windows, nhấn vào có Cài đặt tài khoản, Khoá, Đăng xuất.
- **Chuột phải:** Start mở menu Win+X. Mạng, âm lượng, pin có Quick Settings gốc và các trang cài đặt. Đồng hồ và chuông có Trung tâm thông báo của Windows, ngày giờ, cài đặt thông báo.
- **Focus:** khi taskbar ẩn giữ focus mà không mở menu nào, thanh trả focus cho cửa sổ dùng trước đó.
- **Nút Tìm kiếm và phím Win+S** mở bảng của TaskbarUI. Bảng tự tìm ứng dụng (kể cả bản không cài đặt và lối tắt trên Desktop), cài đặt Windows, tệp và thư mục (tên và nội dung, đọc từ kho chỉ mục của Windows), và có dòng tìm trên web. Không còn chuyển sang bảng tìm kiếm gốc.
- **Tìm kiếm gốc** (chỉ khi người dùng tự mở và đã tắt phím tắt của thanh): dock mở khoảng trống đúng bằng ô gõ, nằm giữa Start và các ứng dụng như taskbar thật.
- **Ứng dụng quyền quản trị đang ở trước:** thanh nhận focus thay rồi mới mở bảng, bảng đóng thì trả focus lại.
- **Chuyển mép:** Explorer vẫn chừa chỗ ở mép cũ, nên thanh đè lên cửa sổ. Khi đổi mép, thanh gỡ đăng ký AppBar rồi đăng ký lại.
- **Góc bo bị răng cưa:** vùng cắt của Windows không khử răng cưa. Góc giờ do lớp vẽ tự bo, vùng cắt chỉ còn là hình chữ nhật quanh từng cụm.
- **Task View, Alt+Tab** không còn bị tính là toàn màn hình.

Lệnh mở bảng gốc dùng `ms-actioncenter:` và `SC_TASKLIST`. Menu Win+X dùng phím tắt Win+X. Không ghi thêm Registry, không thay hay xoá thành phần Shell.

Công tắc mới trong menu chuột phải của thanh: "Nút Tìm kiếm, Thông báo".

### Thêm theo yêu cầu: pin thiết bị BatteryHub

Mỗi thiết bị BatteryHub đo được có một thẻ cạnh CPU và RAM. Thanh chỉ đọc file `%LOCALAPPDATA%\WirelessBattery\status.json` do BatteryHub ghi. Thiết bị đã có thẻ thì icon của nó không hiện lại trong khay. BatteryHub đóng thì thẻ tự ẩn.

### Rà soát toàn dự án (29/12/2026)

- Mỗi lần mở Start, thanh quét lại khoảng 200 ứng dụng, tốn chừng 0,6 giây xử lý, nên nhấn phím Windows liên tục làm CPU tăng. Nay dùng lại danh sách trong 15 giây.
- Tắt máy khi thanh đang chạy để lại taskbar gốc ở chế độ tự ẩn; thoát thanh làm mất lựa chọn tự ẩn của người dùng.
- Alt+F4 trên Start, bảng nhanh hoặc menu làm chúng không mở lại được.
- File cấu hình không đọc được bị ghi đè bằng mặc định; bấm menu ghi đè lên phần vừa sửa trong file.
- Explorer khởi động lại hoặc ứng dụng treo có thể làm thanh tắt hoặc đứng.
- Thanh đè lên cửa sổ toàn màn hình khi focus ở màn hình khác.
- Các lỗi nhỏ hơn ở biểu tượng pin và mạng, icon ứng dụng, tìm tệp, Wi-Fi, kéo nút, nhóm chia màn hình, menu dài, âm lượng, giây trên đồng hồ, Win+số.

## File đã sửa

| File | Nội dung |
|---|---|
| `crates/platform/src/shell_ui.rs` (mới) | Mở và nhận biết các bảng gốc |
| `crates/platform/src/taskbar.rs`, `apps.rs`, `hotkeys.rs` | Trả focus, nhận biết toàn màn hình, phím Windows |
| `crates/platform/src/batteryhub.rs`, `crates/core/src/gadgets.rs` (mới) | Đọc pin từ BatteryHub |
| `crates/core/src/layout.rs`, `state.rs`, `config.rs`, `data.rs` | Vị trí nút, menu, cấu hình |
| `crates/ui/src/bar.rs`, `glyph.rs`, `text.rs` | Vẽ nút và thẻ |
| `crates/app/src/main.rs` | Nối thao tác bấm với chức năng |
| `crates/platform/src/pages/access.rs` | Dùng chung hàm tìm tiến trình |

## Kết quả kiểm thử

| Kiểm tra | Kết quả |
|---|---|
| Clippy toàn dự án | 0 cảnh báo |
| Test tự động | 50 đạt; 9 test cần máy thật không nằm trong lượt chạy này |
| Đọc BatteryHub thật | Đạt, đúng cả hai thiết bị |
| Thanh mới, thẻ pin, bảng icon ẩn | Đạt, xem bằng ảnh chụp |
| Đóng và mở lại thanh | Đạt |
| Explorer tự hiện lại taskbar (giả lập 3 lần) | Đạt, ẩn lại sau 2–3 ms, không mất focus |
| Giả lập thông điệp Explorer khởi động lại | Đạt, thanh chạy tiếp và taskbar gốc vẫn ẩn |
| CPU khi máy đang dùng | 0,59% một nhân |
| Nút Tìm kiếm khi game quyền quản trị ở trước, bản trước khi sửa | Lỗi: bấm giả lập không mở gì |
| Mở tìm kiếm gốc bằng Win+S từ nút, game quyền quản trị ở trước | Đạt, người dùng bấm thật |
| Bảng tìm kiếm của TaskbarUI: mở, gõ, không có kết quả, đổi qua lại với Start, đóng | Đạt, xem bằng ảnh chụp |
| Phím Win+S thật khi Claude ở trước (5 lần) | Đạt, bảng tìm kiếm gốc không hiện lần nào |
| Bảng tìm kiếm gốc tự bật lên khi ứng dụng thường ở trước (giả lập, 4 lần) | Đạt, bảng của thanh thế chỗ sau khoảng 0,3 giây, Esc trả focus về cửa sổ cũ |
| Start gốc tự bật lên khi ứng dụng thường ở trước (giả lập, 2 lần) | Đạt, Start của thanh thế chỗ sau khoảng 0,4 giây |
| Phím Windows, Win+S bấm thật trong game quyền quản trị | **Chưa thử** với bản này |
| Phím Windows bấm thật ở ứng dụng thường | **Chưa thử** với bản này |
| Tìm trong bảng: UniKey, báo cáo, màn hình, hợp đồng, từ không có thật; Enter mở trang Cài đặt | Đạt, chữ gõ giả lập, xem bằng ảnh chụp; bảng tìm kiếm gốc không hiện |
| Bấm chuông, menu chuột phải của Start, âm lượng, đồng hồ | Đạt, bảng nằm trên thanh, đóng thì focus về cửa sổ cũ |
| Bảng thông báo riêng: đọc, gom nhóm, cuộn, số trên chuông, xoá một cái và cả nhóm (đối chiếu lại với Windows); lịch đổi tháng | Đạt, thử bằng thông báo tự gửi và xem ảnh chụp |
| Nút "Xoá tất cả", phím Win+N bấm thật, danh sách trống | **Chưa thử**, để không xoá thông báo thật của người dùng; phần mở bảng của Win+N đạt khi giả lập |
| Trả focus sau Win+X, Win+B, Win+T | Đạt |
| Task View (Win+Tab) không làm thanh tụt lớp | Đạt |
| Bấm thẻ pin để mở BatteryHub | Đạt |
| Chuyển thanh giữa mép trên và mép dưới (4 lần) | Đạt sau khi sửa: cửa sổ phóng to theo đúng mép mới sau khoảng nửa giây |
| Giả lập Windows tắt máy | Đạt, taskbar gốc hiện lại, tự ẩn đã tắt, vùng làm việc về như cũ |
| `--restore` khi thanh đang chạy | Đạt, thanh tự thoát và trả lại taskbar |
| Nhấn phím Windows 5 lần mỗi giây (giả lập) | Thanh dùng khoảng 1,5% CPU cả máy, trước khi sửa là 3,1–3,7% |
| Đóng Start, bảng thông báo, menu bằng thông điệp của Alt+F4 rồi mở lại | Đạt |
| Cửa sổ phủ kín màn hình chính, rồi chuyển focus sang màn hình hai | Đạt, thanh nằm dưới cửa sổ đó suốt lúc phủ kín |
| Bấm nút của ứng dụng đang treo | Đạt, thanh vẫn trả lời |
| Menu của ứng dụng có 40 cửa sổ | Đạt, cuộn được tới dòng cuối |
| Chạm hai ngón để chỉnh âm lượng, thanh âm lượng từng ứng dụng, desktop ảo, đổi hình nền thật, pin, Wi-Fi tên không phải UTF-8, nút Ngủ | **Chưa thử** trên máy, chỉ kiểm tra bằng mã |
| Khởi động lại Windows, khởi động lại Explorer thật | **Chưa thử** |

## Còn tồn tại

- Khi cửa sổ quyền quản trị (Task Manager) đang ở trước, thanh nhận phím Windows qua phím nóng và giữ focus trong lúc phím được nhấn, nên Start gốc không bật lên; `Win+S` cũng vậy. Khi ứng dụng quyền quản trị chạy toàn màn hình thì thanh không giành focus, bảng gốc vẫn có thể chớp qua rồi được thay.
- Bảng thông báo không có nút Không làm phiền và Tập trung, vì Windows không cho ứng dụng thường bật hai chức năng này; nút bánh răng mở trang cài đặt thông báo. Bấm một thông báo thì mở ứng dụng đã gửi, không tới đúng nội dung như bảng gốc.
- Win+B và Win+T không điều khiển được thanh mới bằng bàn phím.
- Khi thanh chạy quyền thường, nó không đóng hay thu nhỏ được cửa sổ quyền quản trị (Task Manager), vì Windows chặn.
- Dùng "End process tree" trong Task Manager thì tiến trình canh chừng bị tắt theo, taskbar gốc không tự hiện lại; chạy `TaskbarUI.exe --restore` để trả lại.
- Chưa có danh sách mở nhanh và nhấp nháy khi ứng dụng cần chú ý.
- Ảnh của nhóm chia màn hình do thanh tự ghép từ các cửa sổ đang ghim, vì Windows không cho đọc nhóm của nó; ghim một cửa sổ khác vào cùng chỗ thì nhóm cũ được thay bằng nhóm mới.
