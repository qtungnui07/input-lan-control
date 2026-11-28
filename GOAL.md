# GOAL — LAN Input Control (tên tạm: **ShareDesk**)

## 1. Mục tiêu

Một ứng dụng desktop cài trên 2 (hoặc nhiều) máy Windows trong cùng mạng LAN, cho phép **dùng 1 bộ chuột + bàn phím điều khiển nhiều máy**: kéo chuột ra khỏi cạnh màn hình máy A thì con trỏ sang máy B, gõ phím sẽ gõ vào máy B. Kèm **clipboard dùng chung** (text, link, ảnh, **file**) — copy/cut ở máy này, paste ở máy kia.

- Ngôn ngữ: **Rust** toàn bộ (core + UI).
- UI: phong cách **neo-brutalism** như ảnh mẫu (Chat.hi).
- Đóng gói: **MSI bằng WiX**, hỗ trợ cài đè khi có phiên bản mới.

## 2. Phạm vi

**Trong phạm vi (v1):**
- Windows 10 (bao gồm LTSC) và Windows 11, x64.
- 2 máy trở lên trong cùng subnet LAN.

**Ngoài phạm vi (v1)** — kiến trúc vẫn để mở cho sau này:
- macOS / Linux.
- Điều khiển qua Internet (không cùng LAN).
- Xem màn hình từ xa (không phải remote desktop — chỉ chia sẻ chuột, phím, clipboard).

## 3. Chức năng

### 3.1 Tự tìm và kết nối thiết bị
- Tự phát hiện máy khác chạy app trong LAN bằng **mDNS/DNS-SD** (`_sharedesk._tcp`), có **UDP broadcast** làm phương án dự phòng.
- Lần đầu ghép đôi: máy A hiện **mã PIN 6 số**, máy B nhập mã → hai bên trao đổi khóa công khai và lưu lại (trust on first use). Từ lần sau **tự kết nối lại**, không cần thao tác.
- Máy chưa ghép đôi chỉ hiện trong danh sách "Thiết bị gần đây", **không được phép điều khiển**.
- Tự kết nối lại khi rớt mạng, khi máy ngủ dậy hoặc khi đổi IP (DHCP).

### 3.2 Chia sẻ chuột / bàn phím
- Chụp input bằng low-level hook (`WH_MOUSE_LL`, `WH_KEYBOARD_LL`), phát lại trên máy đích bằng `SendInput`.
- **Chuyển máy qua cạnh màn hình**: màn hình ảo sắp xếp được trong UI (máy B nằm trái/phải/trên/dưới máy A); hỗ trợ nhiều màn hình mỗi máy và DPI khác nhau.
- **Phím tắt chuyển máy** (mặc định `Ctrl+Alt+→/←`, đổi được) và **phím tắt thu chuột về máy chính** để không bao giờ bị "kẹt".
- Chống chuyển nhầm: tùy chọn chỉ chuyển khi giữ phím modifier, hoặc khi đẩy chuột vào cạnh 2 lần, hoặc khóa khi đang kéo-thả.
- Đồng bộ trạng thái phím: khi chuyển máy thì nhả hết phím đang giữ ở máy cũ (tránh kẹt Shift/Ctrl); đồng bộ trạng thái CapsLock/NumLock.
- Hỗ trợ cuộn (dọc/ngang), nút chuột phụ (back/forward), phím media.
- Độ trễ mục tiêu: **< 10 ms** trên LAN có dây, **< 30 ms** qua Wi-Fi (đo p95).

### 3.3 Clipboard và chuyển file
- Đồng bộ clipboard hai chiều: **text, link, rich text/HTML, ảnh**.
- **File và thư mục**: copy/cut ở máy A, chuyển sang máy B rồi `Ctrl+V` trong Explorer → file được dán vào thư mục đang mở.
  - Dùng **delayed rendering** (`CFSTR_FILEDESCRIPTORW` + `CFSTR_FILECONTENTS`): chỉ truyền dữ liệu khi thật sự paste, không truyền trước.
  - **Cut** = chuyển file xong, kiểm tra checksum, rồi mới xóa file gốc (có thể tắt trong cài đặt, mặc định *chỉ copy*, không xóa).
- Có cửa sổ/thông báo tiến trình chuyển file: tốc độ, % hoàn thành, nút hủy. Hỗ trợ file > 4 GB và tiếp tục truyền khi bị ngắt giữa chừng.
- Giới hạn kích thước tự động đồng bộ (mặc định 100 MB với ảnh/text lớn; file thì chỉ truyền khi paste).

### 3.4 Bảo mật
- Toàn bộ kết nối **mã hóa đầu-cuối** (TLS 1.3 qua `rustls`/QUIC với khóa đã ghép đôi, hoặc Noise protocol).
- Không có server trung gian, không gửi dữ liệu ra Internet.
- Có danh sách thiết bị tin cậy; thu hồi được (Forget device).
- Không ghi phím gõ vào log.

### 3.5 Giao diện (Rust)
- Framework: **Slint** (Rust thuần, native, binary nhỏ, không phụ thuộc WebView2 — quan trọng vì Windows LTSC thường không có WebView2).
- Phong cách: **flat editorial / neo-brutalism nhẹ** — đặc tả đầy đủ trong skill [`.claude/skills/design/SKILL.md`](.claude/skills/design/SKILL.md), **bắt buộc đọc trước khi viết bất kỳ file `.slint` nào**. Tóm tắt:
  - Bố cục chia ô bằng **đường kẻ đen 1px**, các khối màu phẳng đặc (hồng, vàng) đặt cạnh nhau, không gradient.
  - Nút chính **đen đặc chữ trắng**, góc bo nhỏ; hover thì có bóng cứng lệch.
  - Điểm nhấn: hình **blob** viền đen, **sticker/badge** dạng pill viền đen.
  - Không dùng bóng mờ (blur), không gradient, không glassmorphism.
- Màn hình:
  1. **Trang chủ** — trạng thái kết nối, máy đang được điều khiển, độ trễ.
  2. **Thiết bị** — danh sách máy tìm thấy, ghép đôi bằng PIN, quên thiết bị.
  3. **Bố cục màn hình** — kéo-thả các màn hình để sắp xếp vị trí.
  4. **Chuyển file** — các lượt chuyển đang chạy và lịch sử.
  5. **Cài đặt** — phím tắt, clipboard, game mode (danh sách game), tự đánh thức, cập nhật tự động, khởi động cùng Windows, ngôn ngữ (VI/EN).
- **Icon ở khay hệ thống** (system tray): menu nhanh, chạy nền khi đóng cửa sổ.

### 3.6 Đánh thức máy từ xa (Wake-on-LAN)
- Khi ghép đôi, lưu **địa chỉ MAC** của card mạng từng máy.
- **Chỉ một cách kích hoạt**: tùy chọn "Tự đánh thức" trong Cài đặt (mặc định bật). Khi kéo chuột qua cạnh màn hình (hoặc dùng phím tắt chuyển máy) về phía máy đang ngủ → gửi magic packet (UDP broadcast cổng 9, lặp 3 lần, trên mọi card mạng), hiện sticker "Đang đánh thức…" và tự kết nối khi máy lên. Không có nút bấm thủ công, không tự đánh thức theo lịch hay sự kiện khác.
- Máy đích phải **còn điện và còn cắm mạng**; máy mất mạng hoặc rút điện thì không đánh thức được — UI báo "Không phản hồi" sau 60 giây.
- Trang **Kiểm tra WoL**: hướng dẫn bật WoL trong BIOS và Device Manager (`Wake on Magic Packet`), tắt *Fast Startup* nếu cần.
- **Giới hạn ghi rõ trong UI**: chắc chắn hoạt động với máy cắm **dây LAN** ở trạng thái Sleep/Hibernate (và Shutdown nếu BIOS hỗ trợ). Laptop chỉ dùng **Wi-Fi** thường **không** đánh thức được (tùy phần cứng / Modern Standby).

### 3.7 Chế độ chơi game
- Tự bật khi máy đang điều khiển chạy ứng dụng **toàn màn hình độc quyền** hoặc game nằm trong danh sách (người dùng thêm file `.exe`); có phím tắt bật/tắt thủ công (mặc định `Ctrl+Alt+G`).
- Khi bật:
  - **Khóa con trỏ** ở máy hiện tại: không chuyển máy khi chạm cạnh màn hình (chỉ chuyển bằng phím tắt).
  - Gửi chuột **tương đối (raw input, `MOUSEEVENTF_MOVE` không absolute)** khi điều khiển máy kia, để game FPS xoay camera đúng.
  - **Tạm dừng đồng bộ clipboard và chuyển file** để không chiếm băng thông/CPU.
  - Ưu tiên luồng input (độ trễ thấp nhất), tắt hiệu ứng UI.
- Hiển thị badge "GAME MODE" trên tray và trang chủ.

### 3.8 Tự kiểm tra và cập nhật phiên bản mới
- Kiểm tra **GitHub Releases** khi khởi động và mỗi 24 giờ (tắt được trong Cài đặt); có nút "Kiểm tra ngay".
- Có bản mới → sticker "Có bản x.y.z" trên trang chủ + thông báo tray, hiện changelog (lấy từ release notes).
- Người dùng bấm "Cập nhật" → tải MSI ở nền (có tiến trình), **kiểm tra SHA-256** với file checksum đính kèm release → chạy `msiexec /i … /passive` → app tự mở lại sau khi cài xong. Không bao giờ tự cài khi chưa được đồng ý.
- Không cập nhật khi đang ở game mode hoặc đang chuyển file (hoãn lại, nhắc sau).
- Nhiều máy đã ghép đôi: máy nào cập nhật trước sẽ báo cho máy kia; nếu **khác phiên bản giao thức** thì hiện cảnh báo "Hãy cập nhật máy kia" thay vì kết nối lỗi im lặng.

### 3.9 Đóng gói và cài đặt (WiX)
- Tạo MSI bằng **WiX Toolset** (`cargo-wix` hoặc WiX v4+ CLI).
- **Cài đè / nâng cấp**: `UpgradeCode` cố định + `MajorUpgrade` → cài bản mới tự gỡ bản cũ, **giữ nguyên cấu hình và danh sách thiết bị đã ghép đôi** (lưu ở `%APPDATA%`). Chặn hạ cấp (downgrade) kèm thông báo rõ ràng.
- Installer tự thêm **rule Windows Firewall** cho app (gỡ đi khi uninstall).
- Tùy chọn khởi động cùng Windows, tạo shortcut Start Menu.
- Phiên bản lấy từ `Cargo.toml` (semver) — một nguồn duy nhất.

## 4. Kiến trúc đề xuất

```
crates/
  core/        # giao thức, mã hóa, ghép đôi, state machine kết nối
  discovery/   # mDNS + UDP broadcast
  input/       # hook + SendInput (Windows), trait trừu tượng để sau port OS khác
  clipboard/   # đồng bộ clipboard + delayed rendering cho file
  transfer/    # truyền file theo chunk, checksum, resume
  app/         # binary: UI Slint + tray + wiring
installer/     # file .wxs của WiX
```

- Async runtime: `tokio`.
- Kênh truyền: **QUIC (`quinn`)** — 1 stream ưu tiên cao cho input (độ trễ thấp), stream riêng cho clipboard/file để file lớn không làm chuột bị giật.
- Cấu hình: TOML trong `%APPDATA%\ShareDesk\`.
- Log: `tracing`, ghi file xoay vòng trong `%LOCALAPPDATA%\ShareDesk\logs\`.

## 5. Tiêu chí hoàn thành (Definition of Done)

1. `cargo build --release` sạch; `cargo clippy -- -D warnings` và `cargo fmt --check` đều qua.
2. Unit test cho giao thức, mã hóa/ghép đôi, chia chunk/checksum/resume, ánh xạ tọa độ giữa các màn hình/DPI.
3. **Integration test chạy 2 instance trên cùng một máy** (cổng khác nhau, input được giả lập) kiểm tra: discovery → ghép đôi → gửi sự kiện input → đồng bộ clipboard text/ảnh → truyền file 1 GB có checksum khớp.
4. Script build ra `ShareDesk-x.y.z-x64.msi`; kiểm thử: cài bản 0.1.0 → cài đè 0.1.1 → app chạy, cấu hình còn nguyên, chỉ 1 mục trong "Apps & features".
5. GitHub Actions (Windows runner): build + test + đóng gói MSI, đính kèm MSI vào Release khi push tag `v*`.
6. `README.md` có hướng dẫn cài đặt, ghép đôi, xử lý sự cố (firewall, quyền admin), và **checklist test thủ công trên 2 máy thật** (vì phần này agent không tự kiểm được).
7. UI tuân theo skill design (`.claude/skills/design/SKILL.md`) ở mọi màn hình — mọi màu/cỡ chữ/khoảng cách lấy từ token trong `theme.slint`, không hard-code; có ảnh chụp màn hình từng trang trong `docs/screenshots/`.
8. Unit test cho: tạo magic packet WoL đúng định dạng và chỉ gửi khi chuyển chuột về máy đang ngủ; logic game mode (khóa cạnh màn hình, chuyển chuột tương đối, tạm dừng clipboard); so sánh phiên bản + kiểm tra SHA-256 của updater (file sai checksum phải bị từ chối).
9. CI release đính kèm `ShareDesk-x.y.z-x64.msi` **và** `ShareDesk-x.y.z-x64.msi.sha256` để updater dùng.

## 6. Thứ tự làm (milestones)

1. **M1 – Nền tảng**: workspace, giao thức, QUIC + mã hóa, discovery, ghép đôi PIN (chưa cần UI, chạy CLI).
2. **M2 – Input**: hook, chuyển máy qua cạnh màn hình, phím tắt, nhả phím khi chuyển, **game mode**.
3. **M3 – Clipboard**: text/link/HTML/ảnh.
4. **M4 – File**: delayed rendering, truyền chunk, tiến trình, resume, cut.
5. **M5 – UI Slint** theo skill design + tray + **Wake-on-LAN**.
6. **M6 – Installer WiX** + nâng cấp + firewall + CI release + **auto-update**.

## 7. Giới hạn đã biết (ghi vào README)

- App thường **không điều khiển được cửa sổ chạy quyền Admin** và màn hình UAC/khóa máy (giới hạn của Windows UIPI). Giải pháp: tùy chọn "Chạy với quyền admin"; còn hỗ trợ màn hình khóa thì cần chạy dạng Windows Service + ký số → để bản sau.
- `Ctrl+Alt+Del` không giả lập được.
- MSI chưa ký số sẽ bị SmartScreen cảnh báo.

## 8. Ý tưởng mở rộng (backlog, không thuộc v1)

- **Kéo-thả file xuyên màn hình**: kéo file từ Explorer máy A qua cạnh màn hình, thả vào máy B.
- **Lịch sử clipboard** dùng chung (Win+V riêng của app).
- **Đồng bộ khóa/ngủ**: khóa máy A thì khóa luôn máy B.
- **Hiển thị pin/CPU** của máy kia trên tray (tiện cho laptop).
- **Chia sẻ âm thanh** (phát âm thanh máy B qua loa máy A).
- **Port macOS/Linux** nhờ trait `input`/`clipboard` đã trừu tượng hóa.
- **Gửi nhanh**: chuột phải file → "Gửi tới máy …".
- **Chỉ báo vị trí con trỏ** (hiệu ứng nháy) khi vừa chuyển sang máy khác.
