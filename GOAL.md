# GOAL — LAN Input Control (working name: **ShareDesk**)

## 1. Goal

A desktop app installed on two (or more) Windows PCs on the same LAN that lets **one mouse + keyboard control several machines**: move the cursor off the edge of PC A's screen and it continues on PC B, and typing goes to PC B. Plus a **shared clipboard** (text, links, images, **files**) — copy/cut on one PC, paste on the other.

- Language: **Rust** everywhere (core + UI).
- UI: **neo-brutalism** style like the reference design.
- Packaging: **MSI built with WiX**, installable over an older version when a new release ships.

## 2. Scope

**In scope (v1):**
- Windows 10 (LTSC included) and Windows 11, x64.
- Two or more PCs on the same LAN subnet.

**Out of scope (v1)** — the architecture stays open for later:
- macOS / Linux.
- Control over the Internet (not on the same LAN).
- Remote screen viewing (this is not remote desktop — only mouse, keyboard and clipboard are shared).

## 3. Features

### 3.1 Discover and connect automatically
- Find other PCs running the app with **mDNS/DNS-SD**, with **UDP broadcast** as a fallback.
- First pairing: PC A shows a **6-digit PIN**, PC B enters it → both exchange public keys and remember them (trust on first use). Afterwards they **reconnect automatically** with no action needed.
- Unpaired PCs only appear under "Nearby devices" and are **never allowed to control** this PC.
- Reconnect after a network drop, after waking from sleep, or after an IP change (DHCP).

### 3.2 Shared mouse / keyboard
- Capture input with low-level hooks (`WH_MOUSE_LL`, `WH_KEYBOARD_LL`) and replay it on the target with `SendInput`.
- **Switch machines through a screen edge**: arrange the virtual screens in the UI (PC B left/right/above/below PC A); support several monitors per PC and different DPI.
- **Hotkeys to switch** (default `Ctrl+Alt+→/←`, configurable) and a **hotkey to bring the cursor home** so it can never get "stuck".
- Avoid accidental switches: optionally only switch while holding a modifier, require pushing the edge twice, or block switching while dragging.
- Keep key state consistent: release every held key on the old PC when switching (no stuck Shift/Ctrl); sync Caps Lock/Num Lock.
- Support scrolling (vertical/horizontal), extra mouse buttons (back/forward) and media keys.
- Target latency: **< 10 ms** on wired LAN, **< 30 ms** over Wi-Fi (p95).

### 3.3 Clipboard and file transfer
- Two-way clipboard sync: **text, links, rich text/HTML, images**.
- **Files and folders**: copy/cut on PC A, move to PC B and press `Ctrl+V` in Explorer → the files are pasted into the open folder.
  - Use **delayed rendering** (`CFSTR_FILEDESCRIPTORW` + `CFSTR_FILECONTENTS`): data is transferred only when actually pasted, never upfront.
  - **Cut** = transfer, verify the checksum, then delete the original (can be turned off in settings; default is *copy only*, nothing deleted).
- Transfer progress UI: speed, % done, cancel button. Support files > 4 GB and resume after an interruption.
- Size limit for automatic sync (default 100 MB for large images/text; files only move when pasted).

### 3.4 Security
- Every connection **end-to-end encrypted** (TLS 1.3 over `rustls`/QUIC with the paired keys, or the Noise protocol).
- No relay server, no data sent to the Internet.
- Trusted device list; devices can be revoked (Forget device).
- Keystrokes are never logged.

### 3.5 UI (Rust)
- Framework: **Slint** (pure Rust, native, small binary, no WebView2 dependency — important because Windows LTSC often lacks WebView2).
- Style: **flat editorial / soft neo-brutalism**:
  - Layout split into cells by **1px black rules**, solid flat color blocks (pink, yellow) side by side, no gradients.
  - Primary buttons **solid black with white text**, small radius; hover shows a hard offset shadow.
  - Accents: black-outlined **blob** shapes and black-outlined pill **stickers/badges**.
  - No blurred shadows, no gradients, no glassmorphism.
- Screens:
  1. **Home** — connection status, which PC is being controlled, latency.
  2. **Devices** — discovered PCs, PIN pairing, forget device.
  3. **Screen layout** — drag screens around to arrange them.
  4. **Transfers** — running transfers and history.
  5. **Settings** — hotkeys, clipboard, game mode (game list), auto wake, automatic updates, start with Windows, language (EN/VI).
- **System tray icon**: quick menu, keeps running in the background when the window is closed.

### 3.6 Remote wake (Wake-on-LAN)
- Store the **MAC address** of each PC's network adapter when pairing.
- **Only one trigger**: the "Auto wake" option in Settings (on by default). Pushing the cursor through a screen edge (or using the switch hotkey) toward a sleeping PC → send a magic packet (UDP broadcast port 9, repeated 3 times, on every adapter), show a "Waking up…" sticker and connect automatically once the PC is up. No manual button, no scheduled or event-based wake.
- The target must **still have power and be connected to the network**; a PC that is offline or unplugged cannot be woken — the UI shows "No response" after 60 seconds.
- A **Wake-on-LAN guide**: how to enable WoL in BIOS and Device Manager (`Wake on Magic Packet`), and turn off *Fast Startup* if needed.
- **Limits stated in the UI**: reliably works for PCs on a **LAN cable** in Sleep/Hibernate (and Shutdown if the BIOS supports it). **Wi-Fi-only** laptops usually **cannot** be woken (depends on hardware / Modern Standby).

### 3.7 Game mode
- Turns on automatically when the controlling PC runs an **exclusive full-screen** app or a game from the list (the user adds `.exe` names); a hotkey toggles it manually (default `Ctrl+Alt+G`).
- While on:
  - **Lock the cursor** on the current PC: touching a screen edge does not switch (hotkeys only).
  - Send **relative mouse motion (raw input, non-absolute `MOUSEEVENTF_MOVE`)** when controlling the other PC so FPS games turn the camera correctly.
  - **Pause clipboard sync and file transfers** so they do not take bandwidth/CPU.
  - Prioritize the input stream (lowest latency) and turn off UI animations.
- Show a "GAME MODE" badge in the tray and on the home page.

### 3.8 Check for and install new versions
- Check **GitHub Releases** at startup and every 24 hours (can be turned off in Settings); a "Check now" button.
- New version → "Version x.y.z" sticker on the home page + a tray notification, with the changelog (from the release notes).
- The user clicks "Update" → download the MSI in the background (with progress), **verify its SHA-256** against the checksum file attached to the release → run `msiexec /i … /passive` → the app reopens after installing. Never install without the user's consent.
- Do not update during game mode or a file transfer (postpone and remind later).
- With several paired PCs: the first PC to update tells the others; when the **protocol versions differ**, show "Update the other PC" instead of failing to connect silently.

### 3.9 Packaging and installation (WiX)
- Build the MSI with the **WiX Toolset** (`cargo-wix` or the WiX v4+ CLI).
- **Install over / upgrade**: fixed `UpgradeCode` + `MajorUpgrade` → installing a new version removes the old one, **keeping settings and paired devices** (stored in `%APPDATA%`). Block downgrades with a clear message.
- The installer adds a **Windows Firewall rule** for the app (removed on uninstall).
- Start with Windows, Start Menu shortcut.
- The version comes from `Cargo.toml` (semver) — a single source of truth.

## 4. Proposed architecture

```
crates/
  core/        # protocol, crypto, pairing, connection state machine
  discovery/   # mDNS + UDP broadcast
  input/       # hooks + SendInput (Windows), abstract traits for future ports
  clipboard/   # clipboard sync + delayed rendering for files
  transfer/    # chunked file transfer, checksum, resume
  app/         # binary: Slint UI + tray + wiring
installer/     # WiX .wxs files
```

- Async runtime: `tokio`.
- Transport: **QUIC (`quinn`)** — one high-priority stream for input (low latency), separate streams for clipboard/files so large files never make the cursor stutter.
- Config: TOML in `%APPDATA%\ShareDesk\`.
- Logs: `tracing`, rotating files in `%LOCALAPPDATA%\ShareDesk\logs\`.

## 5. Definition of Done

1. `cargo build --release` is clean; `cargo clippy -- -D warnings` and `cargo fmt --check` pass.
2. Unit tests for the protocol, crypto/pairing, chunking/checksum/resume, and coordinate mapping between monitors/DPI.
3. **An integration test running two instances on one machine** (different ports, simulated input) covering: discovery → pairing → input events → text/image clipboard sync → a 1 GB file transfer with a matching checksum.
4. A script builds `ShareDesk-x.y.z-x64.msi`; test: install 0.1.0 → install 0.1.1 over it → the app runs, settings are intact, a single entry in "Apps & features".
5. GitHub Actions (Windows runner): build + test + MSI packaging, attaching the MSI to the Release when a `v*` tag is pushed.
6. `README.md` covers installation, pairing, troubleshooting (firewall, admin rights) and a **manual test checklist on two real PCs** (the agent cannot check that part itself).
7. Every screen follows the design guidelines — all colors/font sizes/spacing come from tokens in `theme.slint`, nothing hard-coded; screenshots of every page in `docs/screenshots/`.
8. Unit tests for: the WoL magic packet format and that it is only sent when the cursor moves toward a sleeping PC; game-mode logic (edge lock, relative mouse, clipboard paused); version comparison + SHA-256 check in the updater (a file with a wrong checksum must be rejected).
9. The CI release attaches `ShareDesk-x.y.z-x64.msi` **and** `ShareDesk-x.y.z-x64.msi.sha256` for the updater.

## 6. Milestones

1. **M1 – Foundation**: workspace, protocol, QUIC + crypto, discovery, PIN pairing (no UI yet, CLI).
2. **M2 – Input**: hooks, switching through screen edges, hotkeys, releasing keys on switch, **game mode**.
3. **M3 – Clipboard**: text/links/HTML/images.
4. **M4 – Files**: delayed rendering, chunked transfer, progress, resume, cut.
5. **M5 – Slint UI** following the design guidelines + tray + **Wake-on-LAN**.
6. **M6 – WiX installer** + upgrades + firewall + CI release + **auto-update**.

## 7. Known limitations (documented in the README)

- The app usually **cannot control windows running as administrator** or the UAC/lock screen (Windows UIPI). Workaround: a "Run as administrator" option; supporting the lock screen needs a signed Windows Service → a later version.
- `Ctrl+Alt+Del` cannot be simulated.
- An unsigned MSI triggers a SmartScreen warning.

## 8. Ideas for later (backlog, not in v1)

- **Drag and drop files across screens**: drag a file from Explorer on PC A through the screen edge and drop it on PC B.
- Shared **clipboard history** (the app's own Win+V).
- **Sync lock/sleep**: locking PC A also locks PC B.
- **Show battery/CPU** of the other PC in the tray (handy for laptops).
- **Audio sharing** (play PC B's sound on PC A's speakers).
- **macOS/Linux ports** thanks to the abstracted `input`/`clipboard` traits.
- **Quick send**: right-click a file → "Send to …".
- **Cursor locator** (a flash effect) right after switching to another PC.
