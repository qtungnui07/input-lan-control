//! Platform-neutral input types shared by capture, the controller and injection.

use serde::{Deserialize, Serialize};

/// Marker put in `dwExtraInfo` of every event ShareDesk injects, so our own
/// hooks can ignore them ("SHDS").
pub const INJECT_MARKER: usize = 0x5348_4453;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

/// An event to replay on the controlled machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputEvent {
    /// Absolute position in the target's virtual-desktop pixels.
    MouseAbs {
        x: i32,
        y: i32,
    },
    /// Relative motion (game mode).
    MouseRel {
        dx: i32,
        dy: i32,
    },
    Button {
        button: MouseButton,
        down: bool,
    },
    /// Wheel delta in WHEEL_DELTA units (120 per notch).
    Wheel {
        delta: i32,
        horizontal: bool,
    },
    /// Keyboard event; replayed by scan code so the target's layout applies.
    Key {
        vk: u16,
        scan: u16,
        extended: bool,
        down: bool,
    },
}

/// Raw event coming from the local low-level hooks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Captured {
    /// Cursor position the OS is about to apply (may lie past the screen edge).
    MouseMove {
        x: i32,
        y: i32,
    },
    Button {
        button: MouseButton,
        down: bool,
    },
    Wheel {
        delta: i32,
        horizontal: bool,
    },
    Key {
        vk: u16,
        scan: u16,
        extended: bool,
        down: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LockKeys {
    pub caps: bool,
    pub num: bool,
    pub scroll: bool,
}

/// Replays input on this machine. Implemented with `SendInput` on Windows and
/// by a recorder in tests.
pub trait InputSink: Send + Sync {
    fn inject(&self, ev: &InputEvent);
    /// Release every key/button this sink pressed and has not released yet.
    fn release_all(&self);
    /// Make local Caps/Num/Scroll lock match `want`.
    fn set_lock_keys(&self, want: LockKeys);
    /// Current local lock-key state.
    fn lock_keys(&self) -> LockKeys;
    /// Move the local cursor without generating input (controller parking).
    fn warp_cursor(&self, _x: i32, _y: i32) {}
    /// Hide the local cursor, parked at `Some((x, y))`, while another PC is
    /// being controlled, so it does not sit (and jump) on this screen;
    /// `None` shows it again.
    fn hide_cursor_at(&self, _at: Option<(i32, i32)>) {}
}

/// Sink that drops everything (headless / tests).
#[derive(Default)]
pub struct NullSink;

impl InputSink for NullSink {
    fn inject(&self, _: &InputEvent) {}
    fn release_all(&self) {}
    fn set_lock_keys(&self, _: LockKeys) {}
    fn lock_keys(&self) -> LockKeys {
        LockKeys::default()
    }
}

/// Windows virtual-key codes used by the controller.
pub mod vk {
    pub const BACK: u16 = 0x08;
    pub const TAB: u16 = 0x09;
    pub const RETURN: u16 = 0x0D;
    pub const SHIFT: u16 = 0x10;
    pub const CONTROL: u16 = 0x11;
    pub const MENU: u16 = 0x12;
    pub const PAUSE: u16 = 0x13;
    pub const ESCAPE: u16 = 0x1B;
    pub const SPACE: u16 = 0x20;
    pub const PRIOR: u16 = 0x21;
    pub const NEXT: u16 = 0x22;
    pub const END: u16 = 0x23;
    pub const HOME: u16 = 0x24;
    pub const LEFT: u16 = 0x25;
    pub const UP: u16 = 0x26;
    pub const RIGHT: u16 = 0x27;
    pub const DOWN: u16 = 0x28;
    pub const INSERT: u16 = 0x2D;
    pub const DELETE: u16 = 0x2E;
    pub const LWIN: u16 = 0x5B;
    pub const RWIN: u16 = 0x5C;
    pub const F1: u16 = 0x70;
    pub const SCROLL: u16 = 0x91;
    pub const LSHIFT: u16 = 0xA0;
    pub const RSHIFT: u16 = 0xA1;
    pub const LCONTROL: u16 = 0xA2;
    pub const RCONTROL: u16 = 0xA3;
    pub const LMENU: u16 = 0xA4;
    pub const RMENU: u16 = 0xA5;
}
