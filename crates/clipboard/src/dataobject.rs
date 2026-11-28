//! `IDataObject` exposing remote files as virtual files, and the `IStream`
//! that pulls one file's bytes from the peer while Explorer reads it.

use parking_lot::Mutex;
use sharedesk_core::clip::RemoteFiles;
use std::io::Read;
use windows::core::{implement, Error, Result, HRESULT};
use windows::Win32::Foundation::{
    BOOL, E_FAIL, E_NOTIMPL, FILETIME, HGLOBAL, STG_E_INVALIDFUNCTION, S_FALSE, S_OK,
};
use windows::Win32::System::Com::{
    IAdviseSink, IDataObject, IDataObject_Impl, IEnumFORMATETC, IEnumSTATDATA,
    ISequentialStream_Impl, IStream, IStream_Impl, DATADIR_GET, DVASPECT_CONTENT, FORMATETC,
    LOCKTYPE, STATFLAG, STATSTG, STGC, STGMEDIUM, STGMEDIUM_0, STGM_READ, STGTY_STREAM,
    STREAM_SEEK, STREAM_SEEK_CUR, STREAM_SEEK_SET, TYMED_HGLOBAL, TYMED_ISTREAM,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{DROPEFFECT_COPY, DROPEFFECT_MOVE};
use windows::Win32::UI::Shell::{
    SHCreateStdEnumFmtEtc, FD_ATTRIBUTES, FD_FILESIZE, FD_PROGRESSUI, FD_WRITESTIME,
    FILEDESCRIPTORW,
};

const DV_E_FORMATETC: HRESULT = HRESULT(0x8004_0064_u32 as i32);
const DV_E_LINDEX: HRESULT = HRESULT(0x8004_0068_u32 as i32);
const DV_E_TYMED: HRESULT = HRESULT(0x8004_0069_u32 as i32);
const OLE_E_ADVISENOTSUPPORTED: HRESULT = HRESULT(0x8004_0003_u32 as i32);
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
/// `FD_UNICODE`: names are UTF-16 (Vista+).
const FD_UNICODE_FLAG: u32 = 0x8000_0000;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;

/// Registered clipboard format ids used by the data object.
#[derive(Clone, Copy)]
pub struct Formats {
    pub descriptor: u16,
    pub contents: u16,
    pub drop_effect: u16,
}

#[implement(IDataObject)]
pub struct VirtualFiles {
    files: RemoteFiles,
    /// Index into `files.entries` for each descriptor we publish.
    published: Vec<usize>,
    fmt: Formats,
    on_paste: Box<dyn Fn() + Send + Sync>,
}

impl VirtualFiles {
    pub fn new(files: RemoteFiles, fmt: Formats, on_paste: Box<dyn Fn() + Send + Sync>) -> Self {
        let published = files
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| crate::descriptor_name(&e.rel_path).is_some())
            .map(|(i, _)| i)
            .collect();
        Self {
            files,
            published,
            fmt,
            on_paste,
        }
    }

    fn formats(&self) -> [FORMATETC; 3] {
        let f = |cf: u16, tymed| FORMATETC {
            cfFormat: cf,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: tymed as u32,
        };
        [
            f(self.fmt.descriptor, TYMED_HGLOBAL.0),
            f(self.fmt.contents, TYMED_ISTREAM.0),
            f(self.fmt.drop_effect, TYMED_HGLOBAL.0),
        ]
    }

    fn descriptor_bytes(&self) -> Vec<u8> {
        let n = self.published.len();
        let size = std::mem::size_of::<FILEDESCRIPTORW>();
        let mut out = vec![0u8; 4 + n * size];
        out[..4].copy_from_slice(&(n as u32).to_le_bytes());
        for (slot, &idx) in self.published.iter().enumerate() {
            let e = &self.files.entries[idx];
            let name = crate::descriptor_name(&e.rel_path).unwrap_or_default();
            let mut d: FILEDESCRIPTORW = unsafe { std::mem::zeroed() };
            d.dwFlags = (FD_ATTRIBUTES.0 | FD_PROGRESSUI.0) as u32 | FD_UNICODE_FLAG;
            d.dwFileAttributes = if e.is_dir {
                FILE_ATTRIBUTE_DIRECTORY
            } else {
                FILE_ATTRIBUTE_NORMAL
            };
            if !e.is_dir {
                d.dwFlags |= FD_FILESIZE.0 as u32;
                d.nFileSizeHigh = (e.size >> 32) as u32;
                d.nFileSizeLow = e.size as u32;
            }
            if let Some(t) = e.modified {
                d.dwFlags |= FD_WRITESTIME.0 as u32;
                d.ftLastWriteTime = FILETIME {
                    dwLowDateTime: t as u32,
                    dwHighDateTime: (t >> 32) as u32,
                };
            }
            let mut wide: Vec<u16> = name.encode_utf16().collect();
            wide.truncate(259);
            let mut buf = [0u16; 260];
            buf[..wide.len()].copy_from_slice(&wide);
            d.cFileName = buf;
            let bytes: [u8; std::mem::size_of::<FILEDESCRIPTORW>()] =
                unsafe { std::mem::transmute(d) };
            let off = 4 + slot * size;
            out[off..off + size].copy_from_slice(&bytes);
        }
        out
    }
}

pub fn hglobal_from(bytes: &[u8]) -> Result<HGLOBAL> {
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1))?;
        let p = GlobalLock(h) as *mut u8;
        if p.is_null() {
            return Err(E_FAIL.into());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(h);
        Ok(h)
    }
}

fn hglobal_medium(h: HGLOBAL) -> STGMEDIUM {
    STGMEDIUM {
        tymed: TYMED_HGLOBAL.0 as u32,
        u: STGMEDIUM_0 { hGlobal: h },
        pUnkForRelease: std::mem::ManuallyDrop::new(None),
    }
}

impl IDataObject_Impl for VirtualFiles_Impl {
    fn GetData(&self, pformatetcin: *const FORMATETC) -> Result<STGMEDIUM> {
        let f = unsafe { pformatetcin.as_ref() }.ok_or_else(|| Error::from(E_FAIL))?;
        tracing::trace!(
            "GetData cf={} tymed={} lindex={}",
            f.cfFormat,
            f.tymed,
            f.lindex
        );
        if f.cfFormat == self.fmt.descriptor {
            if f.tymed & TYMED_HGLOBAL.0 as u32 == 0 {
                return Err(DV_E_TYMED.into());
            }
            let h = hglobal_from(&self.descriptor_bytes())?;
            return Ok(hglobal_medium(h));
        }
        if f.cfFormat == self.fmt.drop_effect {
            let effect = DROPEFFECT_COPY.0;
            let h = hglobal_from(&effect.to_le_bytes())?;
            return Ok(hglobal_medium(h));
        }
        if f.cfFormat == self.fmt.contents {
            if f.tymed & TYMED_ISTREAM.0 as u32 == 0 {
                return Err(DV_E_TYMED.into());
            }
            let slot = usize::try_from(f.lindex).map_err(|_| Error::from(DV_E_LINDEX))?;
            let idx = *self
                .published
                .get(slot)
                .ok_or_else(|| Error::from(DV_E_LINDEX))?;
            let entry = &self.files.entries[idx];
            if entry.is_dir {
                return Err(DV_E_LINDEX.into());
            }
            (self.on_paste)();
            tracing::info!("paste: streaming {} from peer", entry.rel_path);
            let stream: IStream = RemoteStream {
                state: Mutex::new(StreamState {
                    opener: Some(self.files.opener.clone()),
                    index: idx,
                    reader: None,
                    pos: 0,
                }),
                size: entry.size,
                name: entry.rel_path.clone(),
            }
            .into();
            return Ok(STGMEDIUM {
                tymed: TYMED_ISTREAM.0 as u32,
                u: STGMEDIUM_0 {
                    pstm: std::mem::ManuallyDrop::new(Some(stream)),
                },
                pUnkForRelease: std::mem::ManuallyDrop::new(None),
            });
        }
        Err(DV_E_FORMATETC.into())
    }

    fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn QueryGetData(&self, pformatetc: *const FORMATETC) -> HRESULT {
        let Some(f) = (unsafe { pformatetc.as_ref() }) else {
            return DV_E_FORMATETC;
        };
        tracing::trace!("QueryGetData cf={} tymed={}", f.cfFormat, f.tymed);
        let ok = self
            .formats()
            .iter()
            .any(|x| x.cfFormat == f.cfFormat && (x.tymed & f.tymed) != 0);
        if ok {
            S_OK
        } else {
            DV_E_FORMATETC
        }
    }

    fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, out: *mut FORMATETC) -> HRESULT {
        if let Some(o) = unsafe { out.as_mut() } {
            o.ptd = std::ptr::null_mut();
        }
        E_NOTIMPL
    }

    fn SetData(&self, _: *const FORMATETC, _: *const STGMEDIUM, _: BOOL) -> Result<()> {
        // Explorer reports "Performed DropEffect" / "Paste Succeeded" here;
        // completion is tracked by verified transfers instead.
        Ok(())
    }

    fn EnumFormatEtc(&self, dwdirection: u32) -> Result<IEnumFORMATETC> {
        if dwdirection != DATADIR_GET.0 as u32 {
            return Err(E_NOTIMPL.into());
        }
        unsafe { SHCreateStdEnumFmtEtc(&self.formats()) }
    }

    fn DAdvise(&self, _: *const FORMATETC, _: u32, _: Option<&IAdviseSink>) -> Result<u32> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn DUnadvise(&self, _: u32) -> Result<()> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn EnumDAdvise(&self) -> Result<IEnumSTATDATA> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
}

struct StreamState {
    opener: Option<std::sync::Arc<dyn sharedesk_core::clip::FileOpener>>,
    index: usize,
    reader: Option<Box<dyn Read + Send>>,
    pos: u64,
}

/// Read-only stream over one remote file; opens the network transfer on the
/// first read.
#[implement(IStream)]
struct RemoteStream {
    state: Mutex<StreamState>,
    size: u64,
    name: String,
}

impl ISequentialStream_Impl for RemoteStream_Impl {
    fn Read(&self, pv: *mut core::ffi::c_void, cb: u32, pcbread: *mut u32) -> HRESULT {
        let mut st = self.state.lock();
        if st.reader.is_none() {
            let Some(opener) = st.opener.clone() else {
                return E_FAIL;
            };
            match opener.open(st.index) {
                Ok(r) => st.reader = Some(r),
                Err(e) => {
                    tracing::warn!("cannot open remote {}: {e}", self.name);
                    return E_FAIL;
                }
            }
        }
        let out = unsafe { std::slice::from_raw_parts_mut(pv as *mut u8, cb as usize) };
        let mut filled = 0usize;
        // Fill as much of the buffer as possible; short reads confuse some callers.
        while filled < out.len() {
            let r = st.reader.as_mut().expect("opened above");
            match r.read(&mut out[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) => {
                    tracing::warn!("reading remote {} failed: {e}", self.name);
                    return E_FAIL;
                }
            }
        }
        st.pos += filled as u64;
        if let Some(p) = unsafe { pcbread.as_mut() } {
            *p = filled as u32;
        }
        if filled < cb as usize {
            S_FALSE
        } else {
            S_OK
        }
    }

    fn Write(&self, _: *const core::ffi::c_void, _: u32, _: *mut u32) -> HRESULT {
        STG_E_INVALIDFUNCTION
    }
}

impl IStream_Impl for RemoteStream_Impl {
    fn Seek(&self, dlibmove: i64, dworigin: STREAM_SEEK, plibnewposition: *mut u64) -> Result<()> {
        // Only "where am I" queries are supported: the data is a forward-only
        // network stream.
        let st = self.state.lock();
        let ok = (dworigin == STREAM_SEEK_CUR && dlibmove == 0)
            || (dworigin == STREAM_SEEK_SET && dlibmove as u64 == st.pos);
        if !ok {
            return Err(STG_E_INVALIDFUNCTION.into());
        }
        if let Some(p) = unsafe { plibnewposition.as_mut() } {
            *p = st.pos;
        }
        Ok(())
    }

    fn SetSize(&self, _: u64) -> Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }

    fn CopyTo(&self, _: Option<&IStream>, _: u64, _: *mut u64, _: *mut u64) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Commit(&self, _: &STGC) -> Result<()> {
        Ok(())
    }

    fn Revert(&self) -> Result<()> {
        Ok(())
    }

    fn LockRegion(&self, _: u64, _: u64, _: &LOCKTYPE) -> Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }

    fn UnlockRegion(&self, _: u64, _: u64, _: u32) -> Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }

    fn Stat(&self, pstatstg: *mut STATSTG, _: &STATFLAG) -> Result<()> {
        let s = unsafe { pstatstg.as_mut() }.ok_or_else(|| Error::from(E_FAIL))?;
        *s = STATSTG {
            r#type: STGTY_STREAM.0 as u32,
            cbSize: self.size,
            grfMode: STGM_READ,
            ..Default::default()
        };
        Ok(())
    }

    fn Clone(&self) -> Result<IStream> {
        Err(E_NOTIMPL.into())
    }
}

/// `DROPEFFECT_MOVE` value read from "Preferred DropEffect".
pub const MOVE_EFFECT: u32 = DROPEFFECT_MOVE.0;

#[cfg(test)]
mod tests {
    use super::*;
    use sharedesk_core::clip::FileOpener;
    use sharedesk_core::transfer::FileEntry;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use windows::Win32::System::Memory::GlobalSize;

    struct MemOpener(Vec<Vec<u8>>);
    impl FileOpener for MemOpener {
        fn open(&self, index: usize) -> std::io::Result<Box<dyn Read + Send>> {
            Ok(Box::new(std::io::Cursor::new(self.0[index].clone())))
        }
    }

    const FMT: Formats = Formats {
        descriptor: 0xC100,
        contents: 0xC101,
        drop_effect: 0xC102,
    };

    fn object(pastes: Arc<AtomicUsize>) -> IDataObject {
        let big: Vec<u8> = (0..1_000_000u32).map(|i| (i % 253) as u8).collect();
        let files = RemoteFiles {
            from_peer: "peer".into(),
            transfer: 1,
            entries: vec![
                FileEntry {
                    rel_path: "Docs".into(),
                    is_dir: true,
                    size: 0,
                    modified: None,
                },
                FileEntry {
                    rel_path: "Docs/big.bin".into(),
                    is_dir: false,
                    size: big.len() as u64,
                    modified: Some(133_000_000_000_000_000),
                },
                FileEntry {
                    rel_path: "../evil.txt".into(),
                    is_dir: false,
                    size: 1,
                    modified: None,
                },
            ],
            opener: Arc::new(MemOpener(vec![vec![], big, b"x".to_vec()])),
        };
        VirtualFiles::new(
            files,
            FMT,
            Box::new(move || {
                pastes.fetch_add(1, Ordering::SeqCst);
            }),
        )
        .into()
    }

    fn fmt(cf: u16, tymed: TYMED_like, lindex: i32) -> FORMATETC {
        FORMATETC {
            cfFormat: cf,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex,
            tymed,
        }
    }
    #[allow(non_camel_case_types)]
    type TYMED_like = u32;

    #[test]
    fn descriptor_lists_safe_entries_only() {
        let obj = object(Arc::new(AtomicUsize::new(0)));
        unsafe {
            let m = obj
                .GetData(&fmt(FMT.descriptor, TYMED_HGLOBAL.0 as u32, -1))
                .unwrap();
            let h = m.u.hGlobal;
            let size = GlobalSize(h);
            let p = GlobalLock(h) as *const u8;
            let bytes = std::slice::from_raw_parts(p, size).to_vec();
            let _ = GlobalUnlock(h);
            let count = u32::from_le_bytes(bytes[..4].try_into().unwrap());
            assert_eq!(count, 2, "the ../ entry is dropped");
            let d: FILEDESCRIPTORW = std::ptr::read_unaligned(
                bytes[4 + std::mem::size_of::<FILEDESCRIPTORW>()..].as_ptr()
                    as *const FILEDESCRIPTORW,
            );
            let name = {
                let n = d.cFileName;
                String::from_utf16_lossy(&n[..n.iter().position(|&c| c == 0).unwrap()])
            };
            assert_eq!(name, "Docs\\big.bin");
            assert_eq!({ d.nFileSizeLow }, 1_000_000);
            assert_eq!(
                obj.QueryGetData(&fmt(FMT.contents, TYMED_ISTREAM.0 as u32, 0)),
                S_OK
            );
            assert_eq!(
                obj.QueryGetData(&fmt(1, TYMED_HGLOBAL.0 as u32, -1)),
                DV_E_FORMATETC
            );
        }
    }

    #[test]
    fn file_contents_stream_reads_all_bytes() {
        let pastes = Arc::new(AtomicUsize::new(0));
        let obj = object(pastes.clone());
        unsafe {
            // Directory has no contents.
            assert!(obj
                .GetData(&fmt(FMT.contents, TYMED_ISTREAM.0 as u32, 0))
                .is_err());
            let m = obj
                .GetData(&fmt(FMT.contents, TYMED_ISTREAM.0 as u32, 1))
                .unwrap();
            assert_eq!(pastes.load(Ordering::SeqCst), 1);
            let stream: IStream = (*m.u.pstm).clone().unwrap();
            let mut total = Vec::new();
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let mut n = 0u32;
                let hr = stream.Read(buf.as_mut_ptr() as _, buf.len() as u32, Some(&mut n));
                assert!(hr.is_ok());
                total.extend_from_slice(&buf[..n as usize]);
                if n == 0 {
                    break;
                }
            }
            assert_eq!(total.len(), 1_000_000);
            assert!(total
                .iter()
                .enumerate()
                .all(|(i, &b)| b == (i as u32 % 253) as u8));
            let mut st = STATSTG::default();
            stream
                .Stat(&mut st, windows::Win32::System::Com::STATFLAG_NONAME)
                .unwrap();
            assert_eq!(st.cbSize, 1_000_000);
        }
    }
}
