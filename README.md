<p align="center">
  <img src="assets/logo-1-d-arrows.svg" alt="D-Remote Logo" width="96" height="96" />
</p>

<h1 align="center">D-Remote</h1>

<p align="center">
  Ứng dụng điều khiển máy tính từ xa gọn nhẹ cho Windows viết bằng <strong>Rust</strong> — tối giản (không chat), chép file qua lại trực tiếp bằng <code>Ctrl+C</code> / <code>Ctrl+V</code> giống <strong>Remote Desktop Connection (RDP)</strong>.
</p>

---

## Tính năng chính

- **1 file `.exe` duy nhất (Portable):** Đóng cả 2 vai trò **Host** (máy được điều khiển) và **Viewer** (máy điều khiển), không cần cài runtime hay DLL ngoài.
- **Chép file qua lại trực tiếp giống RDP (`Ctrl+C` / `Ctrl+V`):**
  - Copy file, nhiều file hoặc cả thư mục ở máy này rồi dán thẳng vào Windows Explorer ở máy kia (2 chiều).
  - Sử dụng cơ chế Virtual File COM (`IDataObject` + `IStream`): chỉ truyền dữ liệu khi bấm `Ctrl+V`, hiển thị **hộp thoại copy gốc của Windows**, hỗ trợ hủy và truyền file lớn mà không làm giật hình ảnh điều khiển.
- **Kéo thả file (Drag & Drop):** Kéo file/thư mục từ máy Local thả thẳng vào cửa sổ Remote để gửi trực tiếp ra Desktop máy đối tác.
- **Truyền màn hình & điều khiển mượt:** Windows **DXGI Desktop Duplication** (tự động fallback GDI), hỗ trợ nhiều màn hình (`Mon 1/2...`), chọn chế độ **Vừa khung / Gốc 1:1 / Toàn màn hình**, điều chỉnh chất lượng (**Nhanh / Cân bằng / Sắc nét**).
- **Truyền âm thanh (Remote Audio):** Bắt âm thanh hệ thống máy Host (WASAPI Loopback) và phát lại ở máy Viewer.
- **Unattended Access & Danh bạ thiết bị:** Đặt mật khẩu cố định để truy cập không cần người ngồi cạnh, tự động lưu Device ID cố định và danh sách máy đã kết nối gần đây.
- **Windows Service (`SYSTEM`):** Cài đặt chạy ngầm tự khởi động cùng Windows, hỗ trợ **Khóa chuột/phím máy Host** và gửi **Ctrl+Alt+Del**.
- **Bảo mật & Song ngữ:** Mã hóa đường truyền TLS 1.3, xác thực HMAC-SHA256 challenge-response (chống brute-force), giao diện song ngữ **Tiếng Việt / English (`VI | EN`)**.

---

## 1. Triển khai Server lên VPS (Docker)

Để điều khiển máy tính qua Internet, triển khai `d-remote-server` (Signaling + Relay) lên một VPS Linux.

### Yêu cầu Firewall trên VPS
Mở 2 cổng TCP:
- **7443** — Signaling Server (đăng ký ID, ghép cặp phiên)
- **7444** — Relay Server (chuyển tiếp đường truyền mã hóa TLS)

### Chạy bằng Docker Compose

```bash
git clone <repo-url> d-remote
cd d-remote
docker compose up -d --build
```

Kiểm tra log server:

```bash
docker compose logs -f d-remote-server
```

*(Hoặc chạy trực tiếp trên Windows/Linux không cần Docker: `d-remote-server.exe --signaling-addr 0.0.0.0:7443 --relay-addr 0.0.0.0:7444`)*

---

## 2. Hướng dẫn sử dụng Client (Windows)

### Cách 1: Chạy trực tiếp (Portable — không cần cài đặt)
1. Mở file `d-remote-client.exe` trên cả 2 máy Windows.
2. Ở thanh trên cùng mục **Máy chủ (Server)**, nhập **IP hoặc tên miền VPS** và cổng `7443` → bấm **Áp dụng (Apply)**.
   - Khi góc phải hiện chấm xanh **Trực tuyến (Online)** là đã sẵn sàng.
   - Có thể chuyển ngôn ngữ **VI / EN** ngay cạnh trạng thái kết nối.
3. **Cho phép người khác điều khiển (Host):**
   - Gửi **ID của bạn** (9 chữ số, bấm **Sao chép**) và **Mật khẩu phiên** cho đối tác.
   - Bấm **Đổi mã** để tạo mật khẩu phiên mới bất kỳ lúc nào.
4. **Điều khiển máy khác (Viewer):**
   - Nhập **ID đối tác** và **Mật khẩu** ở khung bên phải → bấm **Kết nối điều khiển** (hoặc nhấn `Enter`).
   - Các máy từng kết nối sẽ tự động lưu ở mục **Danh bạ & Kết nối gần đây** bên dưới để chọn nhanh 1-click.

### Cách chép file qua lại
- **Cách 1 — `Ctrl+C` / `Ctrl+V` (2 chiều, giống RDP):**
  - Chọn file hoặc thư mục trong Windows Explorer ở máy này → bấm `Ctrl+C` → chuyển sang Explorer ở máy kia → bấm `Ctrl+V`.
- **Cách 2 — Kéo thả (Local → Remote):**
  - Kéo file/thư mục từ máy Local thả thẳng vào cửa sổ đang điều khiển → file sẽ tự động được lưu ra **Desktop** của máy Host.

### Thanh công cụ trong phiên điều khiển
- `Mon 1`, `Mon 2`...: Chuyển màn hình (nếu máy Host có nhiều màn hình).
- `Vừa khung` / `Gốc 1:1` / `Toàn màn hình`: Điều chỉnh tỉ lệ hiển thị.
- `Nhanh` / `Cân bằng` / `Sắc nét`: Chỉnh chất lượng hình ảnh theo tốc độ mạng.
- `Âm thanh: Bật/Tắt`: Bật hoặc tắt truyền âm thanh từ máy Host.
- `Khóa Host`: Khóa tạm chuột/bàn phím vật lý của máy Host (tự mở khóa khi ngắt kết nối).
- `Ctrl+Alt+Del`: Gửi tổ hợp bảo mật tới máy Host (hoạt động khi Host chạy Windows Service).

---

## 3. Cài đặt chạy ngầm (Unattended Access & Windows Service)

### Đặt mật khẩu cố định (Unattended)
Trong cửa sổ `d-remote-client.exe`, nhập mật khẩu cố định vào ô **Mật khẩu cố định (Unattended)** → bấm **Lưu**. Máy Host sẽ chấp nhận cả mật khẩu phiên lẫn mật khẩu cố định.

### Cài đặt Windows Service (tự khởi động cùng Windows, hỗ trợ UAC / Lock Screen)
Mở **PowerShell với quyền Administrator** tại thư mục chứa `d-remote-client.exe`:

```powershell
# Cài đặt và khởi chạy Service
.\d-remote-client.exe --install-service --server-host <IP_VPS> --signaling-port 7443 --unattended-password <MAT_KHAU_CO_DINH>

# Gỡ cài đặt Service
.\d-remote-client.exe --uninstall-service
```

> Cấu hình người dùng được lưu tại `%APPDATA%\d-remote\config.json`; cấu hình Windows Service được lưu tại `C:\ProgramData\d-remote\config.json`.

---

## 4. Build từ mã nguồn (Development)

### Yêu cầu
- Windows 10/11 (x64)
- Rust toolchain (`rustc` & `cargo`) + MSVC Build Tools

### Lệnh build & test

```powershell
# Chạy toàn bộ unit test và end-to-end test
cargo test --workspace

# Build bản Release tối ưu (1 file .exe, ẩn cửa sổ console)
cargo build --release --workspace
```

File thực thi sau khi build:
- Client: `target\release\d-remote-client.exe`
- Server: `target\release\d-remote-server.exe`

### Tham số dòng lệnh Client (tùy chọn)
```powershell
d-remote-client.exe --server-host <IP_HOAC_DOMAIN> --signaling-port 7443
```
