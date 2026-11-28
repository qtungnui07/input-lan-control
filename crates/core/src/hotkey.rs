//! Hotkey parsing ("Ctrl+Alt+Home") and modifier tracking.

use crate::input::vk;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Logical modifier set (left/right merged).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

impl Mods {
    pub fn is_empty(&self) -> bool {
        !(self.ctrl || self.alt || self.shift || self.win)
    }
}

/// Tracks left and right modifier keys separately so releasing one side does
/// not clear the other.
#[derive(Debug, Clone, Copy, Default)]
pub struct ModState {
    lctrl: bool,
    rctrl: bool,
    lalt: bool,
    ralt: bool,
    lshift: bool,
    rshift: bool,
    lwin: bool,
    rwin: bool,
}

impl ModState {
    pub fn update(&mut self, code: u16, down: bool) {
        let slot = match code {
            vk::LCONTROL | vk::CONTROL => &mut self.lctrl,
            vk::RCONTROL => &mut self.rctrl,
            vk::LMENU | vk::MENU => &mut self.lalt,
            vk::RMENU => &mut self.ralt,
            vk::LSHIFT | vk::SHIFT => &mut self.lshift,
            vk::RSHIFT => &mut self.rshift,
            vk::LWIN => &mut self.lwin,
            vk::RWIN => &mut self.rwin,
            _ => return,
        };
        *slot = down;
    }

    pub fn mods(&self) -> Mods {
        Mods {
            ctrl: self.lctrl || self.rctrl,
            alt: self.lalt || self.ralt,
            shift: self.lshift || self.rshift,
            win: self.lwin || self.rwin,
        }
    }
}

pub fn is_modifier(code: u16) -> bool {
    matches!(
        code,
        vk::SHIFT
            | vk::CONTROL
            | vk::MENU
            | vk::LSHIFT
            | vk::RSHIFT
            | vk::LCONTROL
            | vk::RCONTROL
            | vk::LMENU
            | vk::RMENU
            | vk::LWIN
            | vk::RWIN
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Hotkey {
    pub mods: Mods,
    pub vk: u16,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum HotkeyError {
    #[error("unknown key name `{0}`")]
    UnknownKey(String),
    #[error("hotkey needs exactly one non-modifier key")]
    NoKey,
    #[error("hotkey needs at least one modifier")]
    NoModifier,
}

const NAMED: &[(&str, u16)] = &[
    ("Left", vk::LEFT),
    ("Right", vk::RIGHT),
    ("Up", vk::UP),
    ("Down", vk::DOWN),
    ("Home", vk::HOME),
    ("End", vk::END),
    ("PageUp", vk::PRIOR),
    ("PageDown", vk::NEXT),
    ("Insert", vk::INSERT),
    ("Delete", vk::DELETE),
    ("Space", vk::SPACE),
    ("Tab", vk::TAB),
    ("Esc", vk::ESCAPE),
    ("Enter", vk::RETURN),
    ("Backspace", vk::BACK),
    ("Pause", vk::PAUSE),
    ("ScrollLock", vk::SCROLL),
];

fn key_from_name(name: &str) -> Option<u16> {
    if let Some((_, v)) = NAMED.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
        return Some(*v);
    }
    let up = name.to_ascii_uppercase();
    let b = up.as_bytes();
    if b.len() == 1 && (b[0].is_ascii_uppercase() || b[0].is_ascii_digit()) {
        return Some(u16::from(b[0]));
    }
    if let Some(n) = up.strip_prefix('F').and_then(|n| n.parse::<u16>().ok()) {
        if (1..=24).contains(&n) {
            return Some(vk::F1 + n - 1);
        }
    }
    None
}

fn key_name(code: u16) -> String {
    if let Some((n, _)) = NAMED.iter().find(|(_, v)| *v == code) {
        return (*n).to_string();
    }
    if (u16::from(b'A')..=u16::from(b'Z')).contains(&code)
        || (u16::from(b'0')..=u16::from(b'9')).contains(&code)
    {
        return char::from(code as u8).to_string();
    }
    if (vk::F1..vk::F1 + 24).contains(&code) {
        return format!("F{}", code - vk::F1 + 1);
    }
    format!("0x{code:02X}")
}

impl Hotkey {
    pub fn parse(s: &str) -> Result<Self, HotkeyError> {
        let mut mods = Mods::default();
        let mut key = None;
        for part in s.split('+').map(str::trim).filter(|p| !p.is_empty()) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => mods.ctrl = true,
                "alt" => mods.alt = true,
                "shift" => mods.shift = true,
                "win" | "super" => mods.win = true,
                _ => {
                    if key.is_some() {
                        return Err(HotkeyError::NoKey);
                    }
                    key = Some(
                        key_from_name(part).ok_or_else(|| HotkeyError::UnknownKey(part.into()))?,
                    );
                }
            }
        }
        let vk = key.ok_or(HotkeyError::NoKey)?;
        if mods.is_empty() {
            return Err(HotkeyError::NoModifier);
        }
        Ok(Self { mods, vk })
    }

    /// `mods` is the modifier state *before* this key went down.
    pub fn matches(&self, code: u16, mods: Mods) -> bool {
        code == self.vk && mods == self.mods
    }
}

/// Parse a modifier-only combination such as `"Ctrl+Alt"`.
pub fn parse_mods(s: &str) -> Result<Mods, HotkeyError> {
    let mut mods = Mods::default();
    for part in s.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods.ctrl = true,
            "alt" => mods.alt = true,
            "shift" => mods.shift = true,
            "win" | "super" => mods.win = true,
            other => return Err(HotkeyError::UnknownKey(other.into())),
        }
    }
    if mods.is_empty() {
        return Err(HotkeyError::NoModifier);
    }
    Ok(mods)
}

impl fmt::Display for Mods {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.win {
            parts.push("Win");
        }
        f.write_str(&parts.join("+"))
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}+{}", self.mods, key_name(self.vk))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_display_round_trip() {
        for s in [
            "Ctrl+Alt+Home",
            "Ctrl+Alt+G",
            "Ctrl+Shift+F12",
            "Alt+Win+Right",
            "Ctrl+7",
        ] {
            assert_eq!(Hotkey::parse(s).unwrap().to_string(), s);
        }
        assert_eq!(Hotkey::parse("ctrl + alt + g").unwrap().vk, u16::from(b'G'));
    }

    #[test]
    fn rejects_bad_hotkeys() {
        assert_eq!(Hotkey::parse("G"), Err(HotkeyError::NoModifier));
        assert_eq!(Hotkey::parse("Ctrl+Alt"), Err(HotkeyError::NoKey));
        assert!(matches!(
            Hotkey::parse("Ctrl+Foo"),
            Err(HotkeyError::UnknownKey(_))
        ));
        assert_eq!(parse_mods("Ctrl+Alt").unwrap().to_string(), "Ctrl+Alt");
    }

    #[test]
    fn left_and_right_modifiers_tracked_separately() {
        let mut m = ModState::default();
        m.update(vk::LCONTROL, true);
        m.update(vk::RCONTROL, true);
        m.update(vk::LCONTROL, false);
        assert!(m.mods().ctrl);
        m.update(vk::RCONTROL, false);
        assert!(!m.mods().ctrl);
    }
}
