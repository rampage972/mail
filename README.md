# RgMail

Ứng dụng desktop Windows viết bằng Rust. Giao diện dùng egui; riêng nội dung email HTML dùng WebView2 của Windows để giữ màu chữ, font, bảng và bố cục. Dự án độc lập với RIMS.

## Sử dụng

Bản Windows mới nhất: [GitHub Releases](https://github.com/rampage972/mail/releases/latest).

## Cập nhật phiên bản

Từ 0.2.0, ứng dụng tự kiểm tra GitHub Releases sau 30 giây và mỗi 6 giờ. Khi có phiên bản ổn định mới, thanh trạng thái hiện **Có bản mới**. Vào **Cài đặt → Ứng dụng & Windows → Phiên bản & cập nhật** để kiểm tra ngay hoặc bấm **Cập nhật và khởi động lại**. Hoàn tất thao tác đang chạy và gửi/xoá nội dung bản nháp trước khi cập nhật. Chế độ xem trước không kết nối dịch vụ cập nhật.

Với repository riêng tư, từ 0.2.1 mở **Truy cập repository riêng tư**, nhập fine-grained GitHub token chỉ có quyền **Contents: Read** cho `rampage972/mail`, rồi bấm **Lưu token cập nhật**. Nếu tổ chức yêu cầu phê duyệt token/SSO, hoàn tất quyền truy cập trên GitHub trước. Token được lưu trong mục `RgMail.GitHubUpdates` của Windows Credential Manager, tách khỏi tài khoản email và không ghi vào settings.json/Git. Không cần token khi repository công khai. Ứng dụng không tự thay đổi quyền riêng tư repository.

Ứng dụng tải đúng file Windows x64 từ repository này qua HTTPS và xác minh SHA-256 trước khi đóng bản cũ. Trình cập nhật đợi ứng dụng thoát, giữ bản sao `rgmail.previous.exe`, thay file chạy tại chỗ và mở lại. Nếu thay file hoặc khởi chạy thất bại, trình cập nhật giữ/khôi phục bản cũ và ghi thông báo lỗi. Cấu hình tài khoản và Windows Credential Manager không bị thay đổi. Thư mục cài phải cho phép người dùng ghi; thư mục `%LOCALAPPDATA%\Programs\RgMail` do script cài đặt sử dụng đáp ứng điều này.

Để phát hành cập nhật tiếp theo: tăng `version` trong `Cargo.toml`, cập nhật `Cargo.lock` và `CHANGELOG.md`, rồi push `main`. Workflow Windows kiểm tra mã, biên dịch và phát hành tag `v<version>` cùng `rgmail-windows-x86_64.exe` và mã SHA-256. Commit giữ nguyên số phiên bản chỉ chạy kiểm tra, không thay thế bản đã phát hành. Push mã nguồn đơn thuần chưa tạo ra phiên bản cập nhật mới cho người dùng.

## Biên dịch và cài đặt

Yêu cầu Windows 10/11 x64, Rust stable MSVC, Visual Studio C++ Build Tools và Windows SDK để biên dịch.

```powershell
cd E:\Project\RgMail
.\scripts\build.ps1
# Chạy ứng dụng sau khi build:
.\scripts\run.ps1
```

`build.ps1` chỉ biên dịch và đóng gói vào `dist\RgMail\rgmail.exe`, không mở ứng dụng hoặc thay đổi startup. Script dùng đường dẫn Cargo thực tế (kể cả khi chưa có trong PATH), tôn trọng `CARGO_TARGET_DIR`, và báo lỗi nếu bản trong thư mục đầu ra đang chạy. Dùng `build.ps1 -DebugBuild` để biên dịch nhanh bản phát triển. `run.ps1` và `install.ps1` dùng chung script build này. Nếu PowerShell chặn thực thi script, có thể chạy `powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\build.ps1` cho riêng lần chạy đó.

Mở **Cài đặt → Tài khoản email**, nhập địa chỉ email, tên đăng nhập (nếu khác email), mật khẩu, máy chủ IMAP và SMTP do quản trị viên cung cấp. Không gửi mật khẩu qua chat. IMAP mặc định TLS trực tiếp cổng 993. SMTP hỗ trợ STARTTLS 587 hoặc TLS trực tiếp 465. Chứng chỉ TLS được xác minh bằng hệ thống Windows; với CA nội bộ, cần cài chứng chỉ công ty theo hướng dẫn quản trị viên.

**Lưu và kết nối** lưu cấu hình rồi thực hiện kết nối thật ở luồng nền. Nếu đăng nhập lỗi, ứng dụng hiển thị nguyên nhân và cho sửa lại. Nút **Thử thông báo Windows** giúp kiểm tra quyền thông báo trước khi chờ thư mới.

Để cài vào thư mục người dùng và tạo shortcut có AppUserModelID khớp với cửa sổ:

```powershell
.\scripts\install.ps1
# Hoặc tự mở khi đăng nhập Windows:
.\scripts\install.ps1 -EnableStartup
# Cài bản đã biên dịch trong dist, không cần build lại:
.\scripts\install.ps1 -UseBuiltBinary
```

Sau khi cài, mở **RgMail từ Start Menu**, rồi **Pin to taskbar**. Nếu đã ghim bản chạy trong thư mục target, bỏ ghim bản đó trước để tránh ghim sai đường dẫn.

## Nâng cấp từ LightMail và cấu hình VNPT

Tên dự án, cửa sổ, file thực thi và bộ icon mới là RgMail (`rgmail.exe`). RgMail đọc cấu hình cũ và tra mật khẩu đã lưu dưới tên LightMail nếu chưa có mục RgMail, nên không bắt nhập lại tài khoản chỉ vì đổi tên. Cấu hình mới được lưu riêng dưới tên RgMail. Bản đang chạy phải được thoát trước khi mở bản mới; mutex chung ngăn hai phiên cũ/mới cùng chạy.

Script cài đặt giữ lựa chọn khởi động cùng Windows đang có, chuyển shortcut sang RgMail và đường dẫn cài mới. Tắt startup trong RgMail cũng loại bỏ shortcut LightMail cũ. Không tự sửa/xóa mục khởi động khi chỉ chạy chế độ xem trước.

Khi địa chỉ email có `@vnpt` hoặc `@vnpt.vn`, các ô máy chủ còn trống được tự điền **IMAP email.vnpt.vn:993 (TLS)** và **SMTP smtp.vnpt.vn:587 (STARTTLS)**. Thông số đã nhập tay được giữ nguyên. Cổng SMTP là mặc định có thể chỉnh trong Cài đặt theo yêu cầu quản trị viên.

Ngày giờ giao diện dùng `dd/MM/yyyy · HH:mm`; chi tiết hiển thị thứ tiếng Việt và quy đổi sang UTC+07. Nội dung gốc của email không bị sửa.

## Khởi động cùng Windows

Vào **Cài đặt → Ứng dụng & Windows → Khởi động cùng Windows**. Tùy chọn được áp dụng ngay, độc lập với nút lưu tài khoản và không cần quyền quản trị. Khi bật, ứng dụng tạo `RgMail.lnk` trong thư mục Startup của người dùng, trỏ tới chính bản `.exe` đang chạy với tham số `--background`. Khi tắt, ứng dụng chỉ xóa shortcut RgMail này. Không tự bật tùy chọn trên máy khi bạn chưa chọn.

Sau khi đăng nhập Windows, RgMail mở thu nhỏ, tiếp tục nhận thư và giữ biểu tượng taskbar. Nếu chưa có tài khoản, màn hình thiết lập sẽ mở để bạn cấu hình. Windows có thể trì hoãn hoặc chặn startup; kiểm tra **Settings → Apps → Startup** nếu cần. Nếu di chuyển hoặc xóa `.exe`, hãy bật lại tùy chọn từ bản ở đường dẫn mới. Nên cài ứng dụng bằng script trước rồi bật startup để dùng đường dẫn cố định.

**Nhận thư & thông báo** trong cùng tab có nút lưu riêng và không yêu cầu nhập lại mật khẩu. Các trường tài khoản đang sửa ở tab khác không bị lưu kèm thao tác này.

## Giao diện

Áp dụng [Hallmark](https://github.com/Nutlope/hallmark), [unslop](https://github.com/heydamir/unslop) của Damir Sokolovsky (CC BY 4.0) và [UI UX Pro Max](https://github.com/nextlevelbuilder/ui-ux-pro-max-skill) cho giao diện ứng dụng email. Giữ font Segoe UI và màu xanh, dùng nền trung tính và token màu trong `src/ui.rs`. Logo nằm trong thanh bên; Cài đặt chỉ xuất hiện ở cuối thanh bên. Bộ lọc Tất cả/Chưa đọc nằm cạnh Đồng bộ, ngay trên danh sách thư. Danh sách dùng hàng phẳng và có thể kéo đường phân cách để đổi độ rộng. Tiêu đề thư gọn hơn, chi tiết người gửi mặc định thu lại và có vùng cuộn riêng để tiêu đề dài không đẩy mất nội dung. Khi cửa sổ hẹp hơn 1040px, danh sách và nội dung thư dùng chung vùng chính; nút Quay lại danh sách thư giữ vị trí cuộn và tìm kiếm.

Trình đọc HTML chỉ cho phép điều hướng tới `about:blank` hoặc đúng URL dữ liệu của tài liệu ứng dụng vừa tạo, hỗ trợ cách WebView2 biểu diễn tài liệu nội bộ mà không mở quyền cho các URL `data:` tùy ý. JavaScript và tài nguyên từ xa vẫn bị giới hạn như trước. Kiểm tra giao diện trực tiếp bằng `scripts/smoke-ui.ps1`; các công cụ lint HTML/CSS của Hallmark không áp dụng cho giao diện Rust/egui.

Tên người gửi, tiêu đề, nội dung văn bản và tên thư mục được chuẩn hoá Unicode NFC để dấu tiếng Việt không bị tách khi vẽ bằng egui; tên IMAP gửi tới máy chủ vẫn giữ nguyên. Tuỳ chọn **Font dễ đọc** dùng Segoe UI cho thư HTML, có thể bỏ chọn để giữ font của người gửi. Danh sách thư và thư mục không dùng tooltip dài; mở thư và mở chi tiết người gửi để xem đầy đủ thông tin. Thư mục hiển thị dạng cây, có nút thu/mở riêng với nút chọn thư mục.

## Các tính năng đã triển khai

- Một tài khoản IMAP; danh sách thư mục lấy từ máy chủ, bao gồm Inbox, Sent, Drafts, Trash, Junk và thư mục riêng nếu tài khoản có. Hỗ trợ tên thư mục IMAP UTF-7, phân cấp và thư mục không cho chọn. Mỗi thư mục tải tối đa 150 thư gần nhất; tìm kiếm/lọc áp dụng trong danh sách đã tải.
- Đọc MIME, giải mã tiêu đề/charset và hiển thị HTML có màu/font/bảng. Có chế độ Văn bản dự phòng. JavaScript bị vô hiệu hóa; ảnh bên ngoài mặc định bị chặn và chỉ tải khi bạn chọn. Ảnh CID PNG/JPEG/GIF/WebP trong thư được hỗ trợ. Giới hạn mở thư 8 MB; WebView2 có thể từ chối HTML quá lớn và ứng dụng chuyển sang văn bản.
- Mở thành công sẽ đánh dấu đã đọc trên máy chủ. Có chọn từng/nhiều thư, nút Đánh dấu đã đọc cho thư đã chọn, menu chuột phải để đổi trạng thái một thư và nút Đọc tất cả cho toàn bộ thư chưa đọc trong thư mục (bao gồm ngoài 150 thư đang tải). UIDVALIDITY được kiểm tra trước khi ghi cờ hoặc xoá.
- Tệp đính kèm có nút **Tải xuống**, mở hộp thoại Lưu của Windows và giữ nguyên dữ liệu MIME đã giải mã. Tên gợi ý được làm sạch, không tự mở tệp; chọn tên trùng sẽ được Windows hỏi ghi đè. Giới hạn mở thư 8 MB hiện tại vẫn áp dụng cho tổng thư và tệp đính kèm.
- **Xoá** trên thanh đọc thư, menu chuột phải hoặc thanh chọn nhiều thư sẽ chuyển các thư đã chọn vào Thùng rác của máy chủ. Khi đang ở Thùng rác, cần xác nhận trước khi xoá vĩnh viễn. Máy chủ cần hỗ trợ `MOVE` hoặc `UIDPLUS`; phương án dự phòng là COPY, đánh dấu Deleted và UID EXPUNGE đúng các UID đã chọn, không dùng EXPUNGE toàn hộp thư. Nếu không tìm thấy Thùng rác hoặc máy chủ không hỗ trợ, ứng dụng báo rõ và không xoá vĩnh viễn thay thế.
- Soạn/trả lời thư văn bản qua SMTP. SMTP dùng cùng tên đăng nhập và mật khẩu IMAP.
- Kiểm tra nền mặc định 30 giây (đổi từ 15 đến 900 giây). Mất mạng tự kết nối lại với thời gian chờ tăng dần, tối đa 15 phút; có thể bấm Đồng bộ để thử ngay.
- Overlay số thư chưa đọc trong **Inbox** trên icon taskbar, độc lập với thư mục đang xem; khay hệ thống có tooltip số chính xác. Icon hiển thị tối đa **99**. Bộ icon mới có các độ phân giải từ 16 đến 256px, dùng chung artwork với logo trong giao diện.
- Thông báo Windows qua Shell notification khi có UID thư mới chưa đọc. Lần đồng bộ đầu tiên sau khi mở ứng dụng/đổi tài khoản không thông báo hàng loạt thư cũ. Thay đổi số chưa đọc do đọc thư trên thiết bị khác sẽ được phản ánh sau lần kiểm tra kế tiếp.
- Bấm X mặc định thu nhỏ, giữ nút taskbar và tiếp tục kiểm tra. Menu chuột phải khay hệ thống: Mở / Đồng bộ / Thoát. Chỉ chạy một phiên trong mỗi Windows session.
- Mật khẩu lưu bằng Windows Credential Manager; settings.json không chứa mật khẩu. Ứng dụng không tạo kho lưu thư trên đĩa; vùng HTML dùng chế độ riêng tư của WebView2.

## Giới hạn và thiết lập Windows

- **Ứng dụng phải đang chạy** để nhận thư/cập nhật icon. Pin icon không tự chạy ứng dụng; dùng tùy chọn khởi động cùng Windows nếu cần.
- Overlay taskbar do Windows quản lý. Bật hiển thị badge trong Taskbar settings; chế độ taskbar icon nhỏ hoặc chính sách doanh nghiệp có thể làm overlay không hiện. Tooltip khay hệ thống vẫn có số chính xác.
- Thông báo tuân theo thiết lập Notifications/Do not disturb/Focus assist của Windows. Gửi API thành công không bảo đảm Windows sẽ hiện banner khi hệ thống đang chặn.
- Chưa có OAuth/SSO, IMAP STARTTLS cổng 143, nhiều tài khoản, tạo/xóa/đổi tên thư mục hoặc di chuyển thư tuỳ ý, gửi tệp đính kèm, lưu nháp xuống đĩa, tự lưu bản gửi vào Sent hoặc IMAP IDLE. Nếu công ty chỉ cho OAuth, bản này chưa đăng nhập được.
- SMTP gửi thành công chỉ xác nhận máy chủ SMTP nhận thư. Nếu gặp lỗi không rõ sau khi gửi, kiểm tra trước khi gửi lại để tránh trùng.
- Bộ đếm giữ kết quả lần đồng bộ thành công gần nhất khi mất mạng; trạng thái lỗi hiển thị trong ứng dụng. Không cam kết tức thì: thư mới thường xuất hiện trong chu kỳ kiểm tra kế tiếp.

## Phát triển và kiểm tra

```powershell
cargo fmt --check
cargo check --locked
cargo test --locked
cargo clippy --locked -- -D warnings
cargo build --locked --release
```

Có thể xem giao diện bằng dữ liệu mẫu với `target\release\rgmail.exe --preview`, `--preview-empty` hoặc `--preview-error`. Chế độ này không đọc tài khoản đã lưu, không kết nối/gửi email và không cho lưu tài khoản hoặc đổi startup. Thêm `--background` để kiểm tra mở thu nhỏ với dữ liệu mẫu.

Kiểm thử giao thức dùng máy chủ IMAP giả trên loopback, không truy cập tài khoản thật. Kiểm tra HTML gồm lọc nội dung chủ động, CSP chặn ảnh ngoài, giữ CSS/định dạng và ảnh CID. Bộ đọc HTML bật chế độ raster tương thích và clip child window để tránh vùng đen khi ghép WebView2 với cửa sổ OpenGL.

Mã chính: `src/mail.rs` (IMAP/SMTP/MIME), `src/worker.rs` (luồng nền, kết nối lại, nhận diện thư mới), `src/platform.rs` (Windows taskbar/tray/shortcut), `src/startup.rs` (bật/tắt startup), `src/app.rs` và `src/ui.rs` (giao diện), `src/config.rs` (cấu hình/credential).

Tài liệu API: [eframe](https://docs.rs/eframe/0.31.1/eframe/), [IMAP](https://docs.rs/imap/2.4.1/imap/), [Credential Manager qua keyring](https://docs.rs/keyring/3.6.3/keyring/), [Windows taskbar overlay](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-itaskbarlist3-setoverlayicon), [Windows shell notifications](https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shell_notifyiconw).

Cần kiểm tra đầu cuối bằng tài khoản thật: kết nối, nhận thư mới lúc thu nhỏ, số chưa đọc khi đọc trên thiết bị khác, khởi động lại Explorer, ngắt/kết nối mạng, gửi thư và khởi động cùng Windows. Các kiểm tra mã tự động không thay thế được kiểm tra này.

Khi biên dịch, dependency gián tiếp `imap-proto 0.10.2` hiện có cảnh báo tương thích với Rust tương lai (macro có dấu chấm phẩy cuối biểu thức). Cảnh báo không làm lỗi bản build hiện tại; cần nâng dependency IMAP khi nâng compiler về sau.
