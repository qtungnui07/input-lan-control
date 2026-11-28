//! ShareDesk desktop app: one mouse and keyboard for every PC on the LAN.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

slint::include_modules!();

mod demo;
mod system;
mod tray;
mod ui;
mod updater;

use parking_lot::Mutex;
use sharedesk_core::config::{AppConfig, Language, Paths};
use sharedesk_core::discovery::{self, DiscoveryConfig};
use sharedesk_core::engine::{Node, NodeOptions};
use sharedesk_core::identity::{short_fingerprint, Identity};
use slint::ComponentHandle;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

fn main() {
    if let Err(e) = run() {
        tracing::error!("fatal: {e:#}");
        eprintln!("ShareDesk: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--screenshots") {
        sharedesk_input::set_dpi_aware();
        let dir = args
            .get(i + 1)
            .map(Into::into)
            .unwrap_or_else(|| std::path::PathBuf::from("docs/screenshots"));
        return demo::screenshots(dir);
    }
    let minimized = args.iter().any(|a| a == "--minimized");

    sharedesk_input::set_dpi_aware();
    // `--data-dir <dir>`: keep everything in one folder and leave the
    // registry alone (portable mode / testing).
    let data_dir = args
        .iter()
        .position(|a| a == "--data-dir")
        .and_then(|i| args.get(i + 1))
        .map(std::path::PathBuf::from);
    let portable = data_dir.is_some();
    let paths = match &data_dir {
        Some(d) => Paths::under(d),
        None => Paths::system()?,
    };
    let _log_guard = system::init_logging(&paths);
    // Release builds have no console: record panics in the log, and never
    // leave the system cursor hidden behind us.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if sharedesk_input::cursors_hidden() {
            sharedesk_input::restore_system_cursors();
        }
        tracing::error!("panic: {info}");
        default_hook(info);
    }));
    tracing::info!("ShareDesk {} starting", env!("CARGO_PKG_VERSION"));

    let Some(_instance) = system::single_instance() else {
        tracing::info!("already running; asking it to show its window");
        system::signal_existing();
        return Ok(());
    };

    let config = AppConfig::load_or_default(&paths)?;
    if config.run_as_admin && !system::is_elevated() && !args.iter().any(|a| a == "--no-elevate") {
        drop(_instance);
        let pass = if minimized {
            "--minimized --no-elevate"
        } else {
            "--no-elevate"
        };
        if system::relaunch_elevated(pass) {
            return Ok(());
        }
        tracing::warn!("elevation declined; continuing without admin rights");
        return run_app(
            paths,
            config,
            minimized,
            portable,
            system::single_instance(),
        );
    }
    run_app(paths, config, minimized, portable, Some(_instance))
}

fn run_app(
    paths: Paths,
    config: AppConfig,
    minimized: bool,
    portable: bool,
    _instance: Option<system::Instance>,
) -> anyhow::Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .thread_name("sharedesk-net")
        .build()?;

    let window = AppWindow::new()?;
    let identity = Identity::load_or_create(&paths)?;
    let fingerprint = short_fingerprint(&identity.fingerprint);

    // Clipboard → engine (the node is created right after).
    let node_cell: Arc<OnceLock<Node>> = Arc::new(OnceLock::new());
    let clip = {
        let cell = node_cell.clone();
        let weak = window.as_weak();
        Arc::new(sharedesk_clipboard::ClipboardService::start(
            Arc::new(move |c| {
                let Some(node) = cell.get() else { return };
                match c {
                    sharedesk_clipboard::LocalClip::Content(content) => {
                        node.offer_clipboard(content)
                    }
                    sharedesk_clipboard::LocalClip::Files { paths, cut } => {
                        node.offer_files(paths, cut)
                    }
                }
            }),
            Arc::new(move |_peer| {
                let _ = weak.upgrade_in_event_loop(|w| {
                    let en = w.global::<I18n>().get_en();
                    ui::toast(
                        &w,
                        if en {
                            "Receiving files…"
                        } else {
                            "Đang nhận file…"
                        },
                    );
                });
            }),
        )?)
    };

    let sink = Arc::new(sharedesk_input::WinSink::new());
    let monitors = sharedesk_input::monitors();
    let (etx, mut erx) = tokio::sync::mpsc::unbounded_channel();
    let bind = std::net::SocketAddr::from(([0, 0, 0, 0], config.port));
    let node = rt.block_on(Node::start(
        NodeOptions {
            paths: paths.clone(),
            config: config.clone(),
            identity,
            bind,
            discovery: DiscoveryConfig::default(),
            sink: sink.clone(),
            clipboard: clip.clone(),
            screens: monitors.clone(),
            macs: sharedesk_input::mac_addresses(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
        },
        etx,
    ))?;
    let _ = node_cell.set(node.clone());

    // Low-level hooks feed the controller.
    let hooks = {
        let node = node.clone();
        sharedesk_input::HookThread::start(Arc::new(move |ev| node.on_captured(ev)))
            .map_err(|e| anyhow::anyhow!("{e}"))?
    };

    // Static info.
    {
        let app = window.global::<App>();
        app.set_app_version(env!("CARGO_PKG_VERSION").into());
        app.set_fingerprint(fingerprint.into());
        let ips: Vec<String> = discovery::local_ipv4s()
            .iter()
            .map(|ip| format!("{ip}:{}", node.local_addr().port()))
            .collect();
        app.set_address(ips.join("  ·  ").into());
        if let Some(m) = monitors.first() {
            app.set_screen_w(m.rect.width());
            app.set_screen_h(m.rect.height());
        }
    }
    ui::load_settings(&window, &node);
    if !portable {
        if let Err(e) = system::set_autostart(config.autostart) {
            tracing::warn!("autostart: {e:#}");
        }
    }

    let ctx = Arc::new(ui::Ctx {
        node: node.clone(),
        paths: paths.clone(),
        window: window.as_weak(),
        pin_for: Mutex::new(None),
        pending_update: Mutex::new(None),
        portable,
    });
    ui::wire(&window, ctx.clone());
    ui::refresh(&window, &node);

    // Engine events → UI thread.
    {
        let weak = window.as_weak();
        let ctx = ctx.clone();
        rt.spawn(async move {
            while let Some(e) = erx.recv().await {
                let ctx = ctx.clone();
                if weak
                    .upgrade_in_event_loop(move |w| ui::on_event(&w, &ctx, e))
                    .is_err()
                {
                    break;
                }
            }
        });
    }

    // Live stats (latency, transfer speed) refresh.
    let refresh_timer = slint::Timer::default();
    {
        let weak = window.as_weak();
        let node = node.clone();
        refresh_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(1000),
            move || {
                if let Some(w) = weak.upgrade() {
                    if w.window().is_visible() {
                        ui::refresh(&w, &node);
                    }
                }
            },
        );
    }

    // Game detection and monitor changes.
    {
        let node = node.clone();
        std::thread::Builder::new()
            .name("watchers".into())
            .spawn(move || {
                let mut last_monitors = sharedesk_input::monitors();
                loop {
                    std::thread::sleep(Duration::from_secs(2));
                    let cfg = node.config();
                    let game = sharedesk_input::game_in_foreground(&cfg.game.games);
                    node.set_local_game_detected(game);
                    let m = sharedesk_input::monitors();
                    if m != last_monitors {
                        tracing::info!("display configuration changed");
                        node.set_local_screens(m.clone());
                        last_monitors = m;
                    }
                }
            })?;
    }

    // Tray (lives on the UI thread).
    let tray = match tray::Tray::new(config.language == Language::En) {
        Ok(t) => Some(t),
        Err(e) => {
            tracing::warn!("tray icon unavailable: {e:#}");
            None
        }
    };
    let tray_timer = slint::Timer::default();
    {
        let weak = window.as_weak();
        let node = node.clone();
        let mut shown_game = false;
        let mut shown_update = String::new();
        tray_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(150),
            move || {
                let Some(tray) = tray.as_ref() else { return };
                if let Some(w) = weak.upgrade() {
                    let app = w.global::<App>();
                    let v = if app.get_update_available() {
                        app.get_update_version().to_string()
                    } else {
                        String::new()
                    };
                    if v != shown_update {
                        tray.set_update((!v.is_empty()).then_some(v.as_str()));
                        shown_update = v;
                    }
                }
                let game = node.game_mode();
                if game != shown_game {
                    shown_game = game;
                    tray.set_game_mode(game);
                }
                let actions = tray.poll();
                for a in actions {
                    match a {
                        tray::TrayAction::Show => {
                            if let Some(w) = weak.upgrade() {
                                let _ = w.show();
                            }
                        }
                        tray::TrayAction::ShowUpdate => {
                            if let Some(w) = weak.upgrade() {
                                let app = w.global::<App>();
                                app.set_show_notes(true);
                                app.set_page(0);
                                let _ = w.show();
                            }
                        }
                        tray::TrayAction::ToggleGame => {
                            node.toggle_game_mode();
                        }
                        tray::TrayAction::ReturnHome => node.return_home(),
                        tray::TrayAction::Quit => {
                            let _ = slint::quit_event_loop();
                        }
                    }
                }
            },
        );
    }

    // Second launch → show window.
    {
        let weak = window.as_weak();
        system::listen_for_show(move || {
            let _ = weak.upgrade_in_event_loop(|w| {
                let _ = w.show();
            });
        });
    }

    // Closing the window keeps ShareDesk running in the tray.
    window
        .window()
        .on_close_requested(|| slint::CloseRequestResponse::HideWindow);

    // Update checks: shortly after start, then daily.
    let update_timer = slint::Timer::default();
    if config.update.auto_check {
        let ctx2 = ctx.clone();
        slint::Timer::single_shot(Duration::from_secs(10), move || {
            ui::check_update(&ctx2, false)
        });
        let ctx3 = ctx.clone();
        update_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_secs(24 * 3600),
            move || {
                if ctx3.node.config().update.auto_check {
                    ui::check_update(&ctx3, false);
                }
            },
        );
    }

    if !minimized {
        window.show()?;
    }
    slint::run_event_loop_until_quit()?;

    tracing::info!("shutting down");
    drop(hooks);
    rt.block_on(node.shutdown());
    sharedesk_input::restore_system_cursors();
    drop(clip);
    rt.shutdown_timeout(Duration::from_secs(1));
    Ok(())
}
