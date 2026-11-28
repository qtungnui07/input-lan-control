//! Glue between the engine and the Slint UI.

use crate::updater::{self, Release};
use crate::{system, App, AppWindow, I18n, PeerRow, ScreenBox, Theme, TransferRow, UsedSides};
use parking_lot::Mutex;
use sharedesk_core::config::{Language, Paths};
use sharedesk_core::engine::{
    Event, Node, PeerInfo, PeerStatus, TransferInfo, TransferState, WakeState,
};
use sharedesk_core::layout::{bounds, Monitor, Rect, Side};
use sharedesk_core::update::PeerVersion;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel, Weak};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

pub const WOL_HELP_URL: &str = "https://github.com/qtungnui07/input-lan-control#wake-on-lan";

/// State shared by UI callbacks.
pub struct Ctx {
    pub node: Node,
    pub paths: Paths,
    pub window: Weak<AppWindow>,
    /// Peer whose pairing request we are showing a PIN for.
    pub pin_for: Mutex<Option<String>>,
    pub pending_update: Mutex<Option<Release>>,
    /// `--data-dir` mode: never touch the registry.
    pub portable: bool,
}

fn t(en: bool, vi: &str, en_text: &str) -> String {
    if en { en_text } else { vi }.to_string()
}

pub fn human_bytes(n: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

fn side_str(s: Option<Side>) -> &'static str {
    match s {
        Some(Side::Left) => "left",
        Some(Side::Right) => "right",
        Some(Side::Top) => "top",
        Some(Side::Bottom) => "bottom",
        None => "none",
    }
}

pub fn parse_side(s: &str) -> Option<Side> {
    match s {
        "left" => Some(Side::Left),
        "right" => Some(Side::Right),
        "top" => Some(Side::Top),
        "bottom" => Some(Side::Bottom),
        _ => None,
    }
}

fn version_note(v: PeerVersion, en: bool) -> String {
    match v {
        PeerVersion::Same => String::new(),
        PeerVersion::PeerNewer => t(
            en,
            "Máy kia dùng bản mới hơn — hãy cập nhật máy này.",
            "The other PC runs a newer version — update this one.",
        ),
        PeerVersion::PeerOlder => t(
            en,
            "Máy kia dùng bản cũ hơn — nên cập nhật máy kia.",
            "The other PC runs an older version — consider updating it.",
        ),
        PeerVersion::Incompatible { peer_newer: true } => t(
            en,
            "Không tương thích: hãy cập nhật máy này.",
            "Incompatible: update this PC.",
        ),
        PeerVersion::Incompatible { peer_newer: false } => t(
            en,
            "Không tương thích: hãy cập nhật máy kia.",
            "Incompatible: update the other PC.",
        ),
    }
}

/// Monitors of one machine for the layout page, scaled to its desktop, with
/// the outer edges on `links` sides marked as where the cursor crosses.
/// Returns the boxes and the desktop's width / height.
pub fn screen_boxes(monitors: &[Monitor], links: &[Side]) -> (ModelRc<ScreenBox>, f32) {
    let known = !monitors.is_empty();
    let rects: Vec<Rect> = if known {
        monitors.iter().map(|m| m.rect).collect()
    } else {
        // Not reported yet (offline peer): draw one generic screen.
        vec![Rect::new(0, 0, 1920, 1080)]
    };
    let b = bounds(&rects);
    let (bw, bh) = (b.width().max(1) as f32, b.height().max(1) as f32);
    let boxes: Vec<ScreenBox> = rects
        .iter()
        .map(|r| ScreenBox {
            x: (r.left - b.left) as f32 / bw,
            y: (r.top - b.top) as f32 / bh,
            w: r.width() as f32 / bw,
            h: r.height() as f32 / bh,
            label: if known {
                format!("{} × {}", r.width(), r.height()).into()
            } else {
                SharedString::new()
            },
            link_left: links.contains(&Side::Left) && r.left == b.left,
            link_right: links.contains(&Side::Right) && r.right == b.right,
            link_top: links.contains(&Side::Top) && r.top == b.top,
            link_bottom: links.contains(&Side::Bottom) && r.bottom == b.bottom,
        })
        .collect();
    (ModelRc::new(VecModel::from(boxes)), bw / bh)
}

pub fn used_sides_of(sides: &[Side]) -> UsedSides {
    UsedSides {
        left: sides.contains(&Side::Left),
        right: sides.contains(&Side::Right),
        top: sides.contains(&Side::Top),
        bottom: sides.contains(&Side::Bottom),
    }
}

fn opposite(s: Side) -> Side {
    match s {
        Side::Left => Side::Right,
        Side::Right => Side::Left,
        Side::Top => Side::Bottom,
        Side::Bottom => Side::Top,
    }
}

pub fn peer_row(p: &PeerInfo, controlling: Option<&str>, en: bool) -> PeerRow {
    // The peer's edge facing us is the one the cursor arrives through.
    let facing: Vec<Side> = p
        .side
        .filter(|_| p.paired)
        .map(opposite)
        .into_iter()
        .collect();
    let (screens, aspect) = screen_boxes(&p.screens, &facing);
    let status = if !p.paired {
        "new"
    } else {
        match p.status {
            PeerStatus::Online => "online",
            PeerStatus::Offline => "offline",
            PeerStatus::Waking => "waking",
            PeerStatus::NoResponse => "noresponse",
        }
    };
    PeerRow {
        id: p.device_id.clone().into(),
        name: p.name.clone().into(),
        status: status.into(),
        paired: p.paired,
        connected: p.connected,
        latency: p
            .latency_ms
            .filter(|_| p.connected)
            .map(|ms| format!("{ms} ms"))
            .unwrap_or_default()
            .into(),
        side: side_str(p.side).into(),
        version_note: version_note(p.version, en).into(),
        fingerprint: p.short_fingerprint.clone().unwrap_or_default().into(),
        address: p
            .addrs
            .first()
            .map(|a| a.ip().to_string())
            .unwrap_or_default()
            .into(),
        pairing: p.pairing,
        is_controlled: controlling == Some(p.device_id.as_str()),
        screens,
        aspect,
    }
}

pub fn transfer_row(x: &TransferInfo, en: bool) -> TransferRow {
    let (state, error) = match &x.state {
        TransferState::Running => ("running", String::new()),
        TransferState::Done => ("done", String::new()),
        TransferState::Cancelled => ("cancelled", String::new()),
        TransferState::Failed(e) => ("failed", e.clone()),
    };
    TransferRow {
        id: x.id.to_string().into(),
        title: x.title.clone().into(),
        peer: x.peer_name.clone().into(),
        outgoing: x.outgoing,
        progress: x.fraction(),
        amount: format!("{} / {}", human_bytes(x.done), human_bytes(x.total)).into(),
        speed: format!("{}/s", human_bytes(x.bytes_per_sec() as u64)).into(),
        state: state.into(),
        error: if error.is_empty() {
            SharedString::new()
        } else {
            t(en, "Lỗi: ", "Error: ").to_string().into()
        } + error.as_str(),
    }
}

/// Re-read everything from the node into the window.
pub fn refresh(w: &AppWindow, node: &Node) {
    let app = w.global::<App>();
    let en = w.global::<I18n>().get_en();
    let peers = node.peers();
    let (controlling, controlled_by) = node.control_state();
    let name_of = |id: &Option<String>| {
        id.as_ref()
            .map(|id| {
                peers
                    .iter()
                    .find(|p| &p.device_id == id)
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| id.clone())
            })
            .unwrap_or_default()
    };
    app.set_controlling(name_of(&controlling).into());
    app.set_controlled_by(name_of(&controlled_by).into());
    let paired: Vec<PeerRow> = peers
        .iter()
        .filter(|p| p.paired)
        .map(|p| peer_row(p, controlling.as_deref(), en))
        .collect();
    let nearby: Vec<PeerRow> = peers
        .iter()
        .filter(|p| !p.paired)
        .map(|p| peer_row(p, controlling.as_deref(), en))
        .collect();
    app.set_paired_count(paired.len() as i32);
    let used_sides: Vec<Side> = peers
        .iter()
        .filter(|p| p.paired)
        .filter_map(|p| p.side)
        .collect();
    let (local, aspect) = screen_boxes(&node.local_screens(), &used_sides);
    app.set_local_screens(local);
    app.set_local_aspect(aspect);
    app.set_used_sides(used_sides_of(&used_sides));
    app.set_online_count(paired.iter().filter(|p| p.status == "online").count() as i32);
    app.set_paired_peers(ModelRc::new(VecModel::from(paired)));
    app.set_nearby_peers(ModelRc::new(VecModel::from(nearby)));
    let mut transfers = node.transfers();
    transfers.sort_by_key(|t| std::cmp::Reverse(t.started));
    app.set_transfers(ModelRc::new(VecModel::from(
        transfers
            .iter()
            .map(|x| transfer_row(x, en))
            .collect::<Vec<_>>(),
    )));
    let game = node.game_mode();
    app.set_game_mode(game);
    w.global::<Theme>().set_animations(!game);
}

pub fn load_settings(w: &AppWindow, node: &Node) {
    let c = node.config();
    let app = w.global::<App>();
    app.set_device_name(c.device_name.clone().into());
    app.set_set_device_name(c.device_name.clone().into());
    app.set_set_autostart(c.autostart);
    app.set_set_admin(c.run_as_admin);
    app.set_set_clipboard(c.clipboard.enabled);
    app.set_set_cut_moves(c.clipboard.cut_moves);
    app.set_set_max_mb(
        (c.clipboard.max_auto_bytes / (1024 * 1024))
            .to_string()
            .into(),
    );
    app.set_set_game_auto(c.game.auto_detect);
    app.set_set_games(c.game.games.join(", ").into());
    app.set_set_auto_wake(c.auto_wake);
    app.set_set_auto_update(c.update.auto_check);
    app.set_set_double_push(c.switching.double_push);
    app.set_set_block_drag(c.switching.block_while_dragging);
    app.set_set_switch_delay(c.switching.switch_delay_ms as i32);
    app.set_set_dead_corner(c.switching.dead_corner_px as i32);
    app.set_set_require_mod(c.switching.require_modifier.clone().into());
    app.set_set_switch_mods(c.hotkeys.switch_mods.clone().into());
    app.set_set_hotkey_home(c.hotkeys.home.clone().into());
    app.set_set_hotkey_game(c.hotkeys.game.clone().into());
    let en = c.language == Language::En;
    app.set_set_english(en);
    w.global::<I18n>().set_en(en);
}

pub fn toast(w: &AppWindow, msg: impl Into<SharedString>) {
    let app = w.global::<App>();
    let msg = msg.into();
    app.set_toast(msg.clone());
    let weak = w.as_weak();
    slint::Timer::single_shot(Duration::from_secs(4), move || {
        if let Some(w) = weak.upgrade() {
            if w.global::<App>().get_toast() == msg {
                w.global::<App>().set_toast(SharedString::new());
            }
        }
    });
}

fn en(w: &AppWindow) -> bool {
    w.global::<I18n>().get_en()
}

/// React to an engine event (runs on the UI thread).
pub fn on_event(w: &AppWindow, ctx: &Ctx, e: Event) {
    let app = w.global::<App>();
    let en = en(w);
    match e {
        Event::PairingPin { peer, name, pin } => {
            *ctx.pin_for.lock() = Some(peer);
            app.set_pin_peer(name.into());
            app.set_pin_code(format!("{} {}", &pin[..3], &pin[3..]).into());
            app.set_pin_show(true);
            if let Some(win) = ctx.window.upgrade() {
                let _ = win.show();
            }
        }
        Event::PairingFinished {
            peer,
            name,
            ok,
            error,
        } => {
            if ctx.pin_for.lock().as_deref() == Some(peer.as_str()) {
                app.set_pin_show(false);
                *ctx.pin_for.lock() = None;
            }
            let entering = app.get_pin_entry() && app.get_pin_entry_id() == peer.as_str();
            if ok {
                if entering {
                    app.set_pin_entry(false);
                }
                toast(
                    w,
                    t(
                        en,
                        &format!("Đã ghép đôi với {name}"),
                        &format!("Paired with {name}"),
                    ),
                );
            } else if entering {
                app.set_pin_busy(false);
                let timeout = error.as_deref() == Some("timeout");
                if timeout {
                    app.set_pin_entry(false);
                    toast(w, t(en, "Hết thời gian ghép đôi", "Pairing timed out"));
                } else {
                    // The PIN is single-use: ask for a fresh one.
                    app.set_pin_error(
                        t(
                            en,
                            &format!("Sai mã PIN. {name} đã hiện mã mới, hãy nhập lại."),
                            &format!("Wrong PIN. {name} now shows a new code, try again."),
                        )
                        .into(),
                    );
                    let _ = ctx.node.request_pairing(&peer);
                }
            }
        }
        Event::ControlChanged => {
            let (_, by) = ctx.node.control_state();
            if by.is_some() && !app.get_controlled_by().is_empty() {
                // nothing extra
            }
        }
        Event::GameMode(on) => {
            app.set_game_mode(on);
            w.global::<Theme>().set_animations(!on);
            toast(
                w,
                if on {
                    t(en, "Đã bật game mode", "Game mode on")
                } else {
                    t(en, "Đã tắt game mode", "Game mode off")
                },
            );
        }
        Event::ClipboardReceived { from, kind } => {
            let name = ctx
                .node
                .peers()
                .into_iter()
                .find(|p| p.device_id == from)
                .map(|p| p.name)
                .unwrap_or(from);
            let what = match (kind, en) {
                ("files", false) => "file",
                ("image", false) => "ảnh",
                ("text", _) => "text",
                ("html", _) => "rich text",
                ("files", true) => "files",
                ("image", true) => "an image",
                _ => kind,
            };
            app.set_last_clip(
                t(
                    en,
                    &format!("Vừa nhận {what} từ {name}. Ctrl+V để dán."),
                    &format!("Received {what} from {name}. Press Ctrl+V to paste."),
                )
                .into(),
            );
        }
        Event::Wake { peer, state } => {
            let name = ctx
                .node
                .peers()
                .into_iter()
                .find(|p| p.device_id == peer)
                .map(|p| p.name)
                .unwrap_or(peer);
            let msg = match state {
                WakeState::Waking => t(
                    en,
                    &format!("Đang đánh thức {name}…"),
                    &format!("Waking {name}…"),
                ),
                WakeState::Awake => t(
                    en,
                    &format!("{name} đã thức dậy"),
                    &format!("{name} is awake"),
                ),
                WakeState::NoResponse => t(
                    en,
                    &format!("{name} không phản hồi. Kiểm tra dây mạng và cài đặt Wake-on-LAN."),
                    &format!("{name} did not respond. Check the cable and Wake-on-LAN settings."),
                ),
            };
            toast(w, msg);
        }
        Event::PeersChanged | Event::TransfersChanged => {}
    }
    refresh(w, &ctx.node);
}

pub fn check_update(ctx: &Arc<Ctx>, manual: bool) {
    let Some(w) = ctx.window.upgrade() else {
        return;
    };
    let en = en(&w);
    if !manual && ctx.node.game_mode() {
        return;
    }
    let app = w.global::<App>();
    app.set_update_state("checking".into());
    app.set_update_message(t(en, "Đang kiểm tra…", "Checking…").into());
    let repo = ctx.node.config().update.repo;
    let weak = ctx.window.clone();
    let ctx2 = ctx.clone();
    std::thread::spawn(move || {
        let result = updater::check(&repo);
        let _ = weak.upgrade_in_event_loop(move |w| {
            let app = w.global::<App>();
            match result {
                Ok(Some(rel)) => {
                    app.set_update_available(true);
                    app.set_update_version(rel.version.clone().into());
                    app.set_update_notes(
                        if rel.notes.is_empty() {
                            t(en, "(không có ghi chú)", "(no release notes)")
                        } else {
                            rel.notes.clone()
                        }
                        .into(),
                    );
                    app.set_update_state(SharedString::new());
                    app.set_update_message(SharedString::new());
                    *ctx2.pending_update.lock() = Some(rel);
                }
                Ok(None) => {
                    app.set_update_state("uptodate".into());
                    app.set_update_message(
                        t(en, "Đang dùng bản mới nhất", "You're up to date").into(),
                    );
                }
                Err(e) => {
                    tracing::warn!("update check failed: {e:#}");
                    app.set_update_state("error".into());
                    app.set_update_message(
                        t(
                            en,
                            "Không kiểm tra được bản mới",
                            "Could not check for updates",
                        )
                        .into(),
                    );
                }
            }
        });
    });
}

fn install_update(ctx: &Arc<Ctx>) {
    let Some(w) = ctx.window.upgrade() else {
        return;
    };
    let en = en(&w);
    let app = w.global::<App>();
    let busy_transfer = ctx
        .node
        .transfers()
        .iter()
        .any(|x| x.state == TransferState::Running);
    if ctx.node.game_mode() || busy_transfer {
        app.set_update_state("postponed".into());
        app.set_update_message(
            t(
                en,
                "Đang chơi game hoặc chuyển file — hãy cập nhật sau.",
                "Game or transfer in progress — update later.",
            )
            .into(),
        );
        return;
    }
    let Some(rel) = ctx.pending_update.lock().clone() else {
        return;
    };
    app.set_update_state("downloading".into());
    app.set_update_progress(0.0);
    app.set_update_message(t(en, "Đang tải…", "Downloading…").into());
    let dir = ctx.paths.update_dir();
    let weak = ctx.window.clone();
    std::thread::spawn(move || {
        let w2 = weak.clone();
        let mut last = 0.0f32;
        let result = updater::download(&rel, &dir, |p| {
            if p - last > 0.01 {
                last = p;
                let _ = w2.upgrade_in_event_loop(move |w| w.global::<App>().set_update_progress(p));
            }
        });
        let _ = weak.upgrade_in_event_loop(move |w| {
            let app = w.global::<App>();
            match result.and_then(|msi| updater::install_and_restart(&msi)) {
                Ok(()) => {
                    app.set_update_state("installing".into());
                    app.set_update_progress(1.0);
                    app.set_update_message(t(en, "Đang cài đặt…", "Installing…").into());
                    slint::Timer::single_shot(Duration::from_millis(500), || {
                        let _ = slint::quit_event_loop();
                    });
                }
                Err(e) => {
                    tracing::warn!("update failed: {e:#}");
                    app.set_update_state("error".into());
                    app.set_update_message(format!("{e}").into());
                }
            }
        });
    });
}

fn save_settings(w: &AppWindow, ctx: &Ctx) {
    let app = w.global::<App>();
    let en = app.get_set_english();
    let games: Vec<String> = app
        .get_set_games()
        .split([',', ';'])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let max_mb: u64 = app.get_set_max_mb().trim().parse().unwrap_or(100).max(1);
    let mut problems = Vec::new();
    for (label, v) in [
        ("home", app.get_set_hotkey_home()),
        ("game", app.get_set_hotkey_game()),
    ] {
        if sharedesk_core::hotkey::Hotkey::parse(&v).is_err() {
            problems.push(format!("{label}: {v}"));
        }
    }
    if sharedesk_core::hotkey::parse_mods(&app.get_set_switch_mods()).is_err() {
        problems.push(format!("switch: {}", app.get_set_switch_mods()));
    }
    if !problems.is_empty() {
        app.set_settings_message(
            t(en, "Phím tắt không hợp lệ: ", "Invalid hotkey: ")
                .to_string()
                .into(),
        );
        app.set_settings_message(
            (t(en, "Phím tắt không hợp lệ: ", "Invalid hotkey: ") + &problems.join(", ")).into(),
        );
        return;
    }
    let autostart = app.get_set_autostart();
    let name = app.get_set_device_name().trim().to_string();
    let r = ctx.node.update_config(|c| {
        if !name.is_empty() {
            c.device_name = name.clone();
        }
        c.autostart = autostart;
        c.run_as_admin = app.get_set_admin();
        c.clipboard.enabled = app.get_set_clipboard();
        c.clipboard.cut_moves = app.get_set_cut_moves();
        c.clipboard.max_auto_bytes = max_mb * 1024 * 1024;
        c.game.auto_detect = app.get_set_game_auto();
        c.game.games = games.clone();
        c.auto_wake = app.get_set_auto_wake();
        c.update.auto_check = app.get_set_auto_update();
        c.switching.double_push = app.get_set_double_push();
        c.switching.block_while_dragging = app.get_set_block_drag();
        c.switching.switch_delay_ms = app.get_set_switch_delay().max(0) as u32;
        c.switching.dead_corner_px = app.get_set_dead_corner().max(0) as u32;
        c.switching.require_modifier = app.get_set_require_mod().to_string();
        c.hotkeys.switch_mods = app.get_set_switch_mods().trim().to_string();
        c.hotkeys.home = app.get_set_hotkey_home().trim().to_string();
        c.hotkeys.game = app.get_set_hotkey_game().trim().to_string();
        c.language = if en { Language::En } else { Language::Vi };
    });
    if !ctx.portable {
        if let Err(e) = system::set_autostart(autostart) {
            tracing::warn!("autostart: {e:#}");
        }
    }
    match r {
        Ok(()) => {
            load_settings(w, &ctx.node);
            app.set_settings_message(t(en, "Đã lưu.", "Saved.").into());
        }
        Err(e) => app.set_settings_message(format!("{e}").into()),
    }
}

/// Install every UI callback.
pub fn wire(w: &AppWindow, ctx: Arc<Ctx>) {
    let app = w.global::<App>();

    let weak = w.as_weak();
    app.on_navigate(move |i| {
        if let Some(w) = weak.upgrade() {
            w.global::<App>().set_page(i);
        }
    });

    let c = ctx.clone();
    let weak = w.as_weak();
    app.on_pair(move |id| {
        let Some(w) = weak.upgrade() else { return };
        let app = w.global::<App>();
        let name = c
            .node
            .peers()
            .into_iter()
            .find(|p| p.device_id == id.as_str())
            .map(|p| p.name)
            .unwrap_or_default();
        match c.node.request_pairing(&id) {
            Ok(()) => {
                app.set_pin_entry_id(id.clone());
                app.set_pin_entry_peer(name.into());
                app.set_pin_error(SharedString::new());
                app.set_pin_busy(false);
                app.set_pin_entry(true);
            }
            Err(e) => toast(&w, e.to_string()),
        }
    });

    let c = ctx.clone();
    let weak = w.as_weak();
    app.on_submit_pin(move |id, pin| {
        let Some(w) = weak.upgrade() else { return };
        let app = w.global::<App>();
        app.set_pin_error(SharedString::new());
        match c.node.submit_pin(&id, &pin) {
            Ok(()) => app.set_pin_busy(true),
            Err(e) => app.set_pin_error(e.to_string().into()),
        }
    });

    let c = ctx.clone();
    let weak = w.as_weak();
    app.on_cancel_pin(move |id| {
        c.node.cancel_pairing(&id);
        if let Some(w) = weak.upgrade() {
            w.global::<App>().set_pin_entry(false);
        }
    });

    let c = ctx.clone();
    let weak = w.as_weak();
    app.on_dismiss_pin(move || {
        if let Some(peer) = c.pin_for.lock().take() {
            c.node.cancel_pairing(&peer);
        }
        if let Some(w) = weak.upgrade() {
            w.global::<App>().set_pin_show(false);
        }
    });

    let c = ctx.clone();
    let weak = w.as_weak();
    app.on_forget(move |id| {
        if let Err(e) = c.node.forget(&id) {
            if let Some(w) = weak.upgrade() {
                toast(&w, e.to_string());
            }
        }
    });

    let c = ctx.clone();
    let weak = w.as_weak();
    app.on_set_side(move |id, side| {
        let _ = c.node.set_side(&id, parse_side(&side));
        if let Some(w) = weak.upgrade() {
            refresh(&w, &c.node);
        }
    });

    let c = ctx.clone();
    app.on_toggle_game(move || {
        c.node.toggle_game_mode();
    });

    let c = ctx.clone();
    app.on_return_home(move || c.node.return_home());

    let c = ctx.clone();
    app.on_check_update(move || check_update(&c, true));

    let c = ctx.clone();
    app.on_install_update(move || install_update(&c));

    let c = ctx.clone();
    app.on_cancel_transfer(move |id| {
        if let Ok(id) = id.parse::<u64>() {
            c.node.cancel_transfer(id);
        }
    });

    let c = ctx.clone();
    app.on_clear_transfers(move || c.node.clear_finished_transfers());

    let c = ctx.clone();
    let weak = w.as_weak();
    app.on_save_settings(move || {
        if let Some(w) = weak.upgrade() {
            save_settings(&w, &c);
        }
    });

    let weak = w.as_weak();
    app.on_language_changed(move |v| {
        if let Some(w) = weak.upgrade() {
            w.global::<I18n>().set_en(v);
        }
    });

    let c = ctx.clone();
    let weak = w.as_weak();
    app.on_add_by_ip(move |s| {
        let Some(w) = weak.upgrade() else { return };
        let en = en(&w);
        let s = s.trim();
        let addr: Option<SocketAddr> = s.parse().ok().or_else(|| {
            s.parse::<std::net::IpAddr>()
                .ok()
                .map(|ip| SocketAddr::new(ip, c.node.config().port))
        });
        match addr {
            Some(a) => {
                c.node.connect_to(a);
                toast(
                    &w,
                    t(
                        en,
                        &format!("Đang kết nối {a}…"),
                        &format!("Connecting to {a}…"),
                    ),
                );
            }
            None => toast(&w, t(en, "Địa chỉ IP không hợp lệ", "Invalid IP address")),
        }
    });

    let c = ctx.clone();
    app.on_open_logs(move || system::open_path(&c.paths.log_dir()));

    app.on_open_wol_help(|| system::open_url(WOL_HELP_URL));

    let c = ctx.clone();
    let weak = w.as_weak();
    app.on_toggle_clipboard(move |v| {
        let _ = c.node.update_config(|cfg| cfg.clipboard.enabled = v);
        if let Some(w) = weak.upgrade() {
            w.global::<App>().set_set_clipboard(v);
        }
    });

    w.global::<crate::Util>().on_char_at(|s, i| {
        s.chars()
            .nth(i.max(0) as usize)
            .map(|c| c.to_string())
            .unwrap_or_default()
            .into()
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_are_human_readable() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(1536), "1.5 KB");
        assert_eq!(human_bytes(5 * 1024 * 1024 * 1024), "5.0 GB");
    }

    #[test]
    fn sides_round_trip() {
        for s in [Side::Left, Side::Right, Side::Top, Side::Bottom] {
            assert_eq!(parse_side(side_str(Some(s))), Some(s));
        }
        assert_eq!(parse_side("none"), None);
    }
}
