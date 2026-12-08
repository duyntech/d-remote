use anyhow::{anyhow, Result};
use d_remote_protocol::MonitorInfo;
use tracing::{debug, warn};

/// Captured screen frame in tightly-packed RGB24 format.
pub struct CapturedFrame {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
    pub hash: u64,
}

/// Fast sampled FNV-1a hash to skip encoding identical frames.
fn compute_frame_hash(rgb: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    // Sample every 97 bytes for speed while still detecting small UI changes.
    for &b in rgb.iter().step_by(97) {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[cfg(windows)]
mod win_impl {
    use super::*;
    use std::ffi::c_void;
    use std::mem::size_of;
    use windows::core::Interface;
    use windows::Win32::Foundation::{BOOL, LPARAM, RECT};
    use windows::Win32::Graphics::Direct3D::{
        D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0,
    };
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
        D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
        D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    };
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication,
        DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
    };
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
        EnumDisplayMonitors, GetDC, GetDIBits, GetMonitorInfoW, ReleaseDC, SelectObject,
        BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HDC, HMONITOR, MONITORINFOEXW,
        SRCCOPY,
    };

    const MONITORINFOF_PRIMARY: u32 = 1;

    pub fn enumerate_monitors() -> Vec<MonitorInfo> {
        let mut monitors: Vec<MonitorInfo> = Vec::new();
        unsafe {
            let ptr = &mut monitors as *mut Vec<MonitorInfo> as isize;
            let _ = EnumDisplayMonitors(HDC::default(), None, Some(monitor_enum_proc), LPARAM(ptr));
        }
        // Sort primary first, then left-to-right, and assign sequential indices.
        monitors.sort_by_key(|m| (!m.is_primary, m.x, m.y));
        for (idx, m) in monitors.iter_mut().enumerate() {
            m.index = idx as u32;
        }
        if monitors.is_empty() {
            monitors.push(MonitorInfo {
                index: 0,
                name: "Primary".to_string(),
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
                is_primary: true,
            });
        }
        monitors
    }

    unsafe extern "system" fn monitor_enum_proc(
        hmonitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let list = &mut *(lparam.0 as *mut Vec<MonitorInfo>);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmonitor, &mut info.monitorInfo as *mut _ as *mut _).as_bool() {
            let r = info.monitorInfo.rcMonitor;
            let width = (r.right - r.left).max(1) as u32;
            let height = (r.bottom - r.top).max(1) as u32;
            let is_primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;
            let nul_pos = info
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.szDevice.len());
            let name = String::from_utf16_lossy(&info.szDevice[..nul_pos]);
            list.push(MonitorInfo {
                index: list.len() as u32,
                name,
                x: r.left,
                y: r.top,
                width,
                height,
                is_primary,
            });
        }
        BOOL(1)
    }

    struct DxgiState {
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        duplication: IDXGIOutputDuplication,
        staging: Option<ID3D11Texture2D>,
        width: u32,
        height: u32,
    }

    impl DxgiState {
        fn try_new(target: &MonitorInfo) -> Result<Self> {
            unsafe {
                let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
                let mut adapter_idx = 0u32;
                while let Ok(adapter) = factory.EnumAdapters1(adapter_idx) {
                    let mut output_idx = 0u32;
                    while let Ok(output) = adapter.EnumOutputs(output_idx) {
                        if let Ok(desc) = output.GetDesc() {
                            let r = desc.DesktopCoordinates;
                            if r.left == target.x && r.top == target.y {
                                let output1: IDXGIOutput1 = output.cast()?;
                                return Self::init_on_output(&adapter, &output1, target);
                            }
                        }
                        output_idx += 1;
                    }
                    adapter_idx += 1;
                }
                Err(anyhow!("matching DXGI output not found for monitor {}", target.index))
            }
        }

        unsafe fn init_on_output(
            adapter: &IDXGIAdapter1,
            output1: &IDXGIOutput1,
            target: &MonitorInfo,
        ) -> Result<Self> {
            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            let feature_levels = [D3D_FEATURE_LEVEL_11_0];
            D3D11CreateDevice(
                adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;

            let device = device.ok_or_else(|| anyhow!("D3D11CreateDevice returned null device"))?;
            let context =
                context.ok_or_else(|| anyhow!("D3D11CreateDevice returned null context"))?;
            let duplication = output1.DuplicateOutput(&device)?;

            Ok(Self {
                device,
                context,
                duplication,
                staging: None,
                width: target.width,
                height: target.height,
            })
        }

        fn capture_frame(&mut self, timeout_ms: u32) -> Result<Option<CapturedFrame>> {
            unsafe {
                let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
                let mut resource = None;
                match self
                    .duplication
                    .AcquireNextFrame(timeout_ms, &mut frame_info, &mut resource)
                {
                    Ok(()) => {}
                    Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
                    Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST => {
                        return Err(anyhow!("DXGI_ERROR_ACCESS_LOST"));
                    }
                    Err(e) => return Err(e.into()),
                }

                let result = (|| -> Result<CapturedFrame> {
                    let res = resource.ok_or_else(|| anyhow!("DXGI returned empty resource"))?;
                    let tex: ID3D11Texture2D = res.cast()?;
                    let mut desc = D3D11_TEXTURE2D_DESC::default();
                    tex.GetDesc(&mut desc);
                    self.width = desc.Width;
                    self.height = desc.Height;

                    if self.staging.is_none() {
                        let staging_desc = D3D11_TEXTURE2D_DESC {
                            Width: desc.Width,
                            Height: desc.Height,
                            MipLevels: 1,
                            ArraySize: 1,
                            Format: desc.Format,
                            SampleDesc: desc.SampleDesc,
                            Usage: D3D11_USAGE_STAGING,
                            BindFlags: 0,
                            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                            MiscFlags: 0,
                        };
                        let mut staging_tex = None;
                        self.device
                            .CreateTexture2D(&staging_desc, None, Some(&mut staging_tex))?;
                        self.staging = staging_tex;
                    }

                    let staging = self.staging.as_ref().unwrap();
                    self.context.CopyResource(staging, &tex);

                    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                    self.context
                        .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;

                    let w = self.width as usize;
                    let h = self.height as usize;
                    let row_pitch = mapped.RowPitch as usize;
                    let src_base = mapped.pData as *const u8;
                    let mut rgb = Vec::with_capacity(w * h * 3);

                    for y in 0..h {
                        let row = std::slice::from_raw_parts(src_base.add(y * row_pitch), w * 4);
                        for px in row.chunks_exact(4) {
                            // BGRA -> RGB
                            rgb.push(px[2]);
                            rgb.push(px[1]);
                            rgb.push(px[0]);
                        }
                    }

                    self.context.Unmap(staging, 0);
                    let hash = compute_frame_hash(&rgb);
                    Ok(CapturedFrame {
                        width: self.width,
                        height: self.height,
                        rgb,
                        hash,
                    })
                })();

                let _ = self.duplication.ReleaseFrame();
                result.map(Some)
            }
        }
    }

    fn capture_gdi(monitor: &MonitorInfo) -> Result<CapturedFrame> {
        unsafe {
            let w = monitor.width as i32;
            let h = monitor.height as i32;
            let screen_dc = GetDC(None);
            if screen_dc.is_invalid() {
                return Err(anyhow!("GetDC(NULL) failed"));
            }
            let mem_dc = CreateCompatibleDC(screen_dc);
            let bitmap = CreateCompatibleBitmap(screen_dc, w, h);
            let old = SelectObject(mem_dc, bitmap);

            let blit_res = BitBlt(mem_dc, 0, 0, w, h, screen_dc, monitor.x, monitor.y, SRCCOPY);
            // Deselect bitmap before calling GetDIBits (required by Win32 GetDIBits spec).
            SelectObject(mem_dc, old);

            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = w;
            bmi.bmiHeader.biHeight = -h; // top-down DIB
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB.0;

            let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
            let lines = if blit_res.is_ok() {
                GetDIBits(
                    mem_dc,
                    bitmap,
                    0,
                    h as u32,
                    Some(bgra.as_mut_ptr() as *mut c_void),
                    &mut bmi,
                    DIB_RGB_COLORS,
                )
            } else {
                0
            };

            let _ = DeleteObject(bitmap);
            let _ = DeleteDC(mem_dc);
            ReleaseDC(None, screen_dc);

            if let Err(e) = blit_res {
                return Err(anyhow!("GDI BitBlt failed: {}", e));
            }
            if lines == 0 {
                return Err(anyhow!("GDI GetDIBits returned 0 scanlines"));
            }

            let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
            for px in bgra.chunks_exact(4) {
                rgb.push(px[2]);
                rgb.push(px[1]);
                rgb.push(px[0]);
            }
            let hash = compute_frame_hash(&rgb);
            Ok(CapturedFrame {
                width: monitor.width,
                height: monitor.height,
                rgb,
                hash,
            })
        }
    }

    fn synthetic_unavailable_frame() -> CapturedFrame {
        let width = 640u32;
        let height = 360u32;
        let mut rgb = Vec::with_capacity((width * height * 3) as usize);
        for y in 0..height {
            let shade = (24 + (y * 16) / height) as u8;
            for _x in 0..width {
                rgb.push(shade);
                rgb.push(shade + 4);
                rgb.push(shade + 12);
            }
        }
        let hash = compute_frame_hash(&rgb);
        CapturedFrame {
            width,
            height,
            rgb,
            hash,
        }
    }

    pub struct ScreenCapturer {
        monitor: MonitorInfo,
        dxgi: Option<DxgiState>,
        use_gdi_fallback: bool,
        has_captured_first_frame: bool,
    }

    impl ScreenCapturer {
        pub fn new(monitor: MonitorInfo) -> Self {
            match DxgiState::try_new(&monitor) {
                Ok(dxgi) => {
                    debug!("DXGI Desktop Duplication initialized for monitor {}", monitor.index);
                    Self {
                        monitor,
                        dxgi: Some(dxgi),
                        use_gdi_fallback: false,
                        has_captured_first_frame: false,
                    }
                }
                Err(e) => {
                    warn!(
                        "DXGI unavailable for monitor {} ({:#}), using GDI BitBlt fallback",
                        monitor.index, e
                    );
                    Self {
                        monitor,
                        dxgi: None,
                        use_gdi_fallback: true,
                        has_captured_first_frame: false,
                    }
                }
            }
        }

        pub fn capture_next(&mut self, timeout_ms: u32) -> Result<Option<CapturedFrame>> {
            if !self.use_gdi_fallback {
                if let Some(dxgi) = self.dxgi.as_mut() {
                    match dxgi.capture_frame(timeout_ms) {
                        Ok(Some(frame)) => {
                            self.has_captured_first_frame = true;
                            return Ok(Some(frame));
                        }
                        Ok(None) => {
                            if !self.has_captured_first_frame {
                                if let Ok(gdi_frame) = capture_gdi(&self.monitor) {
                                    self.has_captured_first_frame = true;
                                    return Ok(Some(gdi_frame));
                                }
                            }
                            return Ok(None);
                        }
                        Err(e) => {
                            warn!("DXGI capture failed ({:#}), falling back to GDI", e);
                            self.dxgi = None;
                            self.use_gdi_fallback = true;
                        }
                    }
                }
            }
            match capture_gdi(&self.monitor) {
                Ok(frame) => {
                    self.has_captured_first_frame = true;
                    Ok(Some(frame))
                }
                Err(e) => {
                    debug!("GDI capture unavailable ({:#}), sending placeholder frame", e);
                    self.has_captured_first_frame = true;
                    Ok(Some(synthetic_unavailable_frame()))
                }
            }
        }
    }
}

#[cfg(windows)]
pub use win_impl::{enumerate_monitors, ScreenCapturer};
