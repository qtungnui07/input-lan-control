# ShareDesk

**Một chuột. Mọi máy.** Dùng một bộ chuột + bàn phím cho nhiều máy Windows trong cùng mạng LAN: đẩy chuột qua cạnh màn hình là sang máy bên cạnh, copy ở máy này — dán ở máy kia, kể cả file.

![Trang chủ](docs/screenshots/home.png)

| Thiết bị | Bố cục màn hình | Chuyển file |
|---|---|---|
| ![](docs/screenshots/devices.png) | ![](docs/screenshots/layout.png) | ![](docs/screenshots/transfers.png) |

## Tính năng

- **Chia sẻ chuột/phím** — chuyển máy qua cạnh màn hình (trái/phải/trên/dưới), hỗ trợ nhiều màn hình và DPI khác nhau; phím tắt `Ctrl+Alt+←/→/↑/↓` để nhảy máy, `Ctrl+Alt+Home` để thu chuột về máy chính.
- **Chống chuyển nhầm** — tùy chọn chỉ chuyển khi giữ Ctrl/Shift/Alt, đẩy cạnh 2 lần, không chuyển khi đang kéo-thả. Khi chuyển máy, mọi phím đang giữ được nhả (không kẹt Shift/Ctrl); Caps/Num Lock được đồng bộ.
- **Tự tìm và tự kết nối** — mDNS/DNS-SD + UDP broadcast dự phòng; ghép đôi một lần bằng **mã PIN 6 số**, lần sau tự kết nối lại (kể cả sau khi ngủ dậy / đổi IP).
- **Clipboard chung** — text, link, rich text (HTML), ảnh.
- **Copy/cut file → dán ở máy kia** — `Ctrl+V` trong Explorer; dữ liệu chỉ được truyền **khi bạn dán** (delayed rendering), có tiến trình, tốc độ, hủy, **tiếp tục truyền khi rớt mạng**, kiểm tra **SHA-256**, hỗ trợ file > 4 GB. *Cut* = di chuyển (tùy chọn, mặc định tắt): file gốc chỉ bị xóa sau khi máy kia nhận đủ và khớp checksum.
- **Game mode** — tự bật khi chạy game toàn màn hình (hoặc game trong danh sách), `Ctrl+Alt+G` để bật/tắt: khóa con trỏ (chỉ chuyển bằng phím tắt), chuột tương đối cho game FPS, tạm dừng clipboard/chuyển file, tắt hiệu ứng UI.
- **Tự đánh thức** — đẩy chuột về phía máy đang ngủ là gửi Wake-on-LAN (xem [Wake-on-LAN](#wake-on-lan)).
- **Tự cập nhật** — kiểm tra GitHub Releases mỗi ngày, chỉ cài khi bạn bấm "Cập nhật", MSI được kiểm tra SHA-256 trước khi cài; báo "hãy cập nhật máy kia" khi hai máy khác phiên bản giao thức.
- **Bảo mật** — mọi kết nối mã hóa đầu-cuối (QUIC + TLS 1.3, xác thực hai chiều, ghim fingerprint chứng chỉ khi ghép đôi). Không có server trung gian, không gửi gì ra Internet (ngoài việc kiểm tra bản mới trên GitHub). Không ghi phím gõ vào log.

## Cài đặt

1. Tải `ShareDesk-x.y.z-x64.msi` ở trang [Releases](https://github.com/qtungnui07/input-lan-control/releases) và chạy trên **mỗi** máy (Windows 10/11 x64, kể cả LTSC).
2. Windows SmartScreen có thể cảnh báo vì bộ cài chưa ký số → **More info → Run anyway**.
3. Bộ cài tự: cài vào `Program Files\ShareDesk`, mở tường lửa cho ShareDesk, tạo shortcut Start Menu, bật khởi động cùng Windows.

Cài bản mới đè lên bản cũ là được — cài đặt và danh sách máy đã ghép đôi (`%APPDATA%\ShareDesk`) được giữ nguyên. Không cài được bản cũ hơn đè lên bản mới.

## Ghép đôi

1. Mở ShareDesk trên cả hai máy (cùng mạng LAN). Máy kia xuất hiện trong **Thiết bị → Thiết bị gần đây**.
2. Ở máy A bấm **Ghép đôi**. Máy B hiện **mã PIN 6 số**.
3. Nhập mã vào máy A. Xong — máy B được đặt mặc định **bên phải** máy A (và B tự đặt A ở bên trái). Đổi vị trí ở trang **Bố cục** bằng cách kéo-thả; máy kia tự cập nhật theo.

Không thấy máy kia? Dùng **Thêm bằng IP** ở trang Thiết bị, và xem [Xử lý sự cố](#xử-lý-sự-cố).

## Sử dụng

| Việc | Cách làm |
|---|---|
| Sang máy bên cạnh | Đẩy chuột qua cạnh màn hình tương ứng, hoặc `Ctrl+Alt+mũi tên` |
| Về máy chính | Đẩy chuột ngược lại, hoặc `Ctrl+Alt+Home` (luôn hoạt động) |
| Copy text/ảnh | Copy như bình thường, sang máy kia `Ctrl+V` |
| Chuyển file | Copy/Cut file hoặc thư mục trong Explorer, sang máy kia mở thư mục bất kỳ và `Ctrl+V` |
| Game mode | `Ctrl+Alt+G`, menu khay hệ thống, hoặc để tự bật |

Đóng cửa sổ thì ShareDesk vẫn chạy ở khay hệ thống; thoát hẳn bằng menu khay → **Thoát**. Mọi phím tắt đổi được trong **Cài đặt**.

## Wake-on-LAN

ShareDesk chỉ đánh thức theo **một** cách: bật **Cài đặt → Tự đánh thức**, rồi đẩy chuột (hoặc dùng phím tắt chuyển máy) về phía máy đang ngủ. Không có nút bấm tay, không tự đánh thức theo lịch.

Máy cần đánh thức phải:

1. **Còn điện** và **cắm dây LAN** (máy mất mạng / rút điện thì không đánh thức được — sau 60 giây ShareDesk báo "Không phản hồi").
2. Bật Wake-on-LAN trong **BIOS/UEFI** (thường tên *Wake on LAN*, *Power On By PCI-E*, *Resume by LAN*).
3. Trong **Device Manager → Network adapters → (card mạng) → Properties**:
   - tab **Power Management**: bật *Allow this device to wake the computer* và *Only allow a magic packet to wake the computer*;
   - tab **Advanced**: bật *Wake on Magic Packet*.
4. Nếu muốn đánh thức từ trạng thái *Shut down*: tắt **Fast Startup** (Control Panel → Power Options → Choose what the power buttons do).

Chắc chắn hoạt động với Sleep/Hibernate qua dây LAN. **Laptop chỉ dùng Wi-Fi thường không đánh thức được** (tùy phần cứng / Modern Standby). ShareDesk tự lưu địa chỉ MAC khi hai máy kết nối, không cần nhập tay.

## Xử lý sự cố

- **Không thấy máy kia**: hai máy phải cùng subnet. Kiểm tra tường lửa cho phép ShareDesk (bộ cài đã thêm rule; nếu chạy bản build tay thì Windows sẽ hỏi). Cổng dùng: **UDP 47810** (kết nối QUIC), **UDP 47811** (beacon tìm thiết bị), **UDP 5353** (mDNS). Mạng công ty/khách sạn hay chặn broadcast → dùng **Thêm bằng IP**.
- **Không điều khiển được một cửa sổ** (Task Manager, cửa sổ chạy quyền admin, hộp thoại UAC): giới hạn của Windows (UIPI). Bật **Cài đặt → Chạy với quyền admin** trên máy bị điều khiển.
- **Phím bị "kẹt"**: bấm `Ctrl+Alt+Home` — ShareDesk nhả mọi phím đang giữ ở máy kia.
- **"Không tương thích: hãy cập nhật…"**: hai máy khác phiên bản giao thức; cập nhật máy được chỉ định.
- **Log**: `%LOCALAPPDATA%\ShareDesk\logs` (Cài đặt → Mở thư mục log). Đặt biến môi trường `SHAREDESK_LOG=debug` để log chi tiết hơn.

## Giới hạn đã biết

- Chỉ Windows 10/11 x64 trong bản này (kiến trúc đã tách lớp để port macOS/Linux sau).
- Không điều khiển được màn hình khóa / UAC secure desktop; `Ctrl+Alt+Del` không giả lập được.
- Cửa sổ chạy quyền admin cần ShareDesk chạy quyền admin (UIPI).
- MSI chưa ký số → SmartScreen cảnh báo.
- Wake-on-LAN qua Wi-Fi thường không hoạt động.

## Checklist test thủ công trên 2 máy thật

Phần này tự động hóa không kiểm được (cần 2 máy, chuột/phím thật). Làm theo thứ tự, đánh dấu từng mục:

**Cài đặt & kết nối**
- [ ] Cài MSI trên máy A và B; cả hai có shortcut Start Menu, icon khay, rule firewall "ShareDesk".
- [ ] Trong ≤ 10 giây, A thấy B ở "Thiết bị gần đây" và ngược lại.
- [ ] Ghép đôi: nhập **sai** PIN → báo sai, B hiện mã mới; nhập đúng → cả hai báo "Đã ghép đôi".
- [ ] Khởi động lại B → A tự kết nối lại, không phải ghép đôi lại.

**Chuột & phím**
- [ ] Đẩy chuột qua cạnh phải A → con trỏ xuất hiện ở cạnh trái B cùng độ cao tương đối; gõ chữ vào Notepad trên B.
- [ ] Đẩy ngược lại → về A. Thử với 2 màn hình ở A: cạnh giữa hai màn hình **không** chuyển máy.
- [ ] Giữ Shift ở A, sang B, thả Shift → B không bị kẹt Shift. Caps Lock ở A bật → sang B cũng bật.
- [ ] Cuộn dọc/ngang, nút back/forward chuột, phím media hoạt động trên B.
- [ ] `Ctrl+Alt+Home` khi đang ở B → về A ngay.
- [ ] Bật "Đẩy vào cạnh 2 lần" → chạm cạnh 1 lần không chuyển, 2 lần nhanh thì chuyển. Kéo-thả cửa sổ ra cạnh → không chuyển.
- [ ] Độ trễ: sticker trên trang Thiết bị hiển thị ≤ 10 ms qua dây LAN, ≤ 30 ms qua Wi-Fi; di chuột trên B không thấy giật.

**Clipboard & file**
- [ ] Copy text/link ở A → `Ctrl+V` ở B ra đúng. Copy ảnh (Paint/trình duyệt) → dán vào Paint ở B.
- [ ] Copy một thư mục nhiều file + một file > 4 GB ở A → `Ctrl+V` trong Explorer ở B: trang Chuyển file hiện tiến trình/tốc độ; kết quả giống hệt (so `Get-FileHash`).
- [ ] Rút dây mạng giữa chừng ≤ 60 giây rồi cắm lại → truyền tiếp, không làm lại từ đầu.
- [ ] Bấm Hủy giữa chừng → dừng ở cả hai máy.
- [ ] Bật "Cut = di chuyển" ở A, Cut file → dán ở B → file gốc ở A bị xóa **sau khi** B nhận đủ. Tắt tùy chọn → file gốc còn nguyên.

**Game mode**
- [ ] Mở một game toàn màn hình ở A → badge GAME MODE; đẩy chuột ra cạnh không chuyển máy; `Ctrl+Alt+→` vẫn chuyển; clipboard không đồng bộ.
- [ ] Game FPS chạy ở B, điều khiển từ A → xoay camera đúng (chuột tương đối).
- [ ] `Ctrl+Alt+G` bật/tắt thủ công.

**Đánh thức**
- [ ] B (cắm dây LAN, đã bật WoL) cho Sleep → ở A đẩy chuột về phía B → "Đang đánh thức…" → B thức dậy và tự kết nối.
- [ ] Rút điện/dây mạng B → đẩy chuột → sau 60 giây báo "Không phản hồi".

**Cập nhật**
- [ ] Publish release mới trên GitHub → trong app: banner "Có bản x.y.z", xem thay đổi, bấm Cập nhật → tải, cài, app tự mở lại, cài đặt còn nguyên, Apps & features chỉ 1 mục.
- [ ] Đang chơi game / đang chuyển file → bấm Cập nhật thì được hoãn.

## Phát triển

Cần: Rust stable (MSVC), .NET SDK 8+ (cho WiX v5 — cài cục bộ qua `dotnet tool restore`).

```powershell
cargo test --workspace                      # mọi test, gồm 2 node truyền file 1 GiB
$env:SHAREDESK_TEST_FILE_MB=64; cargo test  # chạy nhanh hơn
cargo test -p sharedesk-clipboard --test explorer_paste -- --ignored  # dán qua clipboard thật (ghi đè clipboard!)
cargo run -p sharedesk-app -- --data-dir .\tmp-data   # chạy app không đụng %APPDATA%/registry
cargo run -p sharedesk-app -- --screenshots docs\screenshots
.\scripts\build-msi.ps1                     # → dist\ShareDesk-x.y.z-x64.msi + .sha256
.\scripts\test-upgrade.ps1                  # (admin) cài → nâng cấp → chặn hạ cấp → gỡ
```

Phát hành: tăng `version` trong `Cargo.toml` (`[workspace.package]`), commit, `git tag vX.Y.Z && git push --tags` → GitHub Actions build và đính kèm MSI + SHA-256 vào Release; app ở các máy sẽ tự thấy bản mới.

```
crates/
  core/       giao thức, ghép đôi PIN (SPAKE2), QUIC/TLS, engine, logic chuyển máy, WoL, game mode, updater core
  discovery/  mDNS + UDP beacon
  input/      hook chuột/phím + SendInput (Windows), màn hình/DPI, phát hiện game, MAC
  clipboard/  clipboard Windows + file ảo (FileGroupDescriptorW/FileContents)
  transfer/   truyền file theo chunk, SHA-256, resume
  app/        UI Slint, khay hệ thống, tự cập nhật
installer/    WiX v5 (.wxs)
```

UI theo design system trong [`.claude/skills/design/SKILL.md`](.claude/skills/design/SKILL.md); mọi màu/cỡ chữ lấy từ `crates/app/ui/theme.slint`.

## Giấy phép

MIT — xem [LICENSE](LICENSE). Font Inter: SIL Open Font License ([OFL.txt](crates/app/ui/fonts/OFL.txt)).
