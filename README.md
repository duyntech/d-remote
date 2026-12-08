<p align="center">
  <img src="assets/logo-1-d-arrows.svg" alt="D-Remote Logo" width="96" height="96" />
</p>

<h1 align="center">D-Remote</h1>

<p align="center">
  A lightweight Windows remote desktop application built in <strong>Rust</strong> — distraction-free (no chat), with direct <code>Ctrl+C</code> / <code>Ctrl+V</code> file &amp; folder copy/paste just like <strong>Windows Remote Desktop Connection (RDP)</strong>.
</p>

---

## Features

- **Single Portable `.exe`:** Acts as both **Host** (controlled PC) and **Viewer** (controlling PC) in one standalone Windows executable — no external runtime or DLLs required.
- **Direct RDP-Style File Copy/Paste (`Ctrl+C` / `Ctrl+V`):**
  - Copy single files, multiple files, or entire folders on one PC and paste directly into Windows Explorer on the other (bidirectional).
  - Powered by Windows Shell Virtual Files (COM `IDataObject` + `IStream`): file data is streamed on demand only when you press `Ctrl+V`, displaying the **native Windows copy progress dialog** with Cancel support and zero stutter on the remote screen.
- **Drag & Drop File Transfer:** Drag files or folders from your local Explorer and drop them straight onto the Remote Viewer window to send them directly to the Host's Desktop.
- **Low-Latency Screen Streaming & Control:** Windows **DXGI Desktop Duplication** (with automatic GDI fallback), multi-monitor switching (`Mon 1/2...`), **Fit / 1:1 / Fullscreen** view modes, and adjustable stream quality (**Fast / Balanced / Sharp**).
- **Remote Audio:** Captures Host system playback via Windows WASAPI Loopback and streams low-latency audio to the Viewer.
- **Unattended Access & Address Book:** Set a fixed unattended password alongside the rotating session password, persistent 9-digit Device ID, and automatic Recent/Saved Devices list.
- **Windows Service (`SYSTEM`):** Install as a background service that starts automatically on boot, supporting **Host Input Lock** (`BlockInput`) and **Ctrl+Alt+Del** (`SendSAS`).
- **Secure & Bilingual UI:** End-to-end TLS 1.3 transport, HMAC-SHA256 challenge-response authentication with brute-force lockout, and built-in **English / Vietnamese (`EN | VI`)** UI switcher.

---

## 1. Self-Hosting the Server on a VPS (Docker)

To connect across the Internet, deploy `d-remote-server` (Signaling + Relay) on a Linux VPS.

### Firewall Ports
Open 2 TCP ports on your VPS:
- **7443** — Signaling Server (device registration & session pairing)
- **7444** — Relay Server (TLS-encrypted session relay)

### Run with Docker Compose

```bash
git clone https://github.com/duyntech/d-remote.git
cd d-remote
docker compose up -d --build
```

Check server logs:

```bash
docker compose logs -f d-remote-server
```

*(You can also run the server binary directly without Docker: `d-remote-server --signaling-addr 0.0.0.0:7443 --relay-addr 0.0.0.0:7444`)*

---

## 2. Using the Windows Client

### Quick Start (Portable — No Installation)
1. Launch `d-remote-client.exe` on both Windows PCs.
2. In the top **Server** bar, enter your **VPS IP or domain** and port `7443`, then click **Apply**.
   - Once the status badge turns green (**Online**), you are ready to connect.
   - Switch between **EN / VI** anytime using the language toggle in the top-right corner.
3. **Allow Remote Control (Host):**
   - Share **Your ID** (9 digits — click **Copy**) and the **Session Password** with your partner.
   - Click **Refresh** to generate a new session password at any time.
4. **Control Remote Computer (Viewer):**
   - Enter the **Partner ID** and **Password** on the right card and click **Connect to Partner** (or press `Enter`).
   - Previously connected machines are automatically saved in **Address Book & Recent Devices** for 1-click selection.

### Transferring Files
- **Option 1 — `Ctrl+C` / `Ctrl+V` (Bidirectional, RDP-style):**
  - Select files or folders in Windows Explorer on one PC → press `Ctrl+C` → switch to Explorer on the other PC → press `Ctrl+V`.
- **Option 2 — Drag & Drop (Local → Remote):**
  - Drag files or folders from your local machine and drop them onto the Remote Viewer window → files are saved directly to the Host's **Desktop**.

### Remote Viewer Toolbar
- `Mon 1`, `Mon 2`...: Switch active monitor on multi-monitor Hosts.
- `Fit` / `1:1` / `Fullscreen`: Adjust display scaling.
- `Fast` / `Balanced` / `Sharp`: Tune image quality for your connection speed.
- `Audio: On/Off`: Toggle Remote Audio streaming from the Host.
- `Lock Host`: Temporarily block physical keyboard & mouse input on the Host (automatically unlocked on disconnect).
- `Ctrl+Alt+Del`: Send the Secure Attention Sequence to the Host (requires Host running as Windows Service).

---

## 3. Unattended Access & Windows Service

### Fixed Unattended Password
In `d-remote-client.exe`, enter a password under **Unattended Password (Fixed)** and click **Save**. The Host will accept either the rotating session password or your fixed unattended password.

### Install as a Windows Service (Auto-start on boot, UAC & Lock Screen)
Open **PowerShell as Administrator** in the folder containing `d-remote-client.exe`:

```powershell
# Install and start the Windows Service
.\d-remote-client.exe --install-service --server-host <VPS_IP> --signaling-port 7443 --unattended-password <FIXED_PASSWORD>

# Stop and uninstall the Windows Service
.\d-remote-client.exe --uninstall-service
```

> User configuration is stored at `%APPDATA%\d-remote\config.json`; Windows Service configuration is stored at `C:\ProgramData\d-remote\config.json`.

---

## 4. Building from Source

### Prerequisites
- Windows 10/11 (x64)
- Rust toolchain (`rustc` & `cargo`) + MSVC Build Tools

### Build & Test

```powershell
# Run all unit and end-to-end tests
cargo test --workspace

# Build optimized release binaries (single .exe, no console window)
cargo build --release --workspace
```

Output binaries:
- Client: `target\release\d-remote-client.exe`
- Server: `target\release\d-remote-server.exe`

### Optional Client CLI Flags
```powershell
d-remote-client.exe --server-host <IP_OR_DOMAIN> --signaling-port 7443
```

---

## License

Copyright (c) 2026 **duyntech**. Licensed under the [MIT License](LICENSE).
