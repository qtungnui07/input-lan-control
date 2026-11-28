# ShareDesk

**One mouse. Every machine.** Use a single mouse and keyboard across several Windows PCs on the same LAN: push the cursor past the screen edge to jump to the next machine, copy on one PC and paste on the other — files included.

![Home](docs/screenshots/home.png)

| Devices | Screen layout | Transfers |
|---|---|---|
| ![](docs/screenshots/devices.png) | ![](docs/screenshots/layout.png) | ![](docs/screenshots/transfers.png) |

## Features

- **Shared mouse & keyboard** — switch machines through any screen edge (left/right/top/bottom), with multi-monitor and mixed-DPI support; `Ctrl+Alt+←/→/↑/↓` jumps to a machine, `Ctrl+Alt+Home` always brings control back.
- **No accidental switching** — optionally switch only while holding Ctrl/Shift/Alt, require a double push on the edge, never switch while dragging. Every held key is released when control moves (no stuck Shift/Ctrl); Caps/Num Lock are kept in sync.
- **Finds and connects by itself** — mDNS/DNS-SD plus a UDP broadcast fallback; pair once with a **6-digit PIN**, then it reconnects automatically (after sleep or an IP change too).
- **Shared clipboard** — text, links, rich text (HTML), images.
- **Copy/cut files → paste on the other PC** — `Ctrl+V` in Explorer; data is transferred **only when you paste** (delayed rendering), with progress, speed, cancel, **resume after a network drop**, **SHA-256** verification and files larger than 4 GB. *Cut* = move (optional, off by default): originals are deleted only after the other PC received and verified everything.
- **Game mode** — turns on for full-screen games (or games on your list), `Ctrl+Alt+G` toggles it: the cursor stays put (switch with hotkeys only), relative mouse for FPS games, clipboard and transfers paused, UI animations off.
- **Auto wake** — pushing the cursor toward a sleeping PC sends Wake-on-LAN (see [Wake-on-LAN](#wake-on-lan)).
- **Self-update** — checks GitHub Releases daily, installs only when you click "Update", verifies the MSI's SHA-256 first; tells you which PC to update when two machines speak different protocol versions.
- **Secure** — every connection is end-to-end encrypted (QUIC + TLS 1.3, mutual authentication, certificate fingerprints pinned at pairing). No relay server, nothing sent to the Internet (apart from the update check on GitHub). Keystrokes are never logged.

## Install

1. Download `ShareDesk-x.y.z-x64.msi` from [Releases](https://github.com/qtungnui07/input-lan-control/releases) and run it on **each** PC (Windows 10/11 x64, LTSC included).
2. Windows SmartScreen may warn because the installer is not code-signed → **More info → Run anyway**.
3. The installer puts ShareDesk in `Program Files\ShareDesk`, opens the firewall for it, adds a Start Menu shortcut and starts it with Windows.

To upgrade, just install the newer MSI over the old one — settings and paired devices (`%APPDATA%\ShareDesk`) are kept. Installing an older version over a newer one is blocked.

## Pairing

1. Open ShareDesk on both PCs (same LAN). The other PC shows up under **Devices → Nearby devices**.
2. On PC A click **Pair**. PC B shows a **6-digit PIN**.
3. Type the PIN on PC A. Done — B is placed to the **right** of A by default (and B places A on its left). Change it on the **Layout** page by dragging; the other PC follows automatically.

Other PC not showing up? Use **Add by IP** on the Devices page and see [Troubleshooting](#troubleshooting).

## Usage

| To… | Do this |
|---|---|
| Go to the next machine | Push the cursor past that screen edge, or `Ctrl+Alt+arrow` |
| Come back | Push the cursor back, or `Ctrl+Alt+Home` (always works) |
| Copy text/images | Copy as usual, press `Ctrl+V` on the other PC |
| Move files | Copy/Cut files or folders in Explorer, open any folder on the other PC and press `Ctrl+V` |
| Game mode | `Ctrl+Alt+G`, the tray menu, or let it turn on by itself |

Closing the window keeps ShareDesk running in the tray; quit from the tray menu → **Quit**. All hotkeys can be changed in **Settings**. The UI is in English by default; turn off **Settings → System → English** for Vietnamese.

## Wake-on-LAN

ShareDesk wakes a PC in **one** way only: enable **Settings → Auto wake**, then push the cursor (or use the switch hotkey) toward the sleeping PC. There is no manual button and no scheduled wake-up.

The PC to be woken must:

1. **Have power** and be **on a LAN cable** (a PC that is offline or unplugged cannot be woken — after 60 seconds ShareDesk shows "No response").
2. Have Wake-on-LAN enabled in **BIOS/UEFI** (often called *Wake on LAN*, *Power On By PCI-E* or *Resume by LAN*).
3. In **Device Manager → Network adapters → (your adapter) → Properties**:
   - **Power Management** tab: enable *Allow this device to wake the computer* and *Only allow a magic packet to wake the computer*;
   - **Advanced** tab: enable *Wake on Magic Packet*.
4. To wake it from *Shut down*: turn off **Fast Startup** (Control Panel → Power Options → Choose what the power buttons do).

It reliably works from Sleep/Hibernate over a LAN cable. **Wi-Fi-only laptops usually cannot be woken** (depends on hardware / Modern Standby). ShareDesk learns MAC addresses automatically when the PCs connect — nothing to type in.

## Troubleshooting

- **The other PC does not appear**: both PCs must be on the same subnet. Make sure the firewall allows ShareDesk (the installer adds a rule; a hand-built copy makes Windows ask). Ports: **UDP 47810** (QUIC connection), **UDP 47811** (discovery beacon), **UDP 5353** (mDNS). Office/hotel networks often block broadcast → use **Add by IP**.
- **A window cannot be controlled** (Task Manager, apps running as administrator, UAC prompts): a Windows limit (UIPI). Enable **Settings → Run as administrator** on the controlled PC.
- **A key seems stuck**: press `Ctrl+Alt+Home` — ShareDesk releases every key held on the other PC.
- **"Incompatible: update …"**: the two PCs speak different protocol versions; update the PC it names.
- **Logs**: `%LOCALAPPDATA%\ShareDesk\logs` (Settings → Open log folder). Set the environment variable `SHAREDESK_LOG=debug` for more detail.

## Known limitations

- Windows 10/11 x64 only for now (the code is layered so macOS/Linux can be added later).
- The lock screen / UAC secure desktop cannot be controlled; `Ctrl+Alt+Del` cannot be simulated.
- Controlling administrator windows requires ShareDesk to run as administrator (UIPI).
- The MSI is not code-signed → SmartScreen warning.
- Wake-on-LAN over Wi-Fi usually does not work.

<details>
<summary><b>Manual test checklist on two real PCs</b></summary>

These cannot be automated (they need two PCs and a real mouse/keyboard). Go through them in order:

**Install & connect**
- [ ] Install the MSI on PC A and B; both have the Start Menu shortcut, tray icon and a "ShareDesk" firewall rule.
- [ ] Within 10 seconds A sees B under "Nearby devices" and vice versa.
- [ ] Pairing: a **wrong** PIN is rejected and B shows a new code; the right PIN → both say "Paired".
- [ ] Restart B → A reconnects by itself, no re-pairing.

**Mouse & keyboard**
- [ ] Push the cursor past A's right edge → it appears on B's left edge at the same relative height; type into Notepad on B.
- [ ] Push back → back on A. With two monitors on A, the seam between them does **not** switch machines.
- [ ] Hold Shift on A, switch to B, release Shift → Shift is not stuck on B. Caps Lock on at A → also on at B.
- [ ] Vertical/horizontal scrolling, back/forward mouse buttons and media keys work on B.
- [ ] `Ctrl+Alt+Home` while on B → instantly back on A.
- [ ] Enable "Push the edge twice" → one touch does not switch, two quick pushes do. Dragging a window to the edge does not switch.
- [ ] Latency: the sticker on the Devices page shows ≤ 10 ms over a LAN cable, ≤ 30 ms over Wi-Fi; moving the cursor on B feels smooth.

**Clipboard & files**
- [ ] Copy text/a link on A → `Ctrl+V` on B pastes it. Copy an image (Paint/browser) → paste into Paint on B.
- [ ] Copy a folder with many files plus a file > 4 GB on A → `Ctrl+V` in Explorer on B: the Transfers page shows progress/speed; results are identical (compare with `Get-FileHash`).
- [ ] Unplug the network mid-transfer for ≤ 60 seconds, plug it back → the transfer resumes instead of restarting.
- [ ] Click Cancel mid-transfer → it stops on both PCs.
- [ ] Enable "Cut here + paste there = move" on A, cut a file → paste on B → the original on A is deleted **after** B received it. With the option off, the original stays.

**Game mode**
- [ ] Start a full-screen game on A → GAME MODE badge; pushing the edge does not switch; `Ctrl+Alt+→` still does; clipboard is not synced.
- [ ] An FPS game on B, controlled from A → the camera turns correctly (relative mouse).
- [ ] `Ctrl+Alt+G` toggles it manually.

**Wake**
- [ ] Put B (LAN cable, WoL enabled) to sleep → on A push the cursor toward B → "Waking up…" → B wakes and reconnects.
- [ ] Unplug B's power/cable → push the cursor → "No response" after 60 seconds.

**Updates**
- [ ] Publish a new release on GitHub → in the app: "Version x.y.z is available" banner, see what's new, click Update → downloads, installs, reopens; settings kept; one entry in Apps & features.
- [ ] Clicking Update during a game or a transfer postpones it.

</details>

## Development

Requires: Rust stable (MSVC), .NET SDK 8+ (for WiX v5 — installed locally with `dotnet tool restore`).

```powershell
cargo test --workspace                      # all tests, incl. two nodes transferring 1 GiB
$env:SHAREDESK_TEST_FILE_MB=64; cargo test  # faster
cargo test -p sharedesk-clipboard --test explorer_paste -- --ignored  # paste via the real clipboard (overwrites it!)
cargo run -p sharedesk-app -- --data-dir .\tmp-data   # run without touching %APPDATA% or the registry
cargo run -p sharedesk-app -- --screenshots docs\screenshots
.\scripts\build-msi.ps1                     # → dist\ShareDesk-x.y.z-x64.msi + .sha256
.\scripts\test-upgrade.ps1                  # (admin) install → upgrade → downgrade blocked → uninstall
```

Releasing: bump `version` in `Cargo.toml` (`[workspace.package]`), commit, `git tag vX.Y.Z && git push --tags` → GitHub Actions builds and attaches the MSI + SHA-256 to the Release; installed copies pick up the new version by themselves.

```
crates/
  core/       protocol, PIN pairing (SPAKE2), QUIC/TLS, engine, switching logic, WoL, game mode, updater core
  discovery/  mDNS + UDP beacon
  input/      mouse/keyboard hooks + SendInput (Windows), monitors/DPI, game detection, MAC addresses
  clipboard/  Windows clipboard + virtual files (FileGroupDescriptorW/FileContents)
  transfer/   chunked file transfer, SHA-256, resume
  app/        Slint UI, tray icon, self-update
installer/    WiX v5 (.wxs)
```

Every UI color, font size and spacing comes from the tokens in `crates/app/ui/theme.slint`.

## License

MIT — see [LICENSE](LICENSE). Inter font: SIL Open Font License ([OFL.txt](crates/app/ui/fonts/OFL.txt)).
