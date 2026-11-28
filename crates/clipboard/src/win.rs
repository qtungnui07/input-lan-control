use crate::dataobject::{hglobal_from, Formats, VirtualFiles, MOVE_EFFECT};
use sharedesk_core::clip::{ClipContent, ClipboardSink, RemoteFiles};
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, EmptyClipboard, GetClipboardData,
    GetClipboardOwner, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
    RemoveClipboardFormatListener, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{
    OleFlushClipboard, OleInitialize, OleSetClipboard, OleUninitialize,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowThreadProcessId, PostMessageW, PostQuitMessage, RegisterClassW, TranslateMessage,
    HWND_MESSAGE, MSG, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLIPBOARDUPDATE, WM_DESTROY,
    WNDCLASSW,
};

const CF_TEXT_UNICODE: u32 = 13;
const CF_HDROP: u32 = 15;
const CF_DIB: u32 = 8;
const WM_COMMAND_READY: u32 = WM_APP + 1;
const WM_STOP: u32 = WM_APP + 2;

/// A local clipboard change worth sending to peers.
#[derive(Debug, Clone)]
pub enum LocalClip {
    Content(ClipContent),
    Files { paths: Vec<PathBuf>, cut: bool },
}

pub type ChangeCallback = Arc<dyn Fn(LocalClip) + Send + Sync>;

enum Command {
    SetContent(ClipContent),
    SetFiles(RemoteFiles),
}

struct ThreadState {
    hwnd: HWND,
    formats: Formats,
    html: u32,
    on_change: ChangeCallback,
    on_paste: Arc<dyn Fn(String) + Send + Sync>,
    commands: mpsc::Receiver<Command>,
    /// Keeps the current virtual-files object alive.
    current: Option<IDataObject>,
}

thread_local! {
    static STATE: std::cell::RefCell<Option<ThreadState>> = const { std::cell::RefCell::new(None) };
}

/// Running clipboard service. Implements [`ClipboardSink`] for the engine.
pub struct ClipboardService {
    hwnd: isize,
    tx: parking_lot::Mutex<mpsc::Sender<Command>>,
    join: parking_lot::Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl ClipboardService {
    /// `on_change`: local clipboard changed. `on_paste(from_peer)`: Explorer
    /// started pulling remote files (for UI feedback).
    pub fn start(
        on_change: ChangeCallback,
        on_paste: Arc<dyn Fn(String) + Send + Sync>,
    ) -> anyhow::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let join = std::thread::Builder::new()
            .name("clipboard".into())
            .spawn(move || unsafe { thread_main(on_change, on_paste, rx, ready_tx) })?;
        let hwnd = ready_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| anyhow::anyhow!("clipboard thread did not start"))??;
        Ok(Self {
            hwnd,
            tx: parking_lot::Mutex::new(tx),
            join: parking_lot::Mutex::new(Some(join)),
        })
    }

    fn post(&self, c: Command) {
        if self.tx.lock().send(c).is_ok() {
            unsafe {
                let _ = PostMessageW(HWND(self.hwnd as _), WM_COMMAND_READY, WPARAM(0), LPARAM(0));
            }
        }
    }
}

impl Drop for ClipboardService {
    fn drop(&mut self) {
        unsafe {
            let _ = PostMessageW(HWND(self.hwnd as _), WM_STOP, WPARAM(0), LPARAM(0));
        }
        if let Some(j) = self.join.lock().take() {
            let _ = j.join();
        }
    }
}

impl ClipboardSink for ClipboardService {
    fn set_content(&self, content: ClipContent) {
        self.post(Command::SetContent(content));
    }
    fn set_files(&self, files: RemoteFiles) {
        self.post(Command::SetFiles(files));
    }
}

unsafe fn thread_main(
    on_change: ChangeCallback,
    on_paste: Arc<dyn Fn(String) + Send + Sync>,
    commands: mpsc::Receiver<Command>,
    ready: mpsc::Sender<anyhow::Result<isize>>,
) {
    if let Err(e) = OleInitialize(None) {
        let _ = ready.send(Err(anyhow::anyhow!("OleInitialize failed: {e}")));
        return;
    }
    let hinst = GetModuleHandleW(None).unwrap_or_default();
    let class = w!("ShareDeskClipboard");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        hInstance: hinst.into(),
        lpszClassName: class,
        ..Default::default()
    };
    RegisterClassW(&wc);
    let hwnd = match CreateWindowExW(
        WINDOW_EX_STYLE(0),
        class,
        w!("ShareDesk clipboard"),
        WINDOW_STYLE(0),
        0,
        0,
        0,
        0,
        HWND_MESSAGE,
        None,
        hinst,
        None,
    ) {
        Ok(h) => h,
        Err(e) => {
            let _ = ready.send(Err(anyhow::anyhow!("CreateWindowEx failed: {e}")));
            return;
        }
    };
    let reg = |name: PCWSTR| RegisterClipboardFormatW(name) as u16;
    let formats = Formats {
        descriptor: reg(w!("FileGroupDescriptorW")),
        contents: reg(w!("FileContents")),
        drop_effect: reg(w!("Preferred DropEffect")),
    };
    let html = RegisterClipboardFormatW(w!("HTML Format"));
    STATE.with(|s| {
        *s.borrow_mut() = Some(ThreadState {
            hwnd,
            formats,
            html,
            on_change,
            on_paste,
            commands,
            current: None,
        })
    });
    if let Err(e) = AddClipboardFormatListener(hwnd) {
        tracing::warn!("AddClipboardFormatListener failed: {e}");
    }
    let _ = ready.send(Ok(hwnd.0 as isize));
    tracing::info!("clipboard listener running");

    let mut msg = MSG::default();
    while GetMessageW(&mut msg, HWND::default(), 0, 0).0 > 0 {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    let _ = RemoveClipboardFormatListener(hwnd);
    // Keep remote files pasteable after exit only if data was rendered;
    // otherwise clear our object so Explorer does not call a dead process.
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            if st.current.take().is_some() {
                let _ = OleFlushClipboard();
            }
        }
    });
    let _ = DestroyWindow(hwnd);
    OleUninitialize();
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CLIPBOARDUPDATE => {
            on_clipboard_update();
            LRESULT(0)
        }
        WM_COMMAND_READY => {
            run_commands();
            LRESULT(0)
        }
        WM_STOP | WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Is the current clipboard owner a window of this process (i.e. we wrote it)?
unsafe fn owned_by_us() -> bool {
    match GetClipboardOwner() {
        Ok(owner) if !owner.0.is_null() => {
            let mut pid = 0u32;
            GetWindowThreadProcessId(owner, Some(&mut pid));
            pid == GetCurrentProcessId()
        }
        _ => false,
    }
}

unsafe fn open_clipboard(hwnd: HWND) -> bool {
    // Another app may hold the clipboard briefly.
    for _ in 0..10 {
        if OpenClipboard(hwnd).is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

unsafe fn global_bytes(h: HANDLE) -> Option<Vec<u8>> {
    let g = HGLOBAL(h.0);
    let size = GlobalSize(g);
    let p = GlobalLock(g) as *const u8;
    if p.is_null() {
        return None;
    }
    let v = std::slice::from_raw_parts(p, size).to_vec();
    let _ = GlobalUnlock(g);
    Some(v)
}

unsafe fn read_local(st: &ThreadState) -> Option<LocalClip> {
    if !open_clipboard(st.hwnd) {
        return None;
    }
    let result = (|| {
        if IsClipboardFormatAvailable(CF_HDROP).is_ok() {
            let h = GetClipboardData(CF_HDROP).ok()?;
            let hdrop = HDROP(h.0);
            let n = DragQueryFileW(hdrop, u32::MAX, None);
            let mut paths = Vec::new();
            for i in 0..n {
                let len = DragQueryFileW(hdrop, i, None) as usize;
                let mut buf = vec![0u16; len + 1];
                DragQueryFileW(hdrop, i, Some(&mut buf));
                paths.push(PathBuf::from(String::from_utf16_lossy(&buf[..len])));
            }
            let cut = IsClipboardFormatAvailable(u32::from(st.formats.drop_effect)).is_ok()
                && GetClipboardData(u32::from(st.formats.drop_effect))
                    .ok()
                    .and_then(|h| global_bytes(h))
                    .and_then(|b| {
                        b.get(..4)
                            .map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]))
                    })
                    .is_some_and(|e| e & MOVE_EFFECT != 0);
            return Some(LocalClip::Files { paths, cut });
        }
        let text = if IsClipboardFormatAvailable(CF_TEXT_UNICODE).is_ok() {
            GetClipboardData(CF_TEXT_UNICODE)
                .ok()
                .and_then(|h| global_bytes(h))
                .map(|b| {
                    let wide: Vec<u16> = b
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|c| u16::from_le_bytes(*c))
                        .take_while(|&c| c != 0)
                        .collect();
                    String::from_utf16_lossy(&wide)
                })
        } else {
            None
        };
        let html = if st.html != 0 && IsClipboardFormatAvailable(st.html).is_ok() {
            GetClipboardData(st.html)
                .ok()
                .and_then(|h| global_bytes(h))
                .map(|b| {
                    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
                    String::from_utf8_lossy(&b[..end]).into_owned()
                })
        } else {
            None
        };
        match (text, html) {
            (Some(text), Some(html)) => {
                return Some(LocalClip::Content(ClipContent::Html { html, text }))
            }
            (Some(text), None) => return Some(LocalClip::Content(ClipContent::Text(text))),
            _ => {}
        }
        if IsClipboardFormatAvailable(CF_DIB).is_ok() {
            let dib = GetClipboardData(CF_DIB)
                .ok()
                .and_then(|h| global_bytes(h))?;
            return Some(LocalClip::Content(ClipContent::Image { dib }));
        }
        None
    })();
    let _ = CloseClipboard();
    result
}

unsafe fn on_clipboard_update() {
    if owned_by_us() {
        return; // our own write (content from a peer)
    }
    let found = STATE.with(|s| {
        let s = s.borrow();
        let st = s.as_ref()?;
        Some((read_local(st)?, st.on_change.clone()))
    });
    if let Some((clip, cb)) = found {
        // The previous virtual-files object is no longer on the clipboard.
        STATE.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                st.current = None;
            }
        });
        cb(clip);
    }
}

unsafe fn run_commands() {
    loop {
        let next = STATE.with(|s| {
            s.borrow()
                .as_ref()
                .and_then(|st| st.commands.try_recv().ok())
        });
        let Some(cmd) = next else { break };
        match cmd {
            Command::SetContent(c) => write_content(c),
            Command::SetFiles(f) => write_files(f),
        }
    }
}

unsafe fn write_content(c: ClipContent) {
    let (hwnd, html_fmt) = STATE.with(|s| {
        let s = s.borrow();
        let st = s.as_ref().expect("state");
        (st.hwnd, st.html)
    });
    if !open_clipboard(hwnd) {
        tracing::warn!("clipboard busy, dropping incoming {}", c.kind());
        return;
    }
    let _ = EmptyClipboard();
    let set = |fmt: u32, bytes: &[u8]| {
        if let Ok(h) = hglobal_from(bytes) {
            // On success the system owns the memory.
            let _ = SetClipboardData(fmt, HANDLE(h.0));
        }
    };
    let utf16z = |t: &str| -> Vec<u8> {
        t.encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(|c| c.to_le_bytes())
            .collect()
    };
    match &c {
        ClipContent::Text(t) => set(CF_TEXT_UNICODE, &utf16z(t)),
        ClipContent::Html { html, text } => {
            set(CF_TEXT_UNICODE, &utf16z(text));
            let mut b = html.as_bytes().to_vec();
            b.push(0);
            set(html_fmt, &b);
        }
        ClipContent::Image { dib } => set(CF_DIB, dib),
    }
    let _ = CloseClipboard();
    STATE.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.current = None;
        }
    });
    tracing::debug!("clipboard set from peer ({})", c.kind());
}

/// Build the virtual-files data object without touching the clipboard
/// (used by tests that drop it on a folder). Call on an OLE-initialized thread.
pub fn virtual_files_object(files: RemoteFiles) -> IDataObject {
    unsafe {
        let reg = |name: PCWSTR| RegisterClipboardFormatW(name) as u16;
        let formats = Formats {
            descriptor: reg(w!("FileGroupDescriptorW")),
            contents: reg(w!("FileContents")),
            drop_effect: reg(w!("Preferred DropEffect")),
        };
        VirtualFiles::new(files, formats, Box::new(|| {})).into()
    }
}

unsafe fn write_files(files: RemoteFiles) {
    let (formats, on_paste) = STATE.with(|s| {
        let s = s.borrow();
        let st = s.as_ref().expect("state");
        (st.formats, st.on_paste.clone())
    });
    let peer = files.from_peer.clone();
    let count = files.entries.len();
    let obj: IDataObject =
        VirtualFiles::new(files, formats, Box::new(move || on_paste(peer.clone()))).into();
    match OleSetClipboard(&obj) {
        Ok(()) => {
            tracing::info!("{count} remote entries ready to paste");
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.current = Some(obj);
                }
            });
        }
        Err(e) => tracing::warn!("OleSetClipboard failed: {e}"),
    }
}
