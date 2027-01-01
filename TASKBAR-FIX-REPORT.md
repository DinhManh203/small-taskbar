# Khôi phục chức năng taskbar gốc của Windows

Ngày 29/12/2026, Windows 11 Pro 10.0.26300, một màn hình chính 1920×1080 và một màn hình phụ.

**Trạng thái: đã sửa code, chưa thử xong trên máy thật.** Những mục ghi "chưa thử" ở phần Kết quả chưa được tính là hoàn thành.

## Nguyên nhân

SmallTaskbar ẩn cửa sổ taskbar của Explorer (`Shell_TrayWnd`) để thay bằng thanh riêng. Đo trước khi sửa cho thấy các bảng gốc (Start, Tìm kiếm, Task View, Trung tâm thông báo, Quick Settings, menu Win+X, thông báo nổi) vẫn chạy và nằm trên thanh mới. Cái bị mất là đường vào và một số tương tác.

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
- **Phím Windows** và nút Start đều mở Start gọn của SmallTaskbar. Ô tài khoản ở chân Start hiện tên và ảnh Windows, nhấn vào có Cài đặt tài khoản, Khoá, Đăng xuất.
- **Win+X** và chuột phải vào Start mở menu riêng của thanh, đủ mục và phím chữ như menu của Windows. Menu gốc bám theo nút Start của taskbar đang ẩn nên hiện lệch chỗ và đè lên thanh.
- **Chuột phải:** Mạng, âm lượng, pin có Quick Settings gốc và các trang cài đặt. Đồng hồ và chuông có Trung tâm thông báo của Windows, ngày giờ, cài đặt thông báo.
- **Focus:** khi taskbar ẩn giữ focus mà không mở menu nào, thanh trả focus cho cửa sổ dùng trước đó.
- **Nút Tìm kiếm và phím Win+S** mở bảng của SmallTaskbar. Bảng tự tìm ứng dụng (kể cả bản không cài đặt và lối tắt trên Desktop), cài đặt Windows, tệp và thư mục (tên và nội dung, đọc từ kho chỉ mục của Windows), và có dòng tìm trên web. Không còn chuyển sang bảng tìm kiếm gốc.
- **Tìm kiếm gốc** (chỉ khi người dùng tự mở và đã tắt phím tắt của thanh): dock mở khoảng trống đúng bằng ô gõ, nằm giữa Start và các ứng dụng như taskbar thật.
- **Ứng dụng quyền quản trị đang ở trước:** thanh nhận focus thay rồi mới mở bảng, bảng đóng thì trả focus lại.
- **Chuyển mép:** Explorer vẫn chừa chỗ ở mép cũ, nên thanh đè lên cửa sổ. Khi đổi mép, thanh gỡ đăng ký AppBar rồi đăng ký lại.
- **Góc bo bị răng cưa:** vùng cắt của Windows không khử răng cưa. Góc giờ do lớp vẽ tự bo, vùng cắt chỉ còn là hình chữ nhật quanh từng cụm.
- **Nền chung:** menu và mọi bảng dùng cùng màu với thanh và lấy nền từ hình nền, không theo cửa sổ nằm dưới. Mục "Nền" trong menu có thêm kiểu Trong suốt; kiểu này có bóng đổ dưới chữ để đọc được trên hình nền sáng.
- **Chuyển động khi tương tác:** biểu tượng nhấc lên khi trỏ, lún khi nhấn và nảy lại; nút ứng dụng mới phóng lên, chuông rung khi có thông báo mới. Bảng nở ra từ phía thanh, các hàng vào nối đuôi nhau; ô bật/tắt, công tắc, núm trượt và lịch chuyển dần. Tắt hiệu ứng trong Windows thì mọi thứ đổi ngay.
- **Thông báo đã xoá hiện lại:** Windows nhận lệnh xoá rồi khoảng 0,25 giây sau mới xoá thật, thanh đọc danh sách ngay nên lấy về cái cũ. Nay thông báo đã xoá được giấu cho tới khi Windows xoá xong, và nhắc lại nếu Windows bỏ sót. Mỗi 4 giây chỉ phân tích thông báo mới thay vì làm lại tất cả.
- **Task View, Alt+Tab** không còn bị tính là toàn màn hình.

Lệnh mở bảng gốc dùng `ms-actioncenter:` và `SC_TASKLIST`. Không ghi thêm Registry, không thay hay xoá thành phần Shell.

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

### Ẩn taskbar gốc theo cách của pilune (29/12/2026)

Đã đọc mã nguồn của [pilune](https://github.com/JunnDung/pilune). Dự án đó cũng không gỡ taskbar của Windows: nó ẩn taskbar, canh Explorer và mở lại khi gặp lỗi. Pilune dùng giấy phép GPL-3.0 nên chỉ học cách làm, mã trong dự án này tự viết.

- Việc canh taskbar gốc chạy trên luồng riêng, không chờ giao diện. Trước đây việc này phải chờ thanh rảnh.
- Explorer tắt thì biết ngay và nghe mọi tiến trình cho tới khi có taskbar mới, không chỉ chờ thông điệp `TaskbarCreated`.
- Lúc đăng nhập, thanh chờ Explorer sẵn sàng rồi mới lưu trạng thái và ẩn. Máy thức dậy hoặc đổi màn hình thì kiểm tra lại.
- Thanh gặp lỗi thì được mở lại, tối đa 3 lần trong một phút; quá số đó thì trả taskbar gốc. Người dùng chọn "End task" thì không mở lại.
- Tắt máy khi thanh có khởi động cùng Windows: giữ taskbar gốc ở chế độ tự ẩn kèm bản lưu lựa chọn cũ, để lần đăng nhập sau nó không nằm sẵn trên màn hình trong lúc chờ thanh.
- Khởi động cùng Windows có thêm một tác vụ đăng nhập trong Task Scheduler, tên "SmallTaskbar (tên đăng nhập)", quyền thường. Khoá `Run` mở thanh sau Explorer 5–8 giây vì phải xếp hàng, còn tác vụ chạy cùng lúc với Explorer. Tắt khởi động cùng Windows thì tác vụ bị gỡ; tác vụ hỏng thì khoá `Run` vẫn mở thanh.
- Chương trình đổi tên từ TaskbarUI thành SmallTaskbar (file chạy, tên hiện trong Task Manager và Cài đặt, mục khởi động, tác vụ đăng nhập). Mục khởi động và tác vụ mang tên cũ tự chuyển sang tên mới. Thư mục `%APPDATA%\TaskbarUI` giữ nguyên để không mất cài đặt.
- Lúc đăng nhập, danh sách ứng dụng cho Start được quét sau 30 giây, hoặc ngay khi người dùng mở Start.
- Chỉ xin Explorer chừa chỗ khi chỗ đó chưa đúng.
- Khi trả taskbar, chỉ tin câu trả lời về chế độ tự ẩn khi Explorer thực sự trả lời; trước đó có lúc taskbar gốc hiện lại nhưng còn tự ẩn.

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
| Test tự động | 67 đạt; 10 test cần máy thật không nằm trong lượt chạy này |
| Đọc BatteryHub thật | Đạt, đúng cả hai thiết bị |
| Thanh mới, thẻ pin, bảng icon ẩn | Đạt, xem bằng ảnh chụp |
| Đóng và mở lại thanh | Đạt |
| Explorer tự hiện lại taskbar (giả lập 3 lần) | Đạt, ẩn lại sau 2–3 ms, không mất focus |
| Giả lập thông điệp Explorer khởi động lại | Đạt, thanh chạy tiếp và taskbar gốc vẫn ẩn |
| CPU khi máy đang dùng | 0,59% một nhân |
| Nút Tìm kiếm khi game quyền quản trị ở trước, bản trước khi sửa | Lỗi: bấm giả lập không mở gì |
| Mở tìm kiếm gốc bằng Win+S từ nút, game quyền quản trị ở trước | Đạt, người dùng bấm thật |
| Bảng tìm kiếm của SmallTaskbar: mở, gõ, không có kết quả, đổi qua lại với Start, đóng | Đạt, xem bằng ảnh chụp |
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
| Menu Win+X của thanh (giả lập): vị trí, bấm lại để đóng, Esc, mũi tên, phím chữ; mở Run, Terminal, File Explorer, Tìm kiếm | Đạt |
| Win+X bấm thật; Terminal (quản trị), Task Manager và các công cụ quản trị từ menu này; Ngủ, Tắt máy, Khởi động lại, Đăng xuất | **Chưa thử** |
| Task View (Win+Tab) không làm thanh tụt lớp | Đạt |
| Bấm thẻ pin để mở BatteryHub | Đạt |
| Chuyển thanh giữa mép trên và mép dưới (4 lần) | Đạt sau khi sửa: cửa sổ phóng to theo đúng mép mới sau khoảng nửa giây |
| Giả lập Windows tắt máy khi có khởi động cùng Windows, rồi mở lại thanh | Đạt, taskbar gốc không lộ ra lần nào; thoát thanh sau đó vẫn trả đúng tự ẩn và vùng làm việc |
| Trình cài đặt yêu cầu đóng thanh (giả lập) | Đạt, trả đủ taskbar gốc |
| Giả lập thanh gặp lỗi (2 lần liền) | Đạt, thanh tự mở lại, taskbar gốc không lộ ra |
| "End process tree" (`taskkill /F /T`, 6 lần) | Đạt, trả đủ taskbar gốc, thanh không tự mở lại |
| Ép taskbar gốc hiện 20 lần, và 5 lần khi giao diện của thanh bị dừng | Đạt, mỗi lần bị ẩn lại sau khoảng 5 ms |
| `--restore` khi thanh đang chạy | Đạt, thanh tự thoát và trả lại taskbar |
| Nhấn phím Windows 5 lần mỗi giây (giả lập) | Thanh dùng khoảng 1,5% CPU cả máy, trước khi sửa là 3,1–3,7% |
| Đóng Start, bảng thông báo, menu bằng thông điệp của Alt+F4 rồi mở lại | Đạt |
| Cửa sổ phủ kín màn hình chính, rồi chuyển focus sang màn hình hai | Đạt, thanh nằm dưới cửa sổ đó suốt lúc phủ kín |
| Bấm nút của ứng dụng đang treo | Đạt, thanh vẫn trả lời |
| Menu của ứng dụng có 40 cửa sổ | Đạt, cuộn được tới dòng cuối |
| Chạm hai ngón để chỉnh âm lượng, thanh âm lượng từng ứng dụng, desktop ảo, đổi hình nền thật, pin, Wi-Fi tên không phải UTF-8, nút Ngủ | **Chưa thử** trên máy, chỉ kiểm tra bằng mã |
| Khởi động lại Windows thật | Đạt: thanh tự mở sau Explorer 5,6 giây, taskbar gốc đang ẩn, lựa chọn tự ẩn cũ còn nguyên, không có lỗi trong nhật ký. Người dùng vẫn thấy taskbar gốc trong lúc chờ, nên đã thêm tác vụ đăng nhập |
| Tác vụ đăng nhập: tự tạo, mở thanh khi chạy tay, không mở trùng, tự gỡ khi tắt khởi động cùng Windows, bản sao khác không gỡ nhầm | Đạt |
| Đăng nhập thật với tác vụ này | Đạt: thanh mở sau Explorer 0,14 giây, người dùng không còn thấy taskbar gốc |
| CPU của thanh trong 6 giây đầu sau khi mở kiểu đăng nhập | Khoảng 1,0 giây, trước khi hoãn quét ứng dụng là 1,8 giây |
| Khởi động lại Explorer thật, máy ngủ rồi thức dậy, cắm thêm màn hình | **Chưa thử** với bản này |

## Còn tồn tại

- Khi cửa sổ quyền quản trị (Task Manager) đang ở trước, thanh nhận phím Windows qua phím nóng và giữ focus trong lúc phím được nhấn, nên Start gốc không bật lên; `Win+S` cũng vậy. Khi ứng dụng quyền quản trị chạy toàn màn hình thì thanh không giành focus, bảng gốc vẫn có thể chớp qua rồi được thay.
- Bảng thông báo không có nút Không làm phiền và Tập trung, vì Windows không cho ứng dụng thường bật hai chức năng này; nút bánh răng mở trang cài đặt thông báo. Bấm một thông báo thì mở ứng dụng đã gửi, không tới đúng nội dung như bảng gốc.
- Win+B và Win+T không điều khiển được thanh mới bằng bàn phím.
- Khi thanh chạy quyền thường, nó không đóng hay thu nhỏ được cửa sổ quyền quản trị (Task Manager), vì Windows chặn.
- Thanh vẫn chỉ ẩn taskbar gốc. Trên Windows 11 taskbar nằm trong `explorer.exe`; muốn gỡ hẳn phải thay cả Explorer.
- Nếu tắt khởi động cùng Windows, hoặc xoá thanh, giữa lúc tắt máy và lúc thanh mở lại thì taskbar gốc còn tự ẩn; chạy `SmallTaskbar.exe --restore` để trả lại.
- Chưa có danh sách mở nhanh và nhấp nháy khi ứng dụng cần chú ý.
- Ảnh của nhóm chia màn hình do thanh tự ghép từ các cửa sổ đang ghim, vì Windows không cho đọc nhóm của nó; ghim một cửa sổ khác vào cùng chỗ thì nhóm cũ được thay bằng nhóm mới.
