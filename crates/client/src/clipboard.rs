use crate::clipboard_fs::LocalOfferStore;
use d_remote_protocol::VirtualFileEntry;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

/// Outgoing clipboard events captured from the local Windows clipboard.
#[derive(Debug, Clone)]
pub enum ClipboardOutbound {
    Text(String),
    FilesOffer {
        offer_id: u64,
        entries: Vec<VirtualFileEntry>,
    },
}

/// Inbound clipboard updates received from the remote peer.
#[derive(Debug, Clone)]
pub enum ClipboardInbound {
    SetText(String),
    SetVirtualFiles {
        offer_id: u64,
        entries: Vec<VirtualFileEntry>,
    },
    Shutdown,
}

/// Request emitted synchronously by COM `IStream::Read` when Windows Explorer pastes a virtual file.
pub struct ChunkFetchRequest {
    pub offer_id: u64,
    pub file_index: u32,
    pub offset: u64,
    pub length: u32,
    pub reply_tx: std::sync::mpsc::SyncSender<Result<(Vec<u8>, bool), String>>,
}

#[cfg(windows)]
mod win_clipboard {
    use super::*;
    use std::cell::Cell;
    use std::ffi::c_void;
    use std::mem::{size_of, ManuallyDrop};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::time::Duration;
    use tracing::{debug, warn};
    use windows::core::{implement, w, HRESULT, PCWSTR};
    use windows::Win32::Foundation::{
        GlobalFree, E_INVALIDARG, E_NOTIMPL, E_OUTOFMEMORY, E_POINTER, HGLOBAL, HWND, LPARAM,
        LRESULT, OLE_E_ADVISENOTSUPPORTED, STG_E_ACCESSDENIED, STG_E_READFAULT, S_FALSE, S_OK,
        WPARAM,
    };
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
    };
    use windows::Win32::System::Com::{
        IDataObject, IDataObject_Impl, IEnumFORMATETC, IEnumFORMATETC_Impl, IEnumSTATDATA,
        ISequentialStream_Impl, IStream, IStream_Impl, DATADIR_GET, DVASPECT_CONTENT, FORMATETC,
        LOCKTYPE, STATFLAG, STATSTG, STGC, STGMEDIUM, STGMEDIUM_0, STGTY_STREAM, STREAM_SEEK,
        STREAM_SEEK_CUR, STREAM_SEEK_END, STREAM_SEEK_SET, TYMED_HGLOBAL, TYMED_ISTREAM,
    };
    use windows::Win32::System::DataExchange::{
        AddClipboardFormatListener, CloseClipboard, EmptyClipboard, GetClipboardData,
        GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
        RegisterClipboardFormatW, RemoveClipboardFormatListener, SetClipboardData,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT,
    };
    use windows::Win32::System::Ole::{OleInitialize, OleSetClipboard, OleUninitialize};
    use windows::Win32::UI::Shell::{
        DragQueryFileW, FD_ATTRIBUTES, FD_FILESIZE, FD_PROGRESSUI, FILEDESCRIPTORW,
        FILEGROUPDESCRIPTORW, HDROP,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
        PostMessageW, PostQuitMessage, RegisterClassW, TranslateMessage, HWND_MESSAGE, MSG,
        WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLIPBOARDUPDATE, WM_USER, WNDCLASSW,
    };

    const CF_UNICODETEXT_ID: u32 = 13;
    const CF_HDROP_ID: u32 = 15;
    const WM_APP_INBOUND: u32 = WM_USER + 42;
    const DV_E_FORMATETC: HRESULT = HRESULT(0x80040064u32 as i32);
    const DATA_S_SAMEFORMATETC: HRESULT = HRESULT(0x00040130u32 as i32);

    fn cf_file_descriptor_w() -> u16 {
        unsafe { RegisterClipboardFormatW(w!("FileGroupDescriptorW")) as u16 }
    }

    fn cf_file_contents() -> u16 {
        unsafe { RegisterClipboardFormatW(w!("FileContents")) as u16 }
    }

    // =========================================================================
    // COM IEnumFORMATETC
    // =========================================================================
    #[implement(IEnumFORMATETC)]
    struct FormatEtcEnumerator {
        formats: Vec<FORMATETC>,
        index: Cell<usize>,
    }

    impl IEnumFORMATETC_Impl for FormatEtcEnumerator_Impl {
        fn Next(
            &self,
            celt: u32,
            rgelt: *mut FORMATETC,
            pceltfetched: *mut u32,
        ) -> HRESULT {
            if rgelt.is_null() {
                return E_POINTER;
            }
            let mut fetched = 0u32;
            let mut idx = self.index.get();
            while fetched < celt && idx < self.formats.len() {
                unsafe {
                    *rgelt.add(fetched as usize) = self.formats[idx];
                }
                fetched += 1;
                idx += 1;
            }
            self.index.set(idx);
            if !pceltfetched.is_null() {
                unsafe {
                    *pceltfetched = fetched;
                }
            }
            if fetched == celt {
                S_OK
            } else {
                S_FALSE
            }
        }

        fn Skip(&self, celt: u32) -> windows::core::Result<()> {
            let next = self.index.get().saturating_add(celt as usize);
            if next <= self.formats.len() {
                self.index.set(next);
                Ok(())
            } else {
                self.index.set(self.formats.len());
                Err(S_FALSE.into())
            }
        }

        fn Reset(&self) -> windows::core::Result<()> {
            self.index.set(0);
            Ok(())
        }

        fn Clone(&self) -> windows::core::Result<IEnumFORMATETC> {
            let cloned = FormatEtcEnumerator {
                formats: self.formats.clone(),
                index: Cell::new(self.index.get()),
            };
            Ok(cloned.into())
        }
    }

    // =========================================================================
    // COM IStream (On-demand remote file reader called by Windows Explorer)
    // =========================================================================
    #[implement(IStream)]
    struct RemoteFileStream {
        offer_id: u64,
        file_index: u32,
        file_size: u64,
        offset: Mutex<u64>,
        fetch_tx: mpsc::UnboundedSender<ChunkFetchRequest>,
    }

    impl ISequentialStream_Impl for RemoteFileStream_Impl {
        fn Read(&self, pv: *mut c_void, cb: u32, pcbread: *mut u32) -> HRESULT {
            if pv.is_null() {
                return E_POINTER;
            }
            if cb == 0 {
                if !pcbread.is_null() {
                    unsafe {
                        *pcbread = 0;
                    }
                }
                return S_OK;
            }

            let cur_offset = *self.offset.lock().unwrap();
            if cur_offset >= self.file_size {
                if !pcbread.is_null() {
                    unsafe {
                        *pcbread = 0;
                    }
                }
                return S_FALSE;
            }

            let want = cb.min(512 * 1024);
            let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
            let req = ChunkFetchRequest {
                offer_id: self.offer_id,
                file_index: self.file_index,
                offset: cur_offset,
                length: want,
                reply_tx,
            };

            if self.fetch_tx.send(req).is_err() {
                return STG_E_READFAULT;
            }

            match reply_rx.recv_timeout(Duration::from_secs(20)) {
                Ok(Ok((bytes, _eof))) => {
                    let copy_len = bytes.len().min(cb as usize);
                    if copy_len > 0 {
                        unsafe {
                            std::ptr::copy_nonoverlapping(
                                bytes.as_ptr(),
                                pv as *mut u8,
                                copy_len,
                            );
                        }
                        let mut off = self.offset.lock().unwrap();
                        *off += copy_len as u64;
                    }
                    if !pcbread.is_null() {
                        unsafe {
                            *pcbread = copy_len as u32;
                        }
                    }
                    if copy_len == 0 {
                        S_FALSE
                    } else {
                        S_OK
                    }
                }
                Ok(Err(e)) => {
                    warn!("RemoteFileStream read error: {}", e);
                    STG_E_READFAULT
                }
                Err(_) => {
                    warn!("RemoteFileStream read timed out");
                    STG_E_READFAULT
                }
            }
        }

        fn Write(&self, _pv: *const c_void, _cb: u32, _pcbwritten: *mut u32) -> HRESULT {
            STG_E_ACCESSDENIED
        }
    }

    impl IStream_Impl for RemoteFileStream_Impl {
        fn Seek(
            &self,
            dlibmove: i64,
            dworigin: STREAM_SEEK,
            plibnewposition: *mut u64,
        ) -> windows::core::Result<()> {
            let mut off = self.offset.lock().unwrap();
            let base: i64 = match dworigin {
                STREAM_SEEK_SET => 0,
                STREAM_SEEK_CUR => *off as i64,
                STREAM_SEEK_END => self.file_size as i64,
                _ => return Err(E_INVALIDARG.into()),
            };
            let next = base.saturating_add(dlibmove).max(0) as u64;
            *off = next;
            if !plibnewposition.is_null() {
                unsafe {
                    *plibnewposition = next;
                }
            }
            Ok(())
        }

        fn SetSize(&self, _libnewsize: u64) -> windows::core::Result<()> {
            Err(STG_E_ACCESSDENIED.into())
        }

        fn CopyTo(
            &self,
            _pstm: Option<&IStream>,
            _cb: u64,
            _pcbread: *mut u64,
            _pcbwritten: *mut u64,
        ) -> windows::core::Result<()> {
            Err(E_NOTIMPL.into())
        }

        fn Commit(&self, _grfcommitflags: &STGC) -> windows::core::Result<()> {
            Ok(())
        }

        fn Revert(&self) -> windows::core::Result<()> {
            Err(E_NOTIMPL.into())
        }

        fn LockRegion(&self, _liboffset: u64, _cb: u64, _dwlocktype: &LOCKTYPE) -> windows::core::Result<()> {
            Err(E_NOTIMPL.into())
        }

        fn UnlockRegion(&self, _liboffset: u64, _cb: u64, _dwlocktype: u32) -> windows::core::Result<()> {
            Err(E_NOTIMPL.into())
        }

        fn Stat(&self, pstatstg: *mut STATSTG, _grfstatflag: &STATFLAG) -> windows::core::Result<()> {
            if pstatstg.is_null() {
                return Err(E_POINTER.into());
            }
            unsafe {
                let stg = &mut *pstatstg;
                *stg = STATSTG::default();
                stg.r#type = STGTY_STREAM.0 as u32;
                stg.cbSize = self.file_size;
            }
            Ok(())
        }

        fn Clone(&self) -> windows::core::Result<IStream> {
            let cur = *self.offset.lock().unwrap();
            let cloned = RemoteFileStream {
                offer_id: self.offer_id,
                file_index: self.file_index,
                file_size: self.file_size,
                offset: Mutex::new(cur),
                fetch_tx: self.fetch_tx.clone(),
            };
            Ok(cloned.into())
        }
    }

    // =========================================================================
    // COM IDataObject (Delayed-rendered virtual files for Windows Explorer)
    // =========================================================================
    #[implement(IDataObject)]
    struct VirtualFilesDataObject {
        offer_id: u64,
        entries: Vec<VirtualFileEntry>,
        fetch_tx: mpsc::UnboundedSender<ChunkFetchRequest>,
        cf_descriptor: u16,
        cf_contents: u16,
    }

    impl VirtualFilesDataObject {
        fn build_file_group_descriptor(&self) -> windows::core::Result<HGLOBAL> {
            let count = self.entries.len();
            // FILEGROUPDESCRIPTORW already includes 1 FILEDESCRIPTORW slot (`fgd: [FILEDESCRIPTORW; 1]`)
            let extra = count.saturating_sub(1);
            let total_bytes =
                size_of::<FILEGROUPDESCRIPTORW>() + extra * size_of::<FILEDESCRIPTORW>();

            unsafe {
                let hmem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total_bytes)?;
                let ptr = GlobalLock(hmem) as *mut FILEGROUPDESCRIPTORW;
                if ptr.is_null() {
                    let _ = GlobalFree(hmem);
                    return Err(E_OUTOFMEMORY.into());
                }

                (*ptr).cItems = count as u32;
                let descs_ptr = (*ptr).fgd.as_mut_ptr();

                for (i, entry) in self.entries.iter().enumerate() {
                    let desc = &mut *descs_ptr.add(i);
                    desc.dwFlags = (FD_ATTRIBUTES.0 | FD_FILESIZE.0 | FD_PROGRESSUI.0) as u32;
                    desc.dwFileAttributes = if entry.is_dir {
                        FILE_ATTRIBUTE_DIRECTORY.0
                    } else {
                        FILE_ATTRIBUTE_NORMAL.0
                    };
                    desc.nFileSizeHigh = (entry.size >> 32) as u32;
                    desc.nFileSizeLow = (entry.size & 0xFFFF_FFFF) as u32;

                    let wide: Vec<u16> = entry.relative_path.encode_utf16().collect();
                    let mut fname = [0u16; 260];
                    let copy_len = wide.len().min(fname.len() - 1);
                    fname[..copy_len].copy_from_slice(&wide[..copy_len]);
                    desc.cFileName = fname;
                }

                let _ = GlobalUnlock(hmem);
                Ok(hmem)
            }
        }
    }

    impl IDataObject_Impl for VirtualFilesDataObject_Impl {
        fn GetData(&self, pformatetcin: *const FORMATETC) -> windows::core::Result<STGMEDIUM> {
            if pformatetcin.is_null() {
                return Err(E_POINTER.into());
            }
            let fmt = unsafe { &*pformatetcin };

            if fmt.cfFormat == self.cf_descriptor && (fmt.tymed & (TYMED_HGLOBAL.0 as u32)) != 0 {
                let hmem = self.build_file_group_descriptor()?;
                return Ok(STGMEDIUM {
                    tymed: TYMED_HGLOBAL.0 as u32,
                    u: STGMEDIUM_0 { hGlobal: hmem },
                    pUnkForRelease: ManuallyDrop::new(None),
                });
            }

            if fmt.cfFormat == self.cf_contents && (fmt.tymed & (TYMED_ISTREAM.0 as u32)) != 0 {
                let idx = fmt.lindex;
                if idx < 0 || (idx as usize) >= self.entries.len() {
                    return Err(E_INVALIDARG.into());
                }
                let entry = &self.entries[idx as usize];
                let stream: IStream = RemoteFileStream {
                    offer_id: self.offer_id,
                    file_index: entry.index,
                    file_size: entry.size,
                    offset: Mutex::new(0),
                    fetch_tx: self.fetch_tx.clone(),
                }
                .into();

                return Ok(STGMEDIUM {
                    tymed: TYMED_ISTREAM.0 as u32,
                    u: STGMEDIUM_0 {
                        pstm: ManuallyDrop::new(Some(stream)),
                    },
                    pUnkForRelease: ManuallyDrop::new(None),
                });
            }

            Err(DV_E_FORMATETC.into())
        }

        fn GetDataHere(
            &self,
            _pformatetc: *const FORMATETC,
            _pmedium: *mut STGMEDIUM,
        ) -> windows::core::Result<()> {
            Err(E_NOTIMPL.into())
        }

        fn QueryGetData(&self, pformatetc: *const FORMATETC) -> HRESULT {
            if pformatetc.is_null() {
                return E_POINTER;
            }
            let fmt = unsafe { &*pformatetc };
            if fmt.cfFormat == self.cf_descriptor && (fmt.tymed & (TYMED_HGLOBAL.0 as u32)) != 0 {
                return S_OK;
            }
            if fmt.cfFormat == self.cf_contents && (fmt.tymed & (TYMED_ISTREAM.0 as u32)) != 0 {
                return S_OK;
            }
            DV_E_FORMATETC
        }

        fn GetCanonicalFormatEtc(
            &self,
            _pformatectin: *const FORMATETC,
            pformatetcout: *mut FORMATETC,
        ) -> HRESULT {
            if !pformatetcout.is_null() {
                unsafe {
                    (*pformatetcout).ptd = std::ptr::null_mut();
                }
            }
            DATA_S_SAMEFORMATETC
        }

        fn SetData(
            &self,
            _pformatetc: *const FORMATETC,
            _pmedium: *const STGMEDIUM,
            _frelease: windows::Win32::Foundation::BOOL,
        ) -> windows::core::Result<()> {
            Err(E_NOTIMPL.into())
        }

        fn EnumFormatEtc(&self, dwdirection: u32) -> windows::core::Result<IEnumFORMATETC> {
            if dwdirection != DATADIR_GET.0 as u32 {
                return Err(E_NOTIMPL.into());
            }
            let formats = vec![
                FORMATETC {
                    cfFormat: self.cf_descriptor,
                    ptd: std::ptr::null_mut(),
                    dwAspect: DVASPECT_CONTENT.0,
                    lindex: -1,
                    tymed: TYMED_HGLOBAL.0 as u32,
                },
                FORMATETC {
                    cfFormat: self.cf_contents,
                    ptd: std::ptr::null_mut(),
                    dwAspect: DVASPECT_CONTENT.0,
                    lindex: -1,
                    tymed: TYMED_ISTREAM.0 as u32,
                },
            ];
            Ok(FormatEtcEnumerator {
                formats,
                index: Cell::new(0),
            }
            .into())
        }

        fn DAdvise(
            &self,
            _pformatetc: *const FORMATETC,
            _advf: u32,
            _padvsink: Option<&windows::Win32::System::Com::IAdviseSink>,
        ) -> windows::core::Result<u32> {
            Err(OLE_E_ADVISENOTSUPPORTED.into())
        }

        fn DUnadvise(&self, _dwconnection: u32) -> windows::core::Result<()> {
            Err(OLE_E_ADVISENOTSUPPORTED.into())
        }

        fn EnumDAdvise(&self) -> windows::core::Result<IEnumSTATDATA> {
            Err(OLE_E_ADVISENOTSUPPORTED.into())
        }
    }

    // =========================================================================
    // STA Clipboard Monitor Thread & Bridge
    // =========================================================================
    struct StaThreadContext {
        offer_store: Arc<Mutex<LocalOfferStore>>,
        outbound_tx: mpsc::UnboundedSender<ClipboardOutbound>,
        fetch_tx: mpsc::UnboundedSender<ChunkFetchRequest>,
        inbound_rx: std::sync::mpsc::Receiver<ClipboardInbound>,
        last_self_seq: u32,
    }

    thread_local! {
        static STA_CTX: std::cell::RefCell<Option<StaThreadContext>> = const { std::cell::RefCell::new(None) };
    }

    fn read_local_clipboard_and_emit(hwnd: HWND, ctx: &mut StaThreadContext) {
        unsafe {
            let seq = GetClipboardSequenceNumber();
            if seq != 0 && seq == ctx.last_self_seq {
                return;
            }
            if OpenClipboard(hwnd).is_err() {
                return;
            }

            if IsClipboardFormatAvailable(CF_HDROP_ID).is_ok() {
                if let Ok(handle) = GetClipboardData(CF_HDROP_ID) {
                    let hdrop = HDROP(handle.0);
                    let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
                    let mut paths = Vec::with_capacity(count as usize);
                    for i in 0..count {
                        let len = DragQueryFileW(hdrop, i, None) as usize;
                        if len > 0 {
                            let mut buf = vec![0u16; len + 1];
                            DragQueryFileW(hdrop, i, Some(&mut buf));
                            let s = String::from_utf16_lossy(&buf[..len]);
                            paths.push(PathBuf::from(s));
                        }
                    }
                    let _ = CloseClipboard();

                    if !paths.is_empty() {
                        let mut store = ctx.offer_store.lock().unwrap();
                        if let Ok((offer_id, entries)) = store.register_paths(&paths) {
                            debug!(
                                "Captured local Ctrl+C files offer {} ({} entries)",
                                offer_id,
                                entries.len()
                            );
                            let _ = ctx
                                .outbound_tx
                                .send(ClipboardOutbound::FilesOffer { offer_id, entries });
                        }
                    }
                    return;
                }
            }

            if IsClipboardFormatAvailable(CF_UNICODETEXT_ID).is_ok() {
                if let Ok(handle) = GetClipboardData(CF_UNICODETEXT_ID) {
                    let ptr = GlobalLock(HGLOBAL(handle.0)) as *const u16;
                    if !ptr.is_null() {
                        let mut len = 0usize;
                        while *ptr.add(len) != 0 && len < 512 * 1024 {
                            len += 1;
                        }
                        let text = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
                        let _ = GlobalUnlock(HGLOBAL(handle.0));
                        let _ = CloseClipboard();

                        if !text.is_empty() {
                            let _ = ctx.outbound_tx.send(ClipboardOutbound::Text(text));
                        }
                        return;
                    }
                }
            }

            let _ = CloseClipboard();
        }
    }

    fn apply_inbound_clipboard(hwnd: HWND, msg: ClipboardInbound, ctx: &mut StaThreadContext) {
        unsafe {
            match msg {
                ClipboardInbound::SetText(text) => {
                    if OpenClipboard(hwnd).is_err() {
                        return;
                    }
                    let _ = EmptyClipboard();
                    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
                    let bytes = wide.len() * 2;
                    if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
                        let ptr = GlobalLock(hmem) as *mut u16;
                        if !ptr.is_null() {
                            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                            let _ = GlobalUnlock(hmem);
                            if SetClipboardData(
                                CF_UNICODETEXT_ID,
                                windows::Win32::Foundation::HANDLE(hmem.0),
                            )
                            .is_err()
                            {
                                let _ = GlobalFree(hmem);
                            }
                        } else {
                            let _ = GlobalFree(hmem);
                        }
                    }
                    let _ = CloseClipboard();
                    ctx.last_self_seq = GetClipboardSequenceNumber();
                }
                ClipboardInbound::SetVirtualFiles { offer_id, entries } => {
                    let data_obj: IDataObject = VirtualFilesDataObject {
                        offer_id,
                        entries,
                        fetch_tx: ctx.fetch_tx.clone(),
                        cf_descriptor: cf_file_descriptor_w(),
                        cf_contents: cf_file_contents(),
                    }
                    .into();

                    if let Err(e) = OleSetClipboard(&data_obj) {
                        warn!("OleSetClipboard failed: {}", e);
                    } else {
                        ctx.last_self_seq = GetClipboardSequenceNumber();
                        debug!("Placed remote virtual files offer {} onto clipboard", offer_id);
                    }
                }
                ClipboardInbound::Shutdown => {
                    let _ = OleSetClipboard(None);
                    PostQuitMessage(0);
                }
            }
        }
    }

    unsafe extern "system" fn clipboard_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_CLIPBOARDUPDATE => {
                STA_CTX.with(|cell| {
                    if let Some(ctx) = cell.borrow_mut().as_mut() {
                        read_local_clipboard_and_emit(hwnd, ctx);
                    }
                });
                LRESULT(0)
            }
            WM_APP_INBOUND => {
                STA_CTX.with(|cell| {
                    if let Some(ctx) = cell.borrow_mut().as_mut() {
                        while let Ok(cmd) = ctx.inbound_rx.try_recv() {
                            apply_inbound_clipboard(hwnd, cmd, ctx);
                        }
                    }
                });
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    pub struct ClipboardBridge {
        hwnd_raw: Arc<AtomicIsize>,
        inbound_tx: std::sync::mpsc::Sender<ClipboardInbound>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl ClipboardBridge {
        pub fn start(
            offer_store: Arc<Mutex<LocalOfferStore>>,
            outbound_tx: mpsc::UnboundedSender<ClipboardOutbound>,
            fetch_tx: mpsc::UnboundedSender<ChunkFetchRequest>,
        ) -> Self {
            let (inbound_tx, inbound_rx) = std::sync::mpsc::channel();
            let hwnd_raw = Arc::new(AtomicIsize::new(0));
            let hwnd_clone = Arc::clone(&hwnd_raw);

            let thread = std::thread::spawn(move || unsafe {
                let _ = OleInitialize(None);
                let hinstance = GetModuleHandleW(None).unwrap_or_default();
                let class_name = w!("DRemoteClipboardListenerClass");
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(clipboard_wnd_proc),
                    hInstance: hinstance.into(),
                    lpszClassName: class_name,
                    ..Default::default()
                };
                let _ = RegisterClassW(&wc);

                let Ok(hwnd) = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class_name,
                    PCWSTR::null(),
                    WINDOW_STYLE(0),
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    None,
                    hinstance,
                    None,
                ) else {
                    OleUninitialize();
                    return;
                };

                hwnd_clone.store(hwnd.0 as isize, Ordering::SeqCst);
                let _ = AddClipboardFormatListener(hwnd);

                STA_CTX.with(|cell| {
                    *cell.borrow_mut() = Some(StaThreadContext {
                        offer_store,
                        outbound_tx,
                        fetch_tx,
                        inbound_rx,
                        last_self_seq: GetClipboardSequenceNumber(),
                    });
                });

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                let _ = RemoveClipboardFormatListener(hwnd);
                let _ = DestroyWindow(hwnd);
                STA_CTX.with(|cell| {
                    *cell.borrow_mut() = None;
                });
                OleUninitialize();
            });

            Self {
                hwnd_raw,
                inbound_tx,
                thread: Some(thread),
            }
        }

        pub fn send_inbound(&self, msg: ClipboardInbound) {
            let _ = self.inbound_tx.send(msg);
            let raw = self.hwnd_raw.load(Ordering::SeqCst);
            if raw != 0 {
                unsafe {
                    let _ = PostMessageW(HWND(raw as *mut c_void), WM_APP_INBOUND, WPARAM(0), LPARAM(0));
                }
            }
        }
    }

    impl Drop for ClipboardBridge {
        fn drop(&mut self) {
            self.send_inbound(ClipboardInbound::Shutdown);
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }
}

#[cfg(windows)]
pub use win_clipboard::ClipboardBridge;
