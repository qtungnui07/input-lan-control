use parking_lot::{Mutex, RwLock};
use sharedesk_core::input::{
    vk, Captured, InputEvent, InputSink, LockKeys, MouseButton, INJECT_MARKER,
};
use sharedesk_core::layout::{Monitor, Rect};
use std::collections::{HashMap, HashSet};
use std::sync::{mpsc, Arc};
use windows::core::{w, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, BOOL, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN,
    MOUSEEVENTF_XUP, MOUSEINPUT, MOUSE_EVENT_FLAGS, VIRTUAL_KEY,
};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateCursor, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetClipCursor, GetCursorInfo, GetCursorPos, GetForegroundWindow, GetMessageW, GetSystemMetrics,
    GetWindowThreadProcessId, PostThreadMessageW, RegisterClassExW, SetCursor, SetCursorPos,
    SetWindowPos, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, CURSORINFO,
    CURSOR_SHOWING, HCURSOR, HC_ACTION, HWND_BOTTOM, HWND_TOPMOST, KBDLLHOOKSTRUCT, LLKHF_EXTENDED,
    LLKHF_INJECTED, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, SM_CXCURSOR, SM_CXVIRTUALSCREEN,
    SM_CYCURSOR, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_HIDEWINDOW,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP,
    WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

/// Called for every captured event; return `true` to swallow it.
pub type HookCallback = Arc<dyn Fn(Captured) -> bool + Send + Sync>;

static CALLBACK: RwLock<Option<HookCallback>> = RwLock::new(None);

/// Make the process per-monitor DPI aware so all coordinates are physical
/// pixels. Call before creating any window.
pub fn set_dpi_aware() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

fn dispatch(ev: Captured) -> bool {
    let cb = CALLBACK.read().clone();
    match cb {
        Some(cb) => cb(ev),
        None => false,
    }
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let ours = info.dwExtraInfo == INJECT_MARKER;
        let injected = info.flags & LLMHF_INJECTED != 0;
        if !(ours && injected) {
            let hi = (info.mouseData >> 16) as u16;
            let ev = match wparam.0 as u32 {
                WM_MOUSEMOVE => Some(Captured::MouseMove {
                    x: info.pt.x,
                    y: info.pt.y,
                }),
                WM_LBUTTONDOWN => Some(btn(MouseButton::Left, true)),
                WM_LBUTTONUP => Some(btn(MouseButton::Left, false)),
                WM_RBUTTONDOWN => Some(btn(MouseButton::Right, true)),
                WM_RBUTTONUP => Some(btn(MouseButton::Right, false)),
                WM_MBUTTONDOWN => Some(btn(MouseButton::Middle, true)),
                WM_MBUTTONUP => Some(btn(MouseButton::Middle, false)),
                WM_XBUTTONDOWN | WM_XBUTTONUP => Some(btn(
                    if hi == 2 {
                        MouseButton::X2
                    } else {
                        MouseButton::X1
                    },
                    wparam.0 as u32 == WM_XBUTTONDOWN,
                )),
                WM_MOUSEWHEEL => Some(Captured::Wheel {
                    delta: i32::from(hi as i16),
                    horizontal: false,
                }),
                WM_MOUSEHWHEEL => Some(Captured::Wheel {
                    delta: i32::from(hi as i16),
                    horizontal: true,
                }),
                _ => None,
            };
            if let Some(ev) = ev {
                if dispatch(ev) {
                    return LRESULT(1);
                }
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

fn btn(button: MouseButton, down: bool) -> Captured {
    Captured::Button { button, down }
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let ours = info.dwExtraInfo == INJECT_MARKER;
        let injected = info.flags.0 & LLKHF_INJECTED.0 != 0;
        if !(ours && injected) {
            let down = match wparam.0 as u32 {
                WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
                WM_KEYUP | WM_SYSKEYUP => Some(false),
                _ => None,
            };
            if let Some(down) = down {
                let ev = Captured::Key {
                    vk: info.vkCode as u16,
                    scan: info.scanCode as u16,
                    extended: info.flags.0 & LLKHF_EXTENDED.0 != 0,
                    down,
                };
                if dispatch(ev) {
                    return LRESULT(1);
                }
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

/// Low-level hooks running on their own thread. Dropping it unhooks.
pub struct HookThread {
    thread_id: u32,
    join: Option<std::thread::JoinHandle<()>>,
}

impl HookThread {
    pub fn start(callback: HookCallback) -> anyhow_like::Result<Self> {
        *CALLBACK.write() = Some(callback);
        let (tx, rx) = std::sync::mpsc::channel();
        let join = std::thread::Builder::new()
            .name("input-hooks".into())
            .spawn(move || unsafe {
                let hmod = GetModuleHandleW(None).unwrap_or_default();
                let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hmod, 0);
                let kbd = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), hmod, 0);
                let ok = mouse.is_ok() && kbd.is_ok();
                let _ = tx.send((GetCurrentThreadId(), ok));
                if ok {
                    let mut msg = MSG::default();
                    while GetMessageW(&mut msg, HWND::default(), 0, 0).0 > 0 {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                if let Ok(h) = mouse {
                    let _ = UnhookWindowsHookEx(h);
                }
                if let Ok(h) = kbd {
                    let _ = UnhookWindowsHookEx(h);
                }
            })
            .map_err(|e| anyhow_like::Error(e.to_string()))?;
        let (thread_id, ok) = rx
            .recv()
            .map_err(|_| anyhow_like::Error("hook thread died".into()))?;
        if !ok {
            return Err(anyhow_like::Error("SetWindowsHookEx failed".into()));
        }
        tracing::info!("low-level input hooks installed");
        Ok(Self {
            thread_id,
            join: Some(join),
        })
    }
}

impl Drop for HookThread {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
        *CALLBACK.write() = None;
    }
}

/// Minimal error type so this crate does not need `anyhow`.
pub mod anyhow_like {
    #[derive(Debug)]
    pub struct Error(pub String);
    impl std::fmt::Display for Error {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(&self.0)
        }
    }
    impl std::error::Error for Error {}
    pub type Result<T> = std::result::Result<T, Error>;
}

// ------------------------------------------------------------------ injection

#[derive(Default)]
struct Held {
    keys: HashMap<u16, (u16, bool)>,
    buttons: HashSet<MouseButton>,
}

/// Replays input with `SendInput`.
pub struct WinSink {
    held: Mutex<Held>,
    cursor: Option<CursorCover>,
}

impl Default for WinSink {
    fn default() -> Self {
        Self::new()
    }
}

impl WinSink {
    pub fn new() -> Self {
        let cursor = CursorCover::start();
        if cursor.is_none() {
            tracing::warn!("cursor cover window unavailable; the parked cursor stays visible");
        }
        Self {
            held: Mutex::new(Held::default()),
            cursor,
        }
    }
}

// ------------------------------------------------------------- cursor hiding
//
// Same trick as Deskflow (MSWindowsDesks::deskLeave): Windows cannot hide the
// cursor for other processes, but the cursor takes the shape of the window
// under it. While control is on another PC the low-level hook keeps the
// cursor parked on one pixel, so a 1x1 top-most window whose class cursor is
// blank, placed exactly there, makes it invisible. Showing it again is just
// hiding the window. Nothing system-wide changes, so a crash cannot leave the
// cursor invisible. The window lives on its own thread with a message loop
// (a window that stops pumping would get the "busy" cursor).

const WM_COVER_SHOW: u32 = WM_APP + 1;
const WM_COVER_HIDE: u32 = WM_APP + 2;

struct CursorCover {
    thread_id: u32,
}

impl CursorCover {
    fn start() -> Option<Self> {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("cursor-cover".into())
            .spawn(move || unsafe { cover_thread(tx) })
            .ok()?;
        rx.recv().ok().flatten().map(|thread_id| Self { thread_id })
    }

    fn post(&self, msg: u32, x: i32, y: i32) {
        unsafe {
            let _ = PostThreadMessageW(
                self.thread_id,
                msg,
                WPARAM(x as isize as usize),
                LPARAM(y as isize),
            );
        }
    }
}

impl Drop for CursorCover {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

unsafe extern "system" fn cover_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    DefWindowProcW(h, msg, w, l)
}

/// Fully transparent cursor: AND mask all ones, XOR mask all zeros.
unsafe fn blank_cursor(hinst: HINSTANCE) -> HCURSOR {
    let w = GetSystemMetrics(SM_CXCURSOR).max(1);
    let h = GetSystemMetrics(SM_CYCURSOR).max(1);
    // Each row is padded to a WORD boundary.
    let bytes = (w as usize).div_ceil(16) * 2 * h as usize;
    let and_mask = vec![0xFFu8; bytes];
    let xor_mask = vec![0u8; bytes];
    CreateCursor(
        hinst,
        0,
        0,
        w,
        h,
        and_mask.as_ptr().cast(),
        xor_mask.as_ptr().cast(),
    )
    .unwrap_or_default()
}

unsafe fn cover_thread(ready: mpsc::Sender<Option<u32>>) {
    let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
    let blank = blank_cursor(hinst);
    let class = w!("ShareDeskCursorCover");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(cover_proc),
        hInstance: hinst,
        hCursor: blank,
        lpszClassName: class,
        ..Default::default()
    };
    RegisterClassExW(&wc);
    let hwnd = CreateWindowExW(
        WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
        class,
        w!(""),
        WS_POPUP,
        0,
        0,
        1,
        1,
        None,
        None,
        hinst,
        None,
    );
    let Ok(hwnd) = hwnd else {
        let _ = ready.send(None);
        return;
    };
    let _ = ready.send(Some(GetCurrentThreadId()));
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, HWND::default(), 0, 0).0 > 0 {
        match msg.message {
            WM_COVER_SHOW => {
                let (x, y) = (msg.wParam.0 as isize as i32, msg.lParam.0 as i32);
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    x,
                    y,
                    1,
                    1,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                // The parked cursor does not move, so no WM_SETCURSOR comes
                // to apply the class cursor: set it now.
                SetCursor(blank);
            }
            WM_COVER_HIDE => {
                let _ = SetWindowPos(
                    hwnd,
                    HWND_BOTTOM,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_HIDEWINDOW,
                );
            }
            _ => {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    let _ = DestroyWindow(hwnd);
}

fn send(inputs: &[INPUT]) {
    unsafe {
        SendInput(inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

fn mouse_input(dx: i32, dy: i32, data: u32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: INJECT_MARKER,
            },
        },
    }
}

fn key_input(code: u16, scan: u16, extended: bool, down: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if scan != 0 {
        flags |= KEYEVENTF_SCANCODE;
    }
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(code),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: INJECT_MARKER,
            },
        },
    }
}

fn button_flags(b: MouseButton, down: bool) -> (MOUSE_EVENT_FLAGS, u32) {
    match (b, down) {
        (MouseButton::Left, true) => (MOUSEEVENTF_LEFTDOWN, 0),
        (MouseButton::Left, false) => (MOUSEEVENTF_LEFTUP, 0),
        (MouseButton::Right, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
        (MouseButton::Right, false) => (MOUSEEVENTF_RIGHTUP, 0),
        (MouseButton::Middle, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
        (MouseButton::Middle, false) => (MOUSEEVENTF_MIDDLEUP, 0),
        (MouseButton::X1, true) => (MOUSEEVENTF_XDOWN, 1),
        (MouseButton::X1, false) => (MOUSEEVENTF_XUP, 1),
        (MouseButton::X2, true) => (MOUSEEVENTF_XDOWN, 2),
        (MouseButton::X2, false) => (MOUSEEVENTF_XUP, 2),
    }
}

/// Convert a virtual-desktop pixel to SendInput's 0..65535 absolute space.
pub fn normalize_abs(x: i32, y: i32, vd: Rect) -> (i32, i32) {
    let w = (vd.width() - 1).max(1) as i64;
    let h = (vd.height() - 1).max(1) as i64;
    let nx = ((x - vd.left).clamp(0, vd.width() - 1) as i64 * 65535 + w / 2) / w;
    let ny = ((y - vd.top).clamp(0, vd.height() - 1) as i64 * 65535 + h / 2) / h;
    (nx as i32, ny as i32)
}

pub fn virtual_desktop() -> Rect {
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        Rect::new(x, y, x + w, y + h)
    }
}

impl InputSink for WinSink {
    fn inject(&self, ev: &InputEvent) {
        match *ev {
            InputEvent::MouseAbs { x, y } => {
                let (nx, ny) = normalize_abs(x, y, virtual_desktop());
                send(&[mouse_input(
                    nx,
                    ny,
                    0,
                    MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                )]);
            }
            InputEvent::MouseRel { dx, dy } => {
                send(&[mouse_input(dx, dy, 0, MOUSEEVENTF_MOVE)]);
            }
            InputEvent::Button { button, down } => {
                {
                    let mut h = self.held.lock();
                    if down {
                        h.buttons.insert(button);
                    } else {
                        h.buttons.remove(&button);
                    }
                }
                let (flags, data) = button_flags(button, down);
                send(&[mouse_input(0, 0, data, flags)]);
            }
            InputEvent::Wheel { delta, horizontal } => {
                let flags = if horizontal {
                    MOUSEEVENTF_HWHEEL
                } else {
                    MOUSEEVENTF_WHEEL
                };
                send(&[mouse_input(0, 0, delta as u32, flags)]);
            }
            InputEvent::Key {
                vk,
                scan,
                extended,
                down,
            } => {
                {
                    let mut h = self.held.lock();
                    if down {
                        h.keys.insert(vk, (scan, extended));
                    } else {
                        h.keys.remove(&vk);
                    }
                }
                send(&[key_input(vk, scan, extended, down)]);
            }
        }
    }

    fn release_all(&self) {
        let (keys, buttons) = {
            let mut h = self.held.lock();
            (
                h.keys.drain().collect::<Vec<_>>(),
                h.buttons.drain().collect::<Vec<_>>(),
            )
        };
        let mut inputs: Vec<INPUT> = keys
            .into_iter()
            .map(|(code, (scan, ext))| key_input(code, scan, ext, false))
            .collect();
        inputs.extend(buttons.into_iter().map(|b| {
            let (f, d) = button_flags(b, false);
            mouse_input(0, 0, d, f)
        }));
        if !inputs.is_empty() {
            tracing::debug!("releasing {} held inputs", inputs.len());
            send(&inputs);
        }
    }

    fn set_lock_keys(&self, want: LockKeys) {
        let have = self.lock_keys();
        let mut inputs = Vec::new();
        let mut toggle = |code: u16, scan: u16, ext: bool| {
            inputs.push(key_input(code, scan, ext, true));
            inputs.push(key_input(code, scan, ext, false));
        };
        if want.caps != have.caps {
            toggle(0x14, 0x3A, false);
        }
        if want.num != have.num {
            toggle(0x90, 0x45, true);
        }
        if want.scroll != have.scroll {
            toggle(vk::SCROLL, 0x46, false);
        }
        if !inputs.is_empty() {
            send(&inputs);
        }
    }

    fn lock_keys(&self) -> LockKeys {
        unsafe {
            LockKeys {
                caps: GetKeyState(0x14) & 1 != 0,
                num: GetKeyState(0x90) & 1 != 0,
                scroll: GetKeyState(i32::from(vk::SCROLL)) & 1 != 0,
            }
        }
    }

    fn warp_cursor(&self, x: i32, y: i32) {
        unsafe {
            let _ = SetCursorPos(x, y);
        }
    }

    fn hide_cursor_at(&self, at: Option<(i32, i32)>) {
        let Some(c) = &self.cursor else { return };
        match at {
            Some((x, y)) => c.post(WM_COVER_SHOW, x, y),
            None => c.post(WM_COVER_HIDE, 0, 0),
        }
    }
}

pub fn cursor_pos() -> (i32, i32) {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

// ------------------------------------------------------------------ monitors

unsafe extern "system" fn monitor_enum(h: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    let out = &mut *(data.0 as *mut Vec<Monitor>);
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(h, &mut info).as_bool() {
        let r = info.rcMonitor;
        let mut dx = 96u32;
        let mut dy = 96u32;
        let _ = GetDpiForMonitor(h, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        out.push(Monitor {
            rect: Rect::new(r.left, r.top, r.right, r.bottom),
            dpi: dx,
            primary: info.dwFlags & 1 != 0,
        });
    }
    BOOL(1)
}

/// All monitors, primary first.
pub fn monitors() -> Vec<Monitor> {
    let mut out: Vec<Monitor> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(monitor_enum),
            LPARAM(&mut out as *mut Vec<Monitor> as isize),
        );
    }
    out.sort_by_key(|m| !m.primary);
    if out.is_empty() {
        let vd = virtual_desktop();
        out.push(Monitor {
            rect: vd,
            dpi: 96,
            primary: true,
        });
    }
    out
}

// ------------------------------------------------------------- game detection

/// Full path of the foreground window's executable.
pub fn foreground_exe() -> Option<String> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let r =
            QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        r.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// Is a game (exclusive/borderless full-screen app or listed exe) in front?
pub fn game_in_foreground(user_games: &[String]) -> bool {
    let shell = unsafe { SHQueryUserNotificationState() }.ok();
    let state = crate::ForegroundState {
        d3d_fullscreen: shell == Some(QUNS_RUNNING_D3D_FULL_SCREEN),
        busy_fullscreen: shell == Some(QUNS_BUSY),
        cursor_captured: cursor_captured(),
    };
    let exe = foreground_exe();
    crate::classify_game(state, exe.as_deref(), user_games)
}

/// Is the system cursor hidden, or confined to part of the desktop?
fn cursor_captured() -> bool {
    unsafe {
        let mut ci = CURSORINFO {
            cbSize: std::mem::size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        let hidden = GetCursorInfo(&mut ci).is_ok()
            && (ci.flags.0 & CURSOR_SHOWING.0 == 0 || ci.hCursor.is_invalid());
        let mut clip = RECT::default();
        let vd = virtual_desktop();
        let clipped = GetClipCursor(&mut clip).is_ok()
            && (clip.left > vd.left
                || clip.top > vd.top
                || clip.right < vd.right
                || clip.bottom < vd.bottom);
        hidden || clipped
    }
}

// ------------------------------------------------------------- MAC addresses

const VIRTUAL_HINTS: &[&str] = &[
    "virtual",
    "vpn",
    "hyper-v",
    "vmware",
    "virtualbox",
    "tap-",
    "loopback",
    "bluetooth",
    "wan miniport",
    "tailscale",
    "zerotier",
    "wireguard",
    "warp",
];

/// MAC addresses of physical Ethernet / Wi-Fi adapters, wired first. Sent to
/// peers so they can wake this machine.
pub fn mac_addresses() -> Vec<[u8; 6]> {
    use windows::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211,
        IP_ADAPTER_ADDRESSES_LH,
    };
    let mut size = 32 * 1024u32;
    let mut buf: Vec<u64> = vec![0; size as usize / 8];
    let mut wired = Vec::new();
    let mut wifi = Vec::new();
    unsafe {
        let mut rc = GetAdaptersAddresses(
            0,
            GAA_FLAG_SKIP_ANYCAST,
            None,
            Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
            &mut size,
        );
        if rc == 111 {
            // ERROR_BUFFER_OVERFLOW: retry with the size Windows asked for.
            buf = vec![0; size as usize / 8 + 1];
            rc = GetAdaptersAddresses(
                0,
                GAA_FLAG_SKIP_ANYCAST,
                None,
                Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
                &mut size,
            );
        }
        if rc != 0 {
            return Vec::new();
        }
        let mut cur = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !cur.is_null() {
            let a = &*cur;
            cur = a.Next;
            if a.PhysicalAddressLength != 6 {
                continue;
            }
            let desc = a
                .Description
                .to_string()
                .unwrap_or_default()
                .to_ascii_lowercase();
            if VIRTUAL_HINTS.iter().any(|h| desc.contains(h)) {
                continue;
            }
            let mut mac = [0u8; 6];
            mac.copy_from_slice(&a.PhysicalAddress[..6]);
            if mac == [0; 6] {
                continue;
            }
            match a.IfType {
                IF_TYPE_ETHERNET_CSMACD => wired.push(mac),
                IF_TYPE_IEEE80211 => wifi.push(mac),
                _ => {}
            }
        }
    }
    wired.extend(wifi);
    wired.dedup();
    wired
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_listing_does_not_crash() {
        for m in mac_addresses() {
            assert_ne!(m, [0; 6]);
        }
    }

    #[test]
    fn absolute_normalization_covers_full_range() {
        let vd = Rect::new(-1920, 0, 1920, 1080);
        assert_eq!(normalize_abs(-1920, 0, vd), (0, 0));
        assert_eq!(normalize_abs(1919, 1079, vd), (65535, 65535));
        assert_eq!(normalize_abs(5000, -5, vd), (65535, 0), "clamped");
        let (mx, _) = normalize_abs(0, 0, vd);
        assert!((mx - 32776).abs() < 20);
    }

    #[test]
    fn enumerates_at_least_one_monitor() {
        let m = monitors();
        assert!(!m.is_empty());
        assert!(m[0].rect.width() > 0);
    }
}
