//! Drop the virtual-files data object on a folder's IDropTarget: the same
//! shell copy engine as Explorer's paste, without touching the clipboard.
#![cfg(windows)]

use sharedesk_clipboard::virtual_files_object;
use sharedesk_core::clip::{FileOpener, RemoteFiles};
use sharedesk_core::transfer::FileEntry;
use std::io::Read;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::HSTRING;
use windows::Win32::Foundation::{HWND, POINTL};
use windows::Win32::System::Ole::{IDropTarget, OleInitialize, DROPEFFECT_COPY};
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

fn pump_until(deadline: Instant, mut done: impl FnMut() -> bool) -> bool {
    let mut msg = MSG::default();
    while Instant::now() < deadline {
        unsafe {
            while PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn shell_copy_engine_pulls_virtual_files() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("trace")
        .with_test_writer()
        .try_init();
    unsafe { OleInitialize(None).unwrap() };
    let big: Vec<u8> = (0..2_000_000u32).map(|i| (i % 239) as u8).collect();
    let opened = Arc::new(AtomicUsize::new(0));
    let obj = virtual_files_object(RemoteFiles {
        from_peer: "peer".into(),
        transfer: 7,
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

    let dest = tempfile::tempdir().unwrap();
    unsafe {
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
    let ok = pump_until(Instant::now() + Duration::from_secs(30), || {
        std::fs::metadata(&big_path)
            .map(|m| m.len() == big.len() as u64)
            .unwrap_or(false)
            && std::fs::read(&note_path)
                .map(|v| v == b"hello")
                .unwrap_or(false)
    });
    assert!(
        ok,
        "files not created; opened={}",
        opened.load(Ordering::SeqCst)
    );
    pump_until(Instant::now() + Duration::from_millis(500), || false);
    assert_eq!(std::fs::read(&big_path).unwrap(), big);
    assert_eq!(opened.load(Ordering::SeqCst), 2);
}
