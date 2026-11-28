//! `ShareDesk.exe --screenshots <dir>`: fill the UI with sample data and save
//! a PNG of every page (used for docs/screenshots and design review).

use crate::ui::{screen_boxes, used_sides_of};
use crate::{App, AppWindow, I18n, PeerRow, Theme, TransferRow, Util};
use sharedesk_core::layout::{Monitor, Rect, Side};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

fn peer(id: &str, name: &str, status: &str, paired: bool, side: &str, latency: &str) -> PeerRow {
    PeerRow {
        id: id.into(),
        name: name.into(),
        status: status.into(),
        paired,
        connected: status == "online" || status == "new",
        latency: latency.into(),
        side: side.into(),
        version_note: SharedString::new(),
        fingerprint: "3F9A-1C22".into(),
        address: "192.168.1.24".into(),
        pairing: false,
        is_controlled: false,
        screens: Default::default(),
        aspect: 16.0 / 9.0,
    }
}

fn monitor(left: i32, top: i32, w: i32, h: i32) -> Monitor {
    Monitor {
        rect: Rect::new(left, top, left + w, top + h),
        dpi: 96,
        primary: left == 0 && top == 0,
    }
}

fn fill(w: &AppWindow) {
    let app = w.global::<App>();
    app.set_device_name("DESKTOP-STUDIO".into());
    app.set_fingerprint("7B21-E04C".into());
    app.set_address("192.168.1.10:47810".into());
    app.set_app_version(env!("CARGO_PKG_VERSION").into());
    // Two monitors here, a laptop on the right, another PC on the left.
    let (local, aspect) = screen_boxes(
        &[monitor(0, 0, 2560, 1440), monitor(2560, 180, 1920, 1080)],
        &[Side::Left, Side::Right],
    );
    app.set_local_screens(local);
    app.set_local_aspect(aspect);
    app.set_used_sides(used_sides_of(&[Side::Left, Side::Right]));
    let mut laptop = peer("a", "LAPTOP-NAM", "online", true, "right", "4 ms");
    (laptop.screens, laptop.aspect) = screen_boxes(&[monitor(0, 0, 1920, 1200)], &[Side::Left]);
    let mut living = peer("b", "PC-PHONG-KHACH", "waking", true, "left", "");
    (living.screens, living.aspect) = screen_boxes(&[], &[Side::Right]);
    let paired = vec![laptop, living];
    app.set_paired_count(paired.len() as i32);
    app.set_online_count(1);
    app.set_paired_peers(ModelRc::new(VecModel::from(paired)));
    let mut old = peer("c", "SURFACE-GO", "new", false, "none", "");
    old.version_note = "The other PC runs a newer version — update this one.".into();
    app.set_nearby_peers(ModelRc::new(VecModel::from(vec![
        peer("d", "MACBOOK-WIN", "new", false, "none", ""),
        old,
    ])));
    app.set_transfers(ModelRc::new(VecModel::from(vec![
        TransferRow {
            id: "1".into(),
            title: "Project-Final".into(),
            peer: "LAPTOP-NAM".into(),
            outgoing: true,
            progress: 0.62,
            amount: "2.5 GB / 4.0 GB".into(),
            speed: "96.4 MB/s".into(),
            state: "running".into(),
            error: SharedString::new(),
        },
        TransferRow {
            id: "2".into(),
            title: "bao-cao-thang-11.pdf".into(),
            peer: "LAPTOP-NAM".into(),
            outgoing: false,
            progress: 1.0,
            amount: "3.2 MB / 3.2 MB".into(),
            speed: "40.1 MB/s".into(),
            state: "done".into(),
            error: SharedString::new(),
        },
        TransferRow {
            id: "3".into(),
            title: "video.mp4".into(),
            peer: "PC-PHONG-KHACH".into(),
            outgoing: true,
            progress: 0.18,
            amount: "180 MB / 1.0 GB".into(),
            speed: "0 B/s".into(),
            state: "failed".into(),
            error: "Error: peer did not come back".into(),
        },
    ])));
    app.set_last_clip("Received an image from LAPTOP-NAM. Press Ctrl+V to paste.".into());
    app.set_set_switch_mods("Ctrl+Alt".into());
    app.set_set_hotkey_home("Ctrl+Alt+Home".into());
    app.set_set_hotkey_game("Ctrl+Alt+G".into());
    app.set_set_clipboard(true);
    app.set_set_block_drag(true);
    app.set_set_switch_delay(150);
    app.set_set_dead_corner(24);
    app.set_set_game_auto(true);
    app.set_set_auto_wake(true);
    app.set_set_auto_update(true);
    app.set_set_autostart(true);
    app.set_set_max_mb("100".into());
    app.set_set_games("cs2.exe, valorant.exe".into());
    app.set_set_device_name("DESKTOP-STUDIO".into());
    app.set_update_message("You're up to date".into());
}

/// Steps: (file name, setup).
type Step = (&'static str, Box<dyn Fn(&AppWindow)>);

pub fn screenshots(dir: PathBuf) -> anyhow::Result<()> {
    std::fs::create_dir_all(&dir)?;
    let w = AppWindow::new()?;
    w.global::<Util>().on_char_at(|s, i| {
        s.chars()
            .nth(i.max(0) as usize)
            .map(|c| c.to_string())
            .unwrap_or_default()
            .into()
    });
    w.global::<Theme>().set_animations(false);
    w.global::<I18n>().set_en(true);
    fill(&w);
    w.window().set_size(slint::PhysicalSize::new(1280, 800));

    let steps: Vec<Step> = vec![
        ("home", Box::new(|w| w.global::<App>().set_page(0))),
        ("devices", Box::new(|w| w.global::<App>().set_page(1))),
        ("layout", Box::new(|w| w.global::<App>().set_page(2))),
        ("transfers", Box::new(|w| w.global::<App>().set_page(3))),
        ("settings", Box::new(|w| w.global::<App>().set_page(4))),
        (
            "home-controlling",
            Box::new(|w| {
                let a = w.global::<App>();
                a.set_page(0);
                a.set_controlling("LAPTOP-NAM".into());
                a.set_game_mode(true);
            }),
        ),
        (
            "update",
            Box::new(|w| {
                let a = w.global::<App>();
                a.set_controlling(SharedString::new());
                a.set_game_mode(false);
                a.set_update_available(true);
                a.set_update_message(SharedString::new());
                a.set_update_version("0.2.0".into());
                a.set_update_notes("- Faster file transfers\n- Fixed a stuck Alt key".into());
                a.set_show_notes(true);
            }),
        ),
        (
            "pairing-pin",
            Box::new(|w| {
                let a = w.global::<App>();
                a.set_update_available(false);
                a.set_page(1);
                a.set_pin_peer("LAPTOP-NAM".into());
                a.set_pin_code("482 913".into());
                a.set_pin_show(true);
            }),
        ),
        (
            "pairing-enter",
            Box::new(|w| {
                let a = w.global::<App>();
                a.set_pin_show(false);
                a.set_pin_entry_peer("MACBOOK-WIN".into());
                a.set_pin_entry(true);
            }),
        ),
        (
            "transfers-empty",
            Box::new(|w| {
                let a = w.global::<App>();
                a.set_pin_entry(false);
                a.set_page(3);
                a.set_transfers(ModelRc::new(VecModel::from(Vec::<TransferRow>::new())));
            }),
        ),
        (
            "home-vi",
            Box::new(|w| {
                w.global::<I18n>().set_en(false);
                w.global::<App>().set_page(0);
            }),
        ),
    ];

    w.show()?;
    let steps = Rc::new(steps);
    let index = Rc::new(std::cell::Cell::new(0usize));
    let timer = Rc::new(slint::Timer::default());
    let weak = w.as_weak();
    {
        let steps = steps.clone();
        let index = index.clone();
        let dir = dir.clone();
        // Apply a step, wait for a frame, snapshot, next.
        let apply_first = steps[0].1.as_ref();
        apply_first(&w);
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(700),
            move || {
                let Some(w) = weak.upgrade() else { return };
                let i = index.get();
                if i >= steps.len() {
                    let _ = slint::quit_event_loop();
                    return;
                }
                match w.window().take_snapshot() {
                    Ok(buf) => {
                        let img = image::RgbaImage::from_raw(
                            buf.width(),
                            buf.height(),
                            buf.as_bytes().to_vec(),
                        );
                        if let Some(img) = img {
                            let path = dir.join(format!("{}.png", steps[i].0));
                            match img.save(&path) {
                                Ok(()) => println!("saved {}", path.display()),
                                Err(e) => eprintln!("save {}: {e}", path.display()),
                            }
                        }
                    }
                    Err(e) => eprintln!("snapshot failed: {e}"),
                }
                index.set(i + 1);
                if let Some((_, f)) = steps.get(i + 1) {
                    f(&w);
                }
            },
        );
    }
    slint::run_event_loop()?;
    Ok(())
}
