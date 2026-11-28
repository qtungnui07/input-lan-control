//! Game-mode state: combines automatic detection (local full-screen app or a
//! listed game, or the controlled peer reporting one) with the manual hotkey.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GameMode {
    /// Auto-detection enabled in settings.
    pub auto_enabled: bool,
    /// A game / exclusive full-screen app is in the foreground locally.
    pub local_detected: bool,
    /// The peer we are controlling reports a game.
    pub remote_detected: bool,
    /// Manual override from the hotkey / UI toggle (`None` = follow auto).
    pub manual: Option<bool>,
}

/// What game mode changes while active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Effects {
    pub edge_switching: bool,
    pub relative_mouse: bool,
    pub clipboard_sync: bool,
    pub file_transfers: bool,
    pub animations: bool,
    pub updates: bool,
}

impl GameMode {
    pub fn new(auto_enabled: bool) -> Self {
        Self {
            auto_enabled,
            ..Self::default()
        }
    }

    pub fn active(&self) -> bool {
        match self.manual {
            Some(v) => v,
            None => self.auto_enabled && (self.local_detected || self.remote_detected),
        }
    }

    /// Hotkey / UI toggle.
    pub fn toggle(&mut self) -> bool {
        self.manual = Some(!self.active());
        self.active()
    }

    /// Feed local detection. When the detected game goes away, a manual
    /// override is cleared so the next game is detected again.
    pub fn set_local_detected(&mut self, detected: bool) {
        if self.local_detected && !detected {
            self.manual = None;
        }
        self.local_detected = detected;
    }

    pub fn set_remote_detected(&mut self, detected: bool) {
        if self.remote_detected && !detected {
            self.manual = None;
        }
        self.remote_detected = detected;
    }

    pub fn effects(&self) -> Effects {
        let on = self.active();
        Effects {
            edge_switching: !on,
            relative_mouse: on,
            clipboard_sync: !on,
            file_transfers: !on,
            animations: !on,
            updates: !on,
        }
    }
}

/// Is the executable (full path or file name) in the user's game list?
pub fn is_listed_game(exe: &str, games: &[String]) -> bool {
    let name = exe.rsplit(['\\', '/']).next().unwrap_or(exe);
    games
        .iter()
        .map(|g| g.trim())
        .filter(|g| !g.is_empty())
        .any(|g| {
            let g = g.rsplit(['\\', '/']).next().unwrap_or(g);
            g.eq_ignore_ascii_case(name)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_detection() {
        let mut g = GameMode::new(true);
        assert!(!g.active());
        g.set_local_detected(true);
        assert!(g.active());
        let e = g.effects();
        assert!(!e.edge_switching && e.relative_mouse && !e.clipboard_sync && !e.updates);
        g.set_local_detected(false);
        assert!(!g.active());
    }

    #[test]
    fn auto_disabled_ignores_detection() {
        let mut g = GameMode::new(false);
        g.set_local_detected(true);
        assert!(!g.active());
        assert!(g.toggle(), "manual toggle still works");
    }

    #[test]
    fn manual_override_and_reset() {
        let mut g = GameMode::new(true);
        g.set_remote_detected(true);
        assert!(g.active());
        assert!(!g.toggle(), "user turns it off during a game");
        assert!(!g.active());
        g.set_remote_detected(false); // game closed → override cleared
        assert_eq!(g.manual, None);
        g.set_remote_detected(true);
        assert!(g.active(), "next game is detected again");
    }

    #[test]
    fn game_list_matching() {
        let games = vec!["cs2.exe".to_string(), " Valorant.exe ".into()];
        assert!(is_listed_game(r"C:\Games\CS2\cs2.exe", &games));
        assert!(is_listed_game("VALORANT.EXE", &games));
        assert!(!is_listed_game("notepad.exe", &games));
        assert!(!is_listed_game("x.exe", &[String::new()]));
    }
}
