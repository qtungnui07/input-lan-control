//! Windows input capture and injection for ShareDesk.
//!
//! * [`HookThread`] installs `WH_MOUSE_LL` / `WH_KEYBOARD_LL` hooks on a
//!   dedicated thread with its own message loop and hands every event to a
//!   callback that decides whether to swallow it.
//! * [`WinSink`] replays events with `SendInput`, tagging them with
//!   [`INJECT_MARKER`] so our own hooks ignore them.
//! * Helpers for monitors/DPI, game detection and MAC addresses.

#[cfg(windows)]
mod win;

#[cfg(windows)]
pub use win::*;

pub use sharedesk_core::input::INJECT_MARKER;

/// Browsers / players whose full-screen mode should not count as a game.
pub const NOT_GAMES: &[&str] = &[
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
    "opera.exe",
    "brave.exe",
    "vlc.exe",
    "mpc-hc64.exe",
    "potplayermini64.exe",
    "powerpnt.exe",
    "explorer.exe",
    "applicationframehost.exe",
];

/// Decide whether the foreground app is a game, from the shell's
/// notification state and the foreground executable.
pub fn classify_game(
    d3d_fullscreen: bool,
    busy_fullscreen: bool,
    foreground_exe: Option<&str>,
    user_games: &[String],
) -> bool {
    if let Some(exe) = foreground_exe {
        if sharedesk_core::gamemode::is_listed_game(exe, user_games) {
            return true;
        }
    }
    if d3d_fullscreen {
        return true;
    }
    if busy_fullscreen {
        let name = foreground_exe
            .map(|e| {
                e.rsplit(['\\', '/'])
                    .next()
                    .unwrap_or(e)
                    .to_ascii_lowercase()
            })
            .unwrap_or_default();
        return !NOT_GAMES.contains(&name.as_str());
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_classification() {
        let games = vec!["mygame.exe".to_string()];
        assert!(classify_game(true, false, None, &[]));
        assert!(classify_game(false, true, Some(r"C:\G\eldenring.exe"), &[]));
        assert!(!classify_game(false, true, Some(r"C:\P\chrome.exe"), &[]));
        assert!(classify_game(false, false, Some(r"D:\mygame.exe"), &games));
        assert!(!classify_game(false, false, Some("notepad.exe"), &games));
    }
}
