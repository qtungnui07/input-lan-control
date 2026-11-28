//! Persistent settings (`%APPDATA%\ShareDesk\config.toml`) and the trusted
//! device list (`%APPDATA%\ShareDesk\devices.toml`).

use crate::controller::{Hotkeys, Modifier, SwitchPolicy};
use crate::hotkey::{parse_mods, Hotkey};
use crate::layout::Side;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

pub const APP_DIR: &str = "ShareDesk";
pub const DEFAULT_PORT: u16 = 47_810;

/// Where ShareDesk keeps its files.
#[derive(Debug, Clone)]
pub struct Paths {
    /// Roaming: config, identity, trusted devices.
    pub config_dir: PathBuf,
    /// Local: logs, update downloads.
    pub local_dir: PathBuf,
}

impl Paths {
    /// `%APPDATA%\ShareDesk` and `%LOCALAPPDATA%\ShareDesk`.
    pub fn system() -> anyhow::Result<Self> {
        let base = directories::BaseDirs::new()
            .ok_or_else(|| anyhow::anyhow!("cannot locate the user profile folders"))?;
        Ok(Self {
            config_dir: base.config_dir().join(APP_DIR),
            local_dir: base.data_local_dir().join(APP_DIR),
        })
    }

    /// Everything under one folder (tests, portable mode).
    pub fn under(dir: &Path) -> Self {
        Self {
            config_dir: dir.join("config"),
            local_dir: dir.join("local"),
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }
    pub fn devices_file(&self) -> PathBuf {
        self.config_dir.join("devices.toml")
    }
    pub fn log_dir(&self) -> PathBuf {
        self.local_dir.join("logs")
    }
    pub fn update_dir(&self) -> PathBuf {
        self.local_dir.join("updates")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Vi,
    #[default]
    En,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SwitchingConfig {
    /// "Ctrl", "Shift", "Alt" or empty for none.
    pub require_modifier: String,
    pub double_push: bool,
    pub block_while_dragging: bool,
    /// Keep pushing against the edge this long before switching (0 = off).
    pub switch_delay_ms: u32,
    /// Corners of this size (pixels) never switch, so the Start button, a
    /// window's close button or the taskbar corner stay reachable (0 = off).
    pub dead_corner_px: u32,
}

impl Default for SwitchingConfig {
    fn default() -> Self {
        Self {
            require_modifier: String::new(),
            double_push: false,
            block_while_dragging: true,
            switch_delay_ms: 0,
            dead_corner_px: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyConfig {
    pub switch_mods: String,
    pub home: String,
    pub game: String,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            switch_mods: "Ctrl+Alt".into(),
            home: "Ctrl+Alt+Home".into(),
            game: "Ctrl+Alt+G".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipboardConfig {
    pub enabled: bool,
    /// Text/HTML/images larger than this are not synced automatically.
    pub max_auto_bytes: u64,
    /// When files are *cut*, delete the originals after the peer verified them.
    pub cut_moves: bool,
}

impl Default for ClipboardConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_auto_bytes: 100 * 1024 * 1024,
            cut_moves: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameConfig {
    /// Turn game mode on automatically for full-screen apps / listed games.
    pub auto_detect: bool,
    /// Executable names, e.g. `["valorant.exe", "cs2.exe"]`.
    pub games: Vec<String>,
}

impl Default for GameConfig {
    fn default() -> Self {
        Self {
            auto_detect: true,
            games: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateConfig {
    pub auto_check: bool,
    /// `owner/repo` on GitHub to check for releases.
    pub repo: String,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            auto_check: true,
            repo: "qtungnui07/input-lan-control".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub device_id: String,
    pub device_name: String,
    pub language: Language,
    pub port: u16,
    /// Where each paired device sits relative to this one.
    pub layout: BTreeMap<String, Side>,
    pub switching: SwitchingConfig,
    pub hotkeys: HotkeyConfig,
    pub clipboard: ClipboardConfig,
    pub game: GameConfig,
    /// Wake a sleeping peer when the cursor is pushed toward it.
    pub auto_wake: bool,
    pub update: UpdateConfig,
    pub autostart: bool,
    pub run_as_admin: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            device_id: String::new(),
            device_name: String::new(),
            language: Language::En,
            port: DEFAULT_PORT,
            layout: BTreeMap::new(),
            switching: SwitchingConfig::default(),
            hotkeys: HotkeyConfig::default(),
            clipboard: ClipboardConfig::default(),
            game: GameConfig::default(),
            auto_wake: true,
            update: UpdateConfig::default(),
            autostart: true,
            run_as_admin: false,
        }
    }
}

impl AppConfig {
    /// Load from disk, filling in a device id / name on first run.
    pub fn load_or_default(paths: &Paths) -> anyhow::Result<Self> {
        let mut cfg: AppConfig = match std::fs::read_to_string(paths.config_file()) {
            Ok(s) => toml::from_str(&s).unwrap_or_else(|e| {
                tracing::warn!("config.toml is invalid, using defaults: {e}");
                AppConfig::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => AppConfig::default(),
            Err(e) => return Err(e.into()),
        };
        let mut dirty = false;
        if cfg.device_id.is_empty() {
            cfg.device_id = uuid::Uuid::new_v4().to_string();
            dirty = true;
        }
        if cfg.device_name.is_empty() {
            cfg.device_name = default_device_name();
            dirty = true;
        }
        if dirty {
            cfg.save(paths)?;
        }
        Ok(cfg)
    }

    pub fn save(&self, paths: &Paths) -> anyhow::Result<()> {
        write_atomic(
            &paths.config_file(),
            toml::to_string_pretty(self)?.as_bytes(),
        )
    }

    pub fn switch_policy(&self) -> SwitchPolicy {
        SwitchPolicy {
            require_modifier: match self
                .switching
                .require_modifier
                .to_ascii_lowercase()
                .as_str()
            {
                "ctrl" => Some(Modifier::Ctrl),
                "shift" => Some(Modifier::Shift),
                "alt" => Some(Modifier::Alt),
                _ => None,
            },
            double_push: self.switching.double_push,
            block_while_dragging: self.switching.block_while_dragging,
            auto_wake: self.auto_wake,
            switch_delay: std::time::Duration::from_millis(
                self.switching.switch_delay_ms.min(5_000).into(),
            ),
            dead_corner: self.switching.dead_corner_px.min(1_000) as i32,
        }
    }

    /// Hotkeys from config; invalid entries fall back to the defaults.
    pub fn hotkeys(&self) -> Hotkeys {
        let d = Hotkeys::default();
        Hotkeys {
            switch_mods: parse_mods(&self.hotkeys.switch_mods).unwrap_or(d.switch_mods),
            home: Hotkey::parse(&self.hotkeys.home).unwrap_or(d.home),
            game: Hotkey::parse(&self.hotkeys.game).unwrap_or(d.game),
        }
    }

    /// First side not used by another device (Right, Left, Top, Bottom).
    pub fn free_side(&self) -> Option<Side> {
        [Side::Right, Side::Left, Side::Top, Side::Bottom]
            .into_iter()
            .find(|s| !self.layout.values().any(|v| v == s))
    }
}

pub fn default_device_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "ShareDesk".into())
}

/// A paired device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedDevice {
    pub device_id: String,
    pub name: String,
    /// SHA-256 of its TLS certificate (hex).
    pub fingerprint: String,
    /// MAC addresses, `AA:BB:CC:DD:EE:FF`.
    #[serde(default)]
    pub macs: Vec<String>,
    /// Last address it was reached at (used to reconnect before discovery).
    #[serde(default)]
    pub last_addr: Option<SocketAddr>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustStore {
    #[serde(default, rename = "device")]
    pub devices: Vec<TrustedDevice>,
}

impl TrustStore {
    pub fn load(paths: &Paths) -> anyhow::Result<Self> {
        match std::fs::read_to_string(paths.devices_file()) {
            Ok(s) => Ok(toml::from_str(&s)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, paths: &Paths) -> anyhow::Result<()> {
        write_atomic(
            &paths.devices_file(),
            toml::to_string_pretty(self)?.as_bytes(),
        )
    }

    pub fn get(&self, device_id: &str) -> Option<&TrustedDevice> {
        self.devices.iter().find(|d| d.device_id == device_id)
    }

    pub fn get_mut(&mut self, device_id: &str) -> Option<&mut TrustedDevice> {
        self.devices.iter_mut().find(|d| d.device_id == device_id)
    }

    /// Is `device_id` trusted with exactly this certificate fingerprint?
    pub fn is_trusted(&self, device_id: &str, fingerprint: &str) -> bool {
        self.get(device_id)
            .is_some_and(|d| d.fingerprint == fingerprint)
    }

    pub fn upsert(&mut self, dev: TrustedDevice) {
        match self.get_mut(&dev.device_id) {
            Some(d) => *d = dev,
            None => self.devices.push(dev),
        }
    }

    pub fn remove(&mut self, device_id: &str) -> bool {
        let before = self.devices.len();
        self.devices.retain(|d| d.device_id != device_id);
        before != self.devices.len()
    }
}

/// Write via a temp file + rename so a crash never leaves half a file.
pub fn write_atomic(path: &Path, data: &[u8]) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_run_creates_identity_and_persists() {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::under(d.path());
        let a = AppConfig::load_or_default(&paths).unwrap();
        assert!(!a.device_id.is_empty());
        assert!(!a.device_name.is_empty());
        let b = AppConfig::load_or_default(&paths).unwrap();
        assert_eq!(a, b, "second load reads the same identity");
    }

    #[test]
    fn partial_file_keeps_defaults() {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::under(d.path());
        write_atomic(
            &paths.config_file(),
            b"device_id = \"x\"\ndevice_name = \"PC\"\n[clipboard]\ncut_moves = true\n",
        )
        .unwrap();
        let c = AppConfig::load_or_default(&paths).unwrap();
        assert!(c.clipboard.cut_moves);
        assert!(c.clipboard.enabled);
        assert_eq!(c.port, DEFAULT_PORT);
        assert_eq!(c.hotkeys().home.to_string(), "Ctrl+Alt+Home");
    }

    #[test]
    fn invalid_hotkey_falls_back() {
        let mut c = AppConfig::default();
        c.hotkeys.home = "nonsense".into();
        assert_eq!(c.hotkeys().home.to_string(), "Ctrl+Alt+Home");
    }

    #[test]
    fn trust_store_round_trip() {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::under(d.path());
        let mut t = TrustStore::default();
        t.upsert(TrustedDevice {
            device_id: "b".into(),
            name: "Laptop".into(),
            fingerprint: "ff".into(),
            macs: vec!["AA:BB:CC:DD:EE:FF".into()],
            last_addr: Some("192.168.1.5:47810".parse().unwrap()),
        });
        t.save(&paths).unwrap();
        let t2 = TrustStore::load(&paths).unwrap();
        assert_eq!(t, t2);
        assert!(t2.is_trusted("b", "ff"));
        assert!(!t2.is_trusted("b", "ee"));
    }

    #[test]
    fn free_side_order() {
        let mut c = AppConfig::default();
        assert_eq!(c.free_side(), Some(Side::Right));
        c.layout.insert("b".into(), Side::Right);
        assert_eq!(c.free_side(), Some(Side::Left));
    }
}
