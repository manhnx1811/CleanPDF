# CleanPDF

Gỡ watermark, sửa nội dung và xuất PDF trên Windows. Viết bằng Rust, chỉ gồm một tệp `cleanpdf.exe` khoảng 30 MB.

- **Studio**: xem và sửa từng tài liệu.
- **Batch**: làm sạch nhiều PDF cùng lúc.
- **Dòng lệnh**: dùng trong script.

CleanPDF không ghi đè tệp gốc. Mọi thay đổi được lưu vào bản xuất.

## Cài đặt

Cần Windows 10 hoặc 11, bản x64.

1. Đóng CleanPDF nếu đang mở, rồi chạy `CleanPDF-Setup-x64.msi`.
2. Chọn thư mục cài. Mặc định là `%LOCALAPPDATA%\Programs\CleanPDF`.
3. Chọn **Create a desktop shortcut** nếu muốn có biểu tượng ngoài Desktop, rồi bấm **Install**.

Bộ cài chỉ cài cho tài khoản hiện tại và tự thay bản cũ. Bộ cài chưa có chữ ký số nên Windows có thể hiện cảnh báo SmartScreen.

Có thể dùng `cleanpdf.exe` trực tiếp mà không cần cài. Để gỡ, vào **Settings → Apps → Installed apps → CleanPDF**.

## Studio

| Thẻ | Công dụng |
| --- | --- |
| Watermark | Tự gỡ ảnh chìm, đầu và chân trang. Chọn ảnh hoặc khoanh vùng cần xoá |
| Edit | Thêm hoặc sửa chữ, chèn ảnh |
| Repeats | Tìm và xoá các dòng lặp lại |
| Layers | Chọn, di chuyển, sửa, ẩn hoặc xoá chữ, ảnh và nền |
| Pages | Xoay, sắp xếp, xoá và tách trang |
| Review | Tô sáng, ghi chú, vẽ khung, tìm chữ |
| Files | Mở, xuất, gộp và in |

| Phím | Việc |
| --- | --- |
| Ctrl+O, Ctrl+Shift+O | Mở tệp, mở thư mục |
| Ctrl+S | Xuất PDF |
| Ctrl+P | In |
| Ctrl+W | Đóng tài liệu |
| Ctrl+Z, Ctrl+Y | Hoàn tác, làm lại |
| Ctrl+F | Tìm chữ |
| Enter, Delete | Sửa, xoá đối tượng đang chọn |
| Ctrl+Enter, Esc | Lưu, bỏ phần chữ đang sửa |
| Ctrl+0, Ctrl+1 | Vừa trang, vừa chiều rộng |
| Ctrl+lăn chuột | Phóng to, thu nhỏ |
| F3, F4 | Danh sách tệp, ảnh thu nhỏ |
| Ctrl+Shift+B | Mở Batch |
| Ctrl+, | Tuỳ chỉnh giao diện |

## Batch

1. Kéo PDF hoặc thư mục vào cửa sổ. Thư mục con cũng được quét, trừ các tệp `_clean.pdf` đã xuất.
2. Chọn nơi xuất, hoặc để mặc định để lưu cạnh tệp gốc. Tên trùng được đánh số.
3. Chọn quy tắc rồi bấm **Xuất PDF**.

Batch đọc tệp trên đĩa, nên hãy xuất các chỉnh sửa đang mở trong Studio trước. Nên chạy thử vài tệp trước khi chạy cả lô. Với bản scan nặng, giảm số tệp chạy song song xuống 1–2.

## Dòng lệnh

~~~powershell
cleanpdf.exe                              # Studio
cleanpdf.exe --studio de-thi.pdf          # Studio, mở sẵn tệp
cleanpdf.exe --batch-ui                   # cửa sổ Batch
cleanpdf.exe D:\De-thi --out D:\Ket-qua   # làm sạch cả thư mục
~~~

| Tuỳ chọn | Ý nghĩa |
| --- | --- |
| `--out DIR` | Thư mục xuất |
| `--jobs 1..16` | Số tệp chạy song song |
| `--no-logos` | Giữ ảnh lặp lại |
| `--no-edges` | Giữ đầu và chân trang |
| `--top %`, `--bottom %` | Xoá thêm theo lề, từ 0 đến 30 |
| `--regions x0,y0,x1,y1` | Vùng xoá theo phần trăm trang. Nhiều vùng cách nhau bằng `;` |
| `--pixels` | Xoá cả điểm ảnh trong vùng |
| `--line TEXT` | Xoá các dòng khớp, ví dụ `Đáp số` |
| `--pages` | `odd`, `even` hoặc `1,3-5,8-` |
| `--rotate` | `90`, `180` hoặc `270` |

## Giới hạn

- Tự nhận diện dựa trên nội dung lặp lại giữa các trang. Tài liệu ít trang hoặc bản scan có thể cần chọn tay.
- Không có OCR. Tệp hỏng hoặc có mật khẩu sẽ báo lỗi.
- Vùng xoá có thể còn dữ liệu bên dưới. Không dùng để che thông tin mật.
- Bản xuất có thể mất hiệu lực chữ ký số.

## Phát triển

Cần Rust stable (`x86_64-pc-windows-gnu`) và [MSYS2](https://www.msys2.org). Cài công cụ trong MSYS2:

~~~sh
pacman -S make mingw-w64-ucrt-x86_64-gcc mingw-w64-ucrt-x86_64-clang
~~~

Biên dịch và kiểm tra trong PowerShell. Lần đầu mất vài phút vì phải biên dịch MuPDF.

~~~powershell
$env:PATH = "C:\msys64\ucrt64\bin;C:\msys64\usr\bin;$env:PATH"
$env:LIBCLANG_PATH = "C:\msys64\ucrt64\bin"
cargo build --release --locked
cargo test --release --locked
cargo clippy --release --all-targets --locked -- -D warnings
~~~

Tạo bộ cài sau khi build. Cần .NET SDK 8.

~~~powershell
dotnet tool install -g wix --version 4.0.6
wix extension add -g WixToolset.UI.wixext/4.0.6
$version = (cargo metadata --no-deps --locked --format-version 1 | ConvertFrom-Json).packages[0].version
wix build packaging\CleanPDF.wxs packaging\SetupUI.wxs -ext WixToolset.UI.wixext -arch x64 -d Release=target\release -d Version=$version -intermediateFolder target\installer -pdbtype none -o dist\CleanPDF-Setup-x64.msi
~~~

Tăng `version` trong `Cargo.toml` trước mỗi lần phát hành, nếu không bộ cài sẽ không thay được bản cũ.

| Thư mục | Nội dung |
| --- | --- |
| `src/pdf/` | Đọc và sửa trang PDF qua MuPDF |
| `src/edit/` | Chỉnh sửa, hoàn tác và xuất, không phụ thuộc giao diện |
| `src/studio/` | Giao diện Studio |
| `src/batch/` | Xử lý hàng loạt |
| `src/cli.rs` | Dòng lệnh |
| `assets/`, `packaging/` | Icon, tài nguyên Windows và bộ cài |

## Giấy phép

AGPL-3.0-or-later. Dùng [MuPDF](https://mupdf.com) (AGPL) và icon [Lucide](https://lucide.dev) (ISC, xem `assets/icons/LICENSE.txt`).
