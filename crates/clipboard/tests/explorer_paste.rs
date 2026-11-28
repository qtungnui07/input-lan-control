//! Full paste path through the real system clipboard: ClipboardService puts
//! the virtual files on the clipboard, then we do what Explorer's Paste does —
//! `OleGetClipboard` + the folder's `IDropTarget::Drop`.
//!
//! Ignored by default because it replaces the user's clipboard. Run with:
//! `cargo test -p sharedesk-clipboard --test explorer_paste -- --ignored`
#![cfg(windows)]

use sharedesk_clipboard::ClipboardService;
use sharedesk_core::clip::{ClipboardSink, FileOpener, RemoteFiles};
use sharedesk_core::transfer::FileEntry;
use std::io::Read;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::HSTRING;
use windows::Win32::Foundation::{HWND, POINTL};
use windows::Win32::System::Ole::{IDropTarget, OleGetClipboard, OleInitialize, DROPEFFECT_COPY};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{BHID_SFUIObject, IShellItem, SHCreateItemFromParsingName};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
};

struct CountingOpener {
    data: Vec<Vec<u8>>,
    opened: Arc<AtomicUsize>,
}

impl FileOpener for CountingOpener {
    fn open(&self, index: usize) -> std::io::Result<Box<dyn Read + Send>> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(std::io::Cursor::new(self.data[index].clone())))
    }
}

#[test]
#[ignore = "replaces the system clipboard"]
fn paste_from_clipboard_into_folder() {
    unsafe { OleInitialize(None).unwrap() };
    let svc = ClipboardService::start(Arc::new(|_| {}), Arc::new(|_| {})).unwrap();
    let big: Vec<u8> = (0..3_000_000u32).map(|i| (i % 241) as u8).collect();
    let opened = Arc::new(AtomicUsize::new(0));
    svc.set_files(RemoteFiles {
        from_peer: "peer".into(),
        transfer: 42,
        entries: vec![
            FileEntry {
                rel_path: "Pasted".into(),
                is_dir: true,
                size: 0,
                modified: None,
            },
            FileEntry {
                rel_path: "Pasted/big.bin".into(),
                is_dir: false,
                size: big.len() as u64,
                modified: None,
            },
            FileEntry {
                rel_path: "Pasted/note.txt".into(),
                is_dir: false,
                size: 5,
                modified: None,
            },
        ],
        opener: Arc::new(CountingOpener {
            data: vec![vec![], big.clone(), b"hello".to_vec()],
            opened: opened.clone(),
        }),
    });
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        opened.load(Ordering::SeqCst),
        0,
        "nothing is transferred before paste"
    );

    let dest = tempfile::tempdir().unwrap();
    unsafe {
        let obj = OleGetClipboard().unwrap();
        let item: IShellItem =
            SHCreateItemFromParsingName(&HSTRING::from(dest.path().as_os_str()), None).unwrap();
        let target: IDropTarget = item.BindToHandler(None, &BHID_SFUIObject).unwrap();
        let mut effect = DROPEFFECT_COPY;
        target
            .DragEnter(&obj, MODIFIERKEYS_FLAGS(1), POINTL::default(), &mut effect)
            .unwrap();
        effect = DROPEFFECT_COPY;
        target
            .Drop(&obj, MODIFIERKEYS_FLAGS(0), POINTL::default(), &mut effect)
            .unwrap();
    }
    let big_path = dest.path().join("Pasted").join("big.bin");
    let note_path = dest.path().join("Pasted").join("note.txt");
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut msg = MSG::default();
    loop {
        unsafe {
            while PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let done = std::fs::metadata(&big_path)
            .map(|m| m.len() == big.len() as u64)
            .unwrap_or(false)
            && std::fs::read(&note_path)
                .map(|v| v == b"hello")
                .unwrap_or(false);
        if done {
            break;
        }
        assert!(Instant::now() < deadline, "paste did not complete");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(std::fs::read(&big_path).unwrap(), big);
    assert_eq!(
        opened.load(Ordering::SeqCst),
        2,
        "each file pulled once, on paste"
    );
    drop(svc);
}
