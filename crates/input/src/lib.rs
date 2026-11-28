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

/// What the shell and the cursor say about the foreground app.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ForegroundState {
    /// Exclusive Direct3D full screen (`QUNS_RUNNING_D3D_FULL_SCREEN`).
    pub d3d_fullscreen: bool,
    /// Some window covers a whole monitor (`QUNS_BUSY`). Any app in
    /// borderless full screen (a browser on F11, a video, a slideshow…) sets
    /// this, so on its own it does not mean a game.
    pub busy_fullscreen: bool,
    /// The cursor is hidden or confined with `ClipCursor`, as games do while
    /// you play.
    pub cursor_captured: bool,
}

/// Decide whether the foreground app is a game.
pub fn classify_game(
    state: ForegroundState,
    foreground_exe: Option<&str>,
    user_games: &[String],
) -> bool {
    if let Some(exe) = foreground_exe {
        if sharedesk_core::gamemode::is_listed_game(exe, user_games) {
            return true;
        }
    }
    if state.d3d_fullscreen {
        return true;
    }
    if state.busy_fullscreen && state.cursor_captured {
        // Unknown foreground (elevated or vanished window): not a game.
        let Some(exe) = foreground_exe else {
            return false;
        };
        let name = exe
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(exe)
            .to_ascii_lowercase();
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
        let d3d = ForegroundState {
            d3d_fullscreen: true,
            ..Default::default()
        };
        let playing = ForegroundState {
            busy_fullscreen: true,
            cursor_captured: true,
            ..Default::default()
        };
        let idle = ForegroundState::default();
        assert!(classify_game(d3d, None, &[]));
        assert!(classify_game(playing, Some(r"C:\G\eldenring.exe"), &[]));
        assert!(!classify_game(playing, Some(r"C:\P\chrome.exe"), &[]));
        assert!(classify_game(idle, Some(r"D:\mygame.exe"), &games));
        assert!(!classify_game(idle, Some("notepad.exe"), &games));
    }

    #[test]
    fn full_screen_apps_are_not_games() {
        let busy = ForegroundState {
            busy_fullscreen: true,
            ..Default::default()
        };
        // Any app in borderless full screen with a normal cursor.
        assert!(!classify_game(busy, Some(r"C:\Tools\photos.exe"), &[]));
        // Unknown foreground process (elevated, or a window that just went away).
        let playing = ForegroundState {
            cursor_captured: true,
            ..busy
        };
        assert!(!classify_game(playing, None, &[]));
    }
}
