//! The switching state machine that runs on the machine whose physical
//! mouse/keyboard is being used.
//!
//! Every event from the local low-level hooks goes through
//! [`Controller::on_event`], which decides synchronously whether the OS should
//! see the event (`swallow == false`) and what else must happen (send to a
//! peer, warp the local cursor, wake a sleeping peer…). It is pure logic with
//! no I/O so it can be unit tested exhaustively.

use crate::hotkey::{Hotkey, ModState, Mods};
use crate::input::{vk, Captured, InputEvent, MouseButton};
use crate::layout::{bounds, edge_hit, entry_point, exit_point, in_corner, Rect, Side};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// Window for the "push the edge twice" anti-accident option.
pub const DOUBLE_PUSH_WINDOW: Duration = Duration::from_millis(600);
/// Minimum delay between two Wake-on-LAN attempts for the same peer.
pub const WAKE_COOLDOWN: Duration = Duration::from_secs(10);

/// A peer placed next to this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerSlot {
    pub device_id: String,
    pub side: Side,
    /// Monitor rectangles of the peer (its own virtual-desktop coordinates).
    pub screens: Vec<Rect>,
    pub online: bool,
    /// We know a MAC address for it and auto-wake is allowed.
    pub can_wake: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    Ctrl,
    Shift,
    Alt,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchPolicy {
    /// Only switch through a screen edge while this modifier is held.
    pub require_modifier: Option<Modifier>,
    /// Require hitting the edge twice within [`DOUBLE_PUSH_WINDOW`].
    pub double_push: bool,
    /// Never switch through an edge while a mouse button is held (dragging).
    pub block_while_dragging: bool,
    /// Pushing toward an offline peer sends Wake-on-LAN.
    pub auto_wake: bool,
    /// Keep pushing against the edge this long before switching.
    pub switch_delay: Duration,
    /// Corners of this size (pixels) never switch.
    pub dead_corner: i32,
}

impl Default for SwitchPolicy {
    fn default() -> Self {
        Self {
            require_modifier: None,
            double_push: false,
            block_while_dragging: true,
            auto_wake: true,
            switch_delay: Duration::ZERO,
            dead_corner: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hotkeys {
    /// Held together with an arrow key to jump to the machine on that side.
    pub switch_mods: Mods,
    /// Always bring control back to this machine.
    pub home: Hotkey,
    /// Toggle game mode.
    pub game: Hotkey,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            switch_mods: Mods {
                ctrl: true,
                alt: true,
                ..Mods::default()
            },
            home: Hotkey::parse("Ctrl+Alt+Home").expect("valid default"),
            game: Hotkey::parse("Ctrl+Alt+G").expect("valid default"),
        }
    }
}

/// Side effects requested by the controller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Forward an input event to the peer.
    Send {
        peer: String,
        ev: InputEvent,
    },
    /// Control enters `peer`; the cursor appears at (`x`, `y`) there.
    /// The engine also syncs lock keys.
    Enter {
        peer: String,
        x: i32,
        y: i32,
    },
    /// Control leaves `peer`; it must release everything it holds.
    Leave {
        peer: String,
    },
    /// Move the local cursor.
    WarpLocal {
        x: i32,
        y: i32,
    },
    /// Inject an event locally (used to release keys held when leaving).
    InjectLocal(InputEvent),
    /// Send Wake-on-LAN to the peer.
    Wake {
        peer: String,
    },
    ToggleGameMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Decision {
    /// Hide the event from the local OS.
    pub swallow: bool,
    pub actions: Vec<Action>,
}

impl Decision {
    fn pass() -> Self {
        Self::default()
    }
    fn swallow(actions: Vec<Action>) -> Self {
        Self {
            swallow: true,
            actions,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Local,
    Remote { peer: String, x: i32, y: i32 },
}

#[derive(Debug, Clone, Copy)]
struct KeyInfo {
    scan: u16,
    extended: bool,
}

pub struct Controller {
    local_screens: Vec<Rect>,
    peers: Vec<PeerSlot>,
    pub policy: SwitchPolicy,
    pub hotkeys: Hotkeys,
    game_mode: bool,
    mode: Mode,
    /// Where the local cursor is parked while controlling a peer.
    park: (i32, i32),
    /// Keys/buttons the local OS currently believes are down.
    local_keys: HashMap<u16, KeyInfo>,
    local_buttons: HashSet<MouseButton>,
    /// Keys/buttons we pressed on the remote and must release there.
    remote_keys: HashMap<u16, KeyInfo>,
    remote_buttons: HashSet<MouseButton>,
    /// Physically held buttons (independent of where they were sent).
    physical_buttons: HashSet<MouseButton>,
    mods: ModState,
    /// Keys whose up-event must be swallowed because their down was a hotkey.
    consumed: HashSet<u16>,
    on_edge: Option<Side>,
    /// When the current push against the edge started.
    edge_since: Option<Instant>,
    /// The current push counts (it is the second one when double push is on).
    push_counts: bool,
    last_arrival: Option<(Side, Instant)>,
    last_wake: HashMap<String, Instant>,
}

impl Controller {
    pub fn new(local_screens: Vec<Rect>) -> Self {
        let park = park_point(&local_screens);
        Self {
            local_screens,
            peers: Vec::new(),
            policy: SwitchPolicy::default(),
            hotkeys: Hotkeys::default(),
            game_mode: false,
            mode: Mode::Local,
            park,
            local_keys: HashMap::new(),
            local_buttons: HashSet::new(),
            remote_keys: HashMap::new(),
            remote_buttons: HashSet::new(),
            physical_buttons: HashSet::new(),
            mods: ModState::default(),
            consumed: HashSet::new(),
            on_edge: None,
            edge_since: None,
            push_counts: false,
            last_arrival: None,
            last_wake: HashMap::new(),
        }
    }

    pub fn mode(&self) -> &Mode {
        &self.mode
    }

    pub fn controlled_peer(&self) -> Option<&str> {
        match &self.mode {
            Mode::Remote { peer, .. } => Some(peer),
            Mode::Local => None,
        }
    }

    pub fn game_mode(&self) -> bool {
        self.game_mode
    }

    pub fn set_game_mode(&mut self, on: bool) {
        self.game_mode = on;
    }

    pub fn set_local_screens(&mut self, screens: Vec<Rect>) {
        self.park = park_point(&screens);
        self.local_screens = screens;
    }

    pub fn park(&self) -> (i32, i32) {
        self.park
    }

    pub fn peers(&self) -> &[PeerSlot] {
        &self.peers
    }

    /// Replace the peer layout. If the controlled peer disappeared or went
    /// offline, control returns home.
    pub fn set_peers(&mut self, peers: Vec<PeerSlot>) -> Vec<Action> {
        self.peers = peers;
        if let Mode::Remote { peer, .. } = &self.mode {
            let still_there = self.peers.iter().any(|p| &p.device_id == peer && p.online);
            if !still_there {
                return self.go_home(None);
            }
        }
        Vec::new()
    }

    /// Force control back to this machine (e.g. peer disconnected).
    pub fn return_home(&mut self) -> Vec<Action> {
        self.go_home(None)
    }

    fn slot(&self, side: Side) -> Option<&PeerSlot> {
        self.peers.iter().find(|p| p.side == side)
    }

    fn slot_of(&self, peer: &str) -> Option<&PeerSlot> {
        self.peers.iter().find(|p| p.device_id == peer)
    }

    fn local_bounds(&self) -> Rect {
        bounds(&self.local_screens)
    }

    pub fn on_event(&mut self, ev: Captured, now: Instant) -> Decision {
        match ev {
            Captured::MouseMove { x, y } => self.on_move(x, y, now),
            Captured::Button { button, down } => self.on_button(button, down),
            Captured::Wheel { delta, horizontal } => match &self.mode {
                Mode::Local => Decision::pass(),
                Mode::Remote { peer, .. } => Decision::swallow(vec![Action::Send {
                    peer: peer.clone(),
                    ev: InputEvent::Wheel { delta, horizontal },
                }]),
            },
            Captured::Key {
                vk,
                scan,
                extended,
                down,
            } => self.on_key(vk, scan, extended, down, now),
        }
    }

    fn modifier_held(&self, m: Modifier) -> bool {
        let mods = self.mods.mods();
        match m {
            Modifier::Ctrl => mods.ctrl,
            Modifier::Shift => mods.shift,
            Modifier::Alt => mods.alt,
        }
    }

    fn on_move(&mut self, x: i32, y: i32, now: Instant) -> Decision {
        match self.mode.clone() {
            Mode::Local => {
                let side = edge_hit(&self.local_screens, x, y).filter(|_| {
                    // A dead corner counts as off the edge, so sliding out of
                    // it along the edge starts a fresh push.
                    !in_corner(&self.local_screens, x, y, self.policy.dead_corner)
                });
                let Some(side) = side else {
                    self.on_edge = None;
                    return Decision::pass();
                };
                let new_arrival = self.on_edge != Some(side);
                self.on_edge = Some(side);
                if new_arrival {
                    self.edge_since = Some(now);
                    self.push_counts = if self.policy.double_push {
                        let armed = matches!(self.last_arrival,
                            Some((s, t)) if s == side && now.duration_since(t) <= DOUBLE_PUSH_WINDOW);
                        self.last_arrival = if armed { None } else { Some((side, now)) };
                        armed
                    } else {
                        true
                    };
                }
                if self.game_mode {
                    return Decision::pass();
                }
                let Some(slot) = self.slot(side).cloned() else {
                    return Decision::pass();
                };
                if self.policy.block_while_dragging && !self.physical_buttons.is_empty() {
                    return Decision::pass();
                }
                if let Some(m) = self.policy.require_modifier {
                    if !self.modifier_held(m) {
                        return Decision::pass();
                    }
                }
                if !slot.online {
                    return Decision {
                        swallow: false,
                        actions: self.maybe_wake(&slot, now),
                    };
                }
                if !self.push_counts {
                    return Decision::pass();
                }
                let pushed_for = self
                    .edge_since
                    .map_or(Duration::ZERO, |t| now.duration_since(t));
                if pushed_for < self.policy.switch_delay {
                    return Decision::pass();
                }
                let lb = self.local_bounds();
                let (rx, ry) = entry_point(side, lb, bounds(&slot.screens), x, y);
                Decision::swallow(self.enter(&slot.device_id, rx, ry))
            }
            Mode::Remote { peer, x: cx, y: cy } => {
                let dx = x - self.park.0;
                let dy = y - self.park.1;
                if dx == 0 && dy == 0 {
                    return Decision::swallow(Vec::new());
                }
                if self.game_mode {
                    return Decision::swallow(vec![Action::Send {
                        peer,
                        ev: InputEvent::MouseRel { dx, dy },
                    }]);
                }
                let Some(slot) = self.slot_of(&peer).cloned() else {
                    return Decision::swallow(self.go_home(None));
                };
                let rb = bounds(&slot.screens);
                let (nx, ny) = (cx + dx, cy + dy);
                if let Some(back) = exit_point(slot.side, self.local_bounds(), rb, nx, ny) {
                    return Decision::swallow(self.go_home(Some(back)));
                }
                let (nx, ny) = rb.clamp(nx, ny);
                self.mode = Mode::Remote {
                    peer: peer.clone(),
                    x: nx,
                    y: ny,
                };
                Decision::swallow(vec![Action::Send {
                    peer,
                    ev: InputEvent::MouseAbs { x: nx, y: ny },
                }])
            }
        }
    }

    fn maybe_wake(&mut self, slot: &PeerSlot, now: Instant) -> Vec<Action> {
        if !(self.policy.auto_wake && slot.can_wake) {
            return Vec::new();
        }
        if let Some(t) = self.last_wake.get(&slot.device_id) {
            if now.duration_since(*t) < WAKE_COOLDOWN {
                return Vec::new();
            }
        }
        self.last_wake.insert(slot.device_id.clone(), now);
        vec![Action::Wake {
            peer: slot.device_id.clone(),
        }]
    }

    /// Hand control to `peer` with its cursor at (`rx`, `ry`).
    fn enter(&mut self, peer: &str, rx: i32, ry: i32) -> Vec<Action> {
        let mut actions = Vec::new();
        if let Mode::Remote { peer: old, .. } = &self.mode {
            if old == peer {
                return actions;
            }
            actions.push(Action::Leave { peer: old.clone() });
        }
        // Whatever the local OS thinks is held gets released locally; the
        // matching physical "up" events will be swallowed later.
        actions.extend(self.release_local());
        self.remote_keys.clear();
        self.remote_buttons.clear();
        self.on_edge = None;
        self.mode = Mode::Remote {
            peer: peer.to_string(),
            x: rx,
            y: ry,
        };
        actions.push(Action::Enter {
            peer: peer.to_string(),
            x: rx,
            y: ry,
        });
        actions.push(Action::WarpLocal {
            x: self.park.0,
            y: self.park.1,
        });
        actions
    }

    fn release_local(&mut self) -> Vec<Action> {
        let mut out: Vec<Action> = self
            .local_keys
            .drain()
            .map(|(vk, k)| {
                Action::InjectLocal(InputEvent::Key {
                    vk,
                    scan: k.scan,
                    extended: k.extended,
                    down: false,
                })
            })
            .collect();
        out.extend(self.local_buttons.drain().map(|b| {
            Action::InjectLocal(InputEvent::Button {
                button: b,
                down: false,
            })
        }));
        out
    }

    /// Return control to this machine; `at` is where the cursor reappears
    /// (defaults to the centre of the local desktop).
    fn go_home(&mut self, at: Option<(i32, i32)>) -> Vec<Action> {
        let Mode::Remote { peer, .. } = std::mem::replace(&mut self.mode, Mode::Local) else {
            return Vec::new();
        };
        self.remote_keys.clear();
        self.remote_buttons.clear();
        self.on_edge = None;
        let (x, y) = at.unwrap_or_else(|| self.local_bounds().center());
        vec![Action::Leave { peer }, Action::WarpLocal { x, y }]
    }

    fn on_button(&mut self, button: MouseButton, down: bool) -> Decision {
        if down {
            self.physical_buttons.insert(button);
        } else {
            self.physical_buttons.remove(&button);
        }
        match self.mode.clone() {
            Mode::Local => {
                if down {
                    self.local_buttons.insert(button);
                } else {
                    self.local_buttons.remove(&button);
                }
                Decision::pass()
            }
            Mode::Remote { peer, .. } => {
                if down {
                    self.remote_buttons.insert(button);
                } else if !self.remote_buttons.remove(&button) {
                    // Pressed before switching; already released locally.
                    return Decision::swallow(Vec::new());
                }
                Decision::swallow(vec![Action::Send {
                    peer,
                    ev: InputEvent::Button { button, down },
                }])
            }
        }
    }

    fn on_key(
        &mut self,
        code: u16,
        scan: u16,
        extended: bool,
        down: bool,
        now: Instant,
    ) -> Decision {
        let mods_before = self.mods.mods();
        self.mods.update(code, down);

        if !down && self.consumed.remove(&code) {
            return Decision::swallow(Vec::new());
        }
        if down {
            if let Some(actions) = self.hotkey(code, mods_before, now) {
                self.consumed.insert(code);
                return Decision::swallow(actions);
            }
        }

        let info = KeyInfo { scan, extended };
        match self.mode.clone() {
            Mode::Local => {
                if down {
                    self.local_keys.insert(code, info);
                } else {
                    self.local_keys.remove(&code);
                }
                Decision::pass()
            }
            Mode::Remote { peer, .. } => {
                if down {
                    self.remote_keys.insert(code, info);
                } else if self.remote_keys.remove(&code).is_none() {
                    return Decision::swallow(Vec::new());
                }
                Decision::swallow(vec![Action::Send {
                    peer,
                    ev: InputEvent::Key {
                        vk: code,
                        scan,
                        extended,
                        down,
                    },
                }])
            }
        }
    }

    fn hotkey(&mut self, code: u16, mods: Mods, now: Instant) -> Option<Vec<Action>> {
        if self.hotkeys.game.matches(code, mods) {
            return Some(vec![Action::ToggleGameMode]);
        }
        if self.hotkeys.home.matches(code, mods) {
            return Some(self.go_home(None));
        }
        if mods == self.hotkeys.switch_mods {
            let side = match code {
                vk::LEFT => Side::Left,
                vk::RIGHT => Side::Right,
                vk::UP => Side::Top,
                vk::DOWN => Side::Bottom,
                _ => return None,
            };
            return Some(match self.slot(side).cloned() {
                Some(slot) if slot.online => {
                    let (x, y) = bounds(&slot.screens).center();
                    self.enter(&slot.device_id, x, y)
                }
                Some(slot) => self.maybe_wake(&slot, now),
                None => self.go_home(None),
            });
        }
        None
    }
}

fn park_point(screens: &[Rect]) -> (i32, i32) {
    screens.first().map(|r| r.center()).unwrap_or((0, 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FHD: Rect = Rect::new(0, 0, 1920, 1080);
    const QHD: Rect = Rect::new(0, 0, 2560, 1440);

    fn ctl() -> Controller {
        let mut c = Controller::new(vec![FHD]);
        c.set_peers(vec![PeerSlot {
            device_id: "B".into(),
            side: Side::Right,
            screens: vec![QHD],
            online: true,
            can_wake: true,
        }]);
        c
    }

    fn mv(x: i32, y: i32) -> Captured {
        Captured::MouseMove { x, y }
    }

    fn key(code: u16, down: bool) -> Captured {
        Captured::Key {
            vk: code,
            scan: 0,
            extended: false,
            down,
        }
    }

    fn sends(d: &Decision) -> Vec<InputEvent> {
        d.actions
            .iter()
            .filter_map(|a| match a {
                Action::Send { ev, .. } => Some(*ev),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn crossing_right_edge_enters_peer_and_parks_cursor() {
        let mut c = ctl();
        let t = Instant::now();
        assert!(!c.on_event(mv(1000, 540), t).swallow);
        let d = c.on_event(mv(1920, 540), t);
        assert!(d.swallow);
        assert!(d
            .actions
            .iter()
            .any(|a| matches!(a, Action::Enter { peer, x: 3, .. } if peer == "B")));
        assert!(d.actions.contains(&Action::WarpLocal { x: 960, y: 540 }));
        assert_eq!(c.controlled_peer(), Some("B"));
    }

    #[test]
    fn motion_is_forwarded_absolute_and_returns_through_facing_edge() {
        let mut c = ctl();
        let t = Instant::now();
        c.on_event(mv(1920, 540), t);
        // Move right by 100 px (cursor parked at 960,540).
        let d = c.on_event(mv(1060, 540), t);
        assert_eq!(sends(&d), vec![InputEvent::MouseAbs { x: 103, y: 720 }]);
        // Move far left → back home at our right edge.
        let d = c.on_event(mv(760, 540), t);
        assert!(d.actions.contains(&Action::Leave { peer: "B".into() }));
        assert!(d
            .actions
            .iter()
            .any(|a| matches!(a, Action::WarpLocal { x: 1916, .. })));
        assert_eq!(c.mode(), &Mode::Local);
    }

    #[test]
    fn remote_cursor_is_clamped_to_peer_desktop() {
        let mut c = ctl();
        let t = Instant::now();
        c.on_event(mv(1920, 540), t);
        let d = c.on_event(mv(960 + 10_000, 540 + 10_000), t);
        assert_eq!(sends(&d), vec![InputEvent::MouseAbs { x: 2559, y: 1439 }]);
    }

    #[test]
    fn no_switch_while_dragging() {
        let mut c = ctl();
        let t = Instant::now();
        c.on_event(
            Captured::Button {
                button: MouseButton::Left,
                down: true,
            },
            t,
        );
        assert!(!c.on_event(mv(1920, 540), t).swallow);
        assert_eq!(c.mode(), &Mode::Local);
    }

    #[test]
    fn modifier_requirement() {
        let mut c = ctl();
        c.policy.require_modifier = Some(Modifier::Shift);
        let t = Instant::now();
        assert!(!c.on_event(mv(1920, 540), t).swallow);
        c.on_event(key(vk::LSHIFT, true), t);
        let d = c.on_event(mv(1921, 540), t);
        assert!(d.swallow);
        // Shift was held locally → released locally on switch.
        assert!(d.actions.iter().any(|a| matches!(
            a,
            Action::InjectLocal(InputEvent::Key {
                vk: vk::LSHIFT,
                down: false,
                ..
            })
        )));
        // The physical Shift-up is not forwarded (remote never saw the down).
        let d = c.on_event(key(vk::LSHIFT, false), t);
        assert!(d.swallow);
        assert!(sends(&d).is_empty());
    }

    #[test]
    fn double_push() {
        let mut c = ctl();
        c.policy.double_push = true;
        let t0 = Instant::now();
        assert!(!c.on_event(mv(1920, 500), t0).swallow); // first push arms
        assert!(!c.on_event(mv(1925, 500), t0).swallow); // still same push
        c.on_event(mv(1800, 500), t0 + Duration::from_millis(200)); // leave edge
        let d = c.on_event(mv(1920, 500), t0 + Duration::from_millis(400));
        assert!(d.swallow, "second push within window switches");

        let mut c = ctl();
        c.policy.double_push = true;
        c.on_event(mv(1920, 500), t0);
        c.on_event(mv(1800, 500), t0);
        let d = c.on_event(mv(1920, 500), t0 + Duration::from_secs(2));
        assert!(!d.swallow, "too slow: re-arms instead");
    }

    #[test]
    fn switch_delay_needs_a_sustained_push() {
        let mut c = ctl();
        c.policy.switch_delay = Duration::from_millis(250);
        let t0 = Instant::now();
        assert!(!c.on_event(mv(1920, 500), t0).swallow, "just touched");
        let t1 = t0 + Duration::from_millis(100);
        assert!(!c.on_event(mv(1925, 500), t1).swallow, "too short");
        // Leaving the edge restarts the clock.
        c.on_event(mv(1800, 500), t0 + Duration::from_millis(200));
        let t3 = t0 + Duration::from_millis(300);
        assert!(!c.on_event(mv(1920, 500), t3).swallow);
        let d = c.on_event(mv(1930, 500), t3 + Duration::from_millis(260));
        assert!(d.swallow, "held long enough");
        assert_eq!(c.controlled_peer(), Some("B"));
    }

    #[test]
    fn dead_corners_never_switch() {
        let mut c = ctl();
        c.policy.dead_corner = 40;
        let t = Instant::now();
        assert!(!c.on_event(mv(1920, 0), t).swallow, "top-right corner");
        assert!(
            !c.on_event(mv(1920, 1060), t).swallow,
            "bottom-right corner"
        );
        assert_eq!(c.mode(), &Mode::Local);
        // Sliding down out of the corner along the edge switches.
        let d = c.on_event(mv(1920, 60), t);
        assert!(d.swallow);
        assert_eq!(c.controlled_peer(), Some("B"));
    }

    #[test]
    fn double_push_with_delay() {
        let mut c = ctl();
        c.policy.double_push = true;
        c.policy.switch_delay = Duration::from_millis(100);
        let t0 = Instant::now();
        c.on_event(mv(1920, 500), t0); // arms
        c.on_event(mv(1800, 500), t0 + Duration::from_millis(50));
        let t1 = t0 + Duration::from_millis(200);
        assert!(
            !c.on_event(mv(1920, 500), t1).swallow,
            "second push, not held yet"
        );
        assert!(
            c.on_event(mv(1921, 500), t1 + Duration::from_millis(120))
                .swallow
        );
    }

    #[test]
    fn keys_forwarded_and_released_correctly() {
        let mut c = ctl();
        let t = Instant::now();
        c.on_event(mv(1920, 540), t);
        let d = c.on_event(key(0x41, true), t);
        assert!(d.swallow);
        assert_eq!(
            sends(&d),
            vec![InputEvent::Key {
                vk: 0x41,
                scan: 0,
                extended: false,
                down: true
            }]
        );
        assert_eq!(sends(&c.on_event(key(0x41, false), t)).len(), 1);
    }

    #[test]
    fn hotkeys_switch_and_return_home() {
        let mut c = ctl();
        let t = Instant::now();
        c.on_event(key(vk::LCONTROL, true), t);
        c.on_event(key(vk::LMENU, true), t);
        let d = c.on_event(key(vk::RIGHT, true), t);
        assert!(d.swallow);
        assert!(d.actions.iter().any(|a| matches!(
            a,
            Action::Enter {
                x: 1280,
                y: 720,
                ..
            }
        )));
        // Ctrl/Alt were held locally → released locally.
        let released: Vec<_> = d
            .actions
            .iter()
            .filter(|a| matches!(a, Action::InjectLocal(InputEvent::Key { down: false, .. })))
            .collect();
        assert_eq!(released.len(), 2);
        // Arrow-up is swallowed (it was a hotkey).
        let d = c.on_event(key(vk::RIGHT, false), t);
        assert!(d.swallow && sends(&d).is_empty());

        // Ctrl+Alt+Home brings control back.
        let d = c.on_event(key(vk::HOME, true), t);
        assert!(d.actions.contains(&Action::Leave { peer: "B".into() }));
        assert_eq!(c.mode(), &Mode::Local);

        // Ctrl+Alt+Left with nobody on the left also returns home (no-op here).
        let d = c.on_event(key(vk::LEFT, true), t);
        assert!(d.swallow);
    }

    #[test]
    fn game_mode_disables_edges_and_sends_relative_motion() {
        let mut c = ctl();
        let t = Instant::now();
        c.on_event(key(vk::LCONTROL, true), t);
        c.on_event(key(vk::LMENU, true), t);
        let d = c.on_event(key(0x47, true), t); // G
        assert_eq!(d.actions, vec![Action::ToggleGameMode]);
        c.set_game_mode(true);
        c.on_event(key(0x47, false), t);
        c.on_event(key(vk::LMENU, false), t);
        c.on_event(key(vk::LCONTROL, false), t);

        assert!(!c.on_event(mv(1920, 540), t).swallow, "edges disabled");
        assert_eq!(c.mode(), &Mode::Local);

        // Hotkey still works; motion becomes relative.
        c.on_event(key(vk::LCONTROL, true), t);
        c.on_event(key(vk::LMENU, true), t);
        c.on_event(key(vk::RIGHT, true), t);
        let d = c.on_event(mv(965, 530), t);
        assert_eq!(sends(&d), vec![InputEvent::MouseRel { dx: 5, dy: -10 }]);
        // Pushing past the peer edge does not return home in game mode.
        let d = c.on_event(mv(0, 540), t);
        assert_eq!(c.controlled_peer(), Some("B"));
        assert_eq!(sends(&d), vec![InputEvent::MouseRel { dx: -960, dy: 0 }]);
    }

    #[test]
    fn pushing_toward_offline_peer_wakes_it_with_cooldown() {
        let mut c = ctl();
        let mut peers = c.peers().to_vec();
        peers[0].online = false;
        c.set_peers(peers);
        let t = Instant::now();
        let d = c.on_event(mv(1920, 540), t);
        assert!(!d.swallow);
        assert_eq!(d.actions, vec![Action::Wake { peer: "B".into() }]);
        assert!(c
            .on_event(mv(1921, 540), t + Duration::from_secs(1))
            .actions
            .is_empty());
        assert_eq!(
            c.on_event(mv(1921, 540), t + Duration::from_secs(11))
                .actions,
            vec![Action::Wake { peer: "B".into() }]
        );
        // Moving elsewhere never wakes.
        assert!(c
            .on_event(mv(500, 500), t + Duration::from_secs(30))
            .actions
            .is_empty());
    }

    #[test]
    fn no_wake_when_disabled() {
        let mut c = ctl();
        c.policy.auto_wake = false;
        let mut peers = c.peers().to_vec();
        peers[0].online = false;
        c.set_peers(peers);
        assert!(c.on_event(mv(1920, 540), Instant::now()).actions.is_empty());
    }

    #[test]
    fn peer_going_offline_returns_control() {
        let mut c = ctl();
        c.on_event(mv(1920, 540), Instant::now());
        let mut peers = c.peers().to_vec();
        peers[0].online = false;
        let actions = c.set_peers(peers);
        assert!(actions.contains(&Action::Leave { peer: "B".into() }));
        assert_eq!(c.mode(), &Mode::Local);
    }

    #[test]
    fn button_pressed_before_switch_is_not_forwarded_on_release() {
        let mut c = ctl();
        c.policy.block_while_dragging = false;
        let t = Instant::now();
        let left = |down| Captured::Button {
            button: MouseButton::Left,
            down,
        };
        c.on_event(left(true), t);
        let d = c.on_event(mv(1920, 540), t);
        assert!(d.actions.contains(&Action::InjectLocal(InputEvent::Button {
            button: MouseButton::Left,
            down: false
        })));
        let d = c.on_event(left(false), t);
        assert!(d.swallow && sends(&d).is_empty());
    }
}
