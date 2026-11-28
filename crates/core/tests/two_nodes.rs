//! End-to-end test: two ShareDesk nodes on one machine (different ports,
//! simulated input) go through discovery → pairing → input forwarding →
//! clipboard sync → a large verified file transfer → game mode.
//!
//! File size defaults to 1 GiB; override with `SHAREDESK_TEST_FILE_MB`.

use parking_lot::Mutex;
use sha2::{Digest, Sha256};
use sharedesk_core::clip::{ClipContent, ClipboardSink, RemoteFiles};
use sharedesk_core::config::{AppConfig, Paths};
use sharedesk_core::discovery::DiscoveryConfig;
use sharedesk_core::engine::{Event, Node, NodeOptions, TransferState};
use sharedesk_core::identity::Identity;
use sharedesk_core::input::{vk, Captured, InputEvent, InputSink, LockKeys};
use sharedesk_core::layout::{Monitor, Rect, Side};
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

#[derive(Default)]
struct RecordingSink {
    events: Mutex<Vec<InputEvent>>,
    releases: Mutex<usize>,
    locks: Mutex<Option<LockKeys>>,
}

impl InputSink for RecordingSink {
    fn inject(&self, ev: &InputEvent) {
        self.events.lock().push(*ev);
    }
    fn release_all(&self) {
        *self.releases.lock() += 1;
    }
    fn set_lock_keys(&self, want: LockKeys) {
        *self.locks.lock() = Some(want);
    }
    fn lock_keys(&self) -> LockKeys {
        LockKeys {
            caps: true,
            num: true,
            scroll: false,
        }
    }
}

enum Clip {
    Content(ClipContent),
    Files(RemoteFiles),
}

struct RecordingClipboard(mpsc::UnboundedSender<Clip>);

impl ClipboardSink for RecordingClipboard {
    fn set_content(&self, c: ClipContent) {
        let _ = self.0.send(Clip::Content(c));
    }
    fn set_files(&self, f: RemoteFiles) {
        let _ = self.0.send(Clip::Files(f));
    }
}

struct TestNode {
    node: Node,
    sink: Arc<RecordingSink>,
    events: mpsc::UnboundedReceiver<Event>,
    clip: mpsc::UnboundedReceiver<Clip>,
    _dir: tempfile::TempDir,
}

async fn start(name: &str, beacon: u16, other_beacon: u16) -> TestNode {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::under(dir.path());
    let mut config = AppConfig::load_or_default(&paths).unwrap();
    config.device_name = name.into();
    config.save(&paths).unwrap();
    let identity = Identity::load_or_create(&paths).unwrap();
    let sink = Arc::new(RecordingSink::default());
    let (ctx, crx) = mpsc::unbounded_channel();
    let (etx, erx) = mpsc::unbounded_channel();
    let node = Node::start(
        NodeOptions {
            paths,
            config,
            identity,
            bind: "127.0.0.1:0".parse().unwrap(),
            discovery: DiscoveryConfig {
                mdns: false,
                beacon: true,
                beacon_port: beacon,
                broadcast: false,
                unicast_targets: vec![SocketAddr::from(([127, 0, 0, 1], other_beacon))],
                interval: Duration::from_millis(200),
            },
            sink: sink.clone(),
            clipboard: Arc::new(RecordingClipboard(ctx)),
            screens: vec![Monitor {
                rect: Rect::new(0, 0, 1920, 1080),
                dpi: 96,
                primary: true,
            }],
            macs: vec![[0x02, 0, 0, 0, 0, name.len() as u8]],
            app_version: "0.1.0".into(),
        },
        etx,
    )
    .await
    .unwrap();
    TestNode {
        node,
        sink,
        events: erx,
        clip: crx,
        _dir: dir,
    }
}

async fn wait_for<T>(what: &str, secs: u64, mut f: impl FnMut() -> Option<T>) -> T {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(v) = f() {
            return v;
        }
        if tokio::time::Instant::now() > deadline {
            panic!("timed out waiting for {what}");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn next_event(
    rx: &mut mpsc::UnboundedReceiver<Event>,
    what: &str,
    mut pred: impl FnMut(&Event) -> bool,
) -> Event {
    let fut = async {
        loop {
            let e = rx.recv().await.expect("event channel open");
            if pred(&e) {
                return e;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(20), fut)
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for event: {what}"))
}

async fn pair(a: &mut TestNode, b: &mut TestNode, pin_override: Option<&str>) -> bool {
    let b_id = b.node.device_id();
    a.node.request_pairing(&b_id).unwrap();
    let pin = match next_event(&mut b.events, "PIN shown on B", |e| {
        matches!(e, Event::PairingPin { .. })
    })
    .await
    {
        Event::PairingPin { pin, .. } => pin,
        _ => unreachable!(),
    };
    a.node
        .submit_pin(&b_id, pin_override.unwrap_or(&pin))
        .unwrap();
    let ok_a = match next_event(&mut a.events, "pairing result on A", |e| {
        matches!(e, Event::PairingFinished { .. })
    })
    .await
    {
        Event::PairingFinished { ok, .. } => ok,
        _ => unreachable!(),
    };
    let ok_b = match next_event(&mut b.events, "pairing result on B", |e| {
        matches!(e, Event::PairingFinished { .. })
    })
    .await
    {
        Event::PairingFinished { ok, .. } => ok,
        _ => unreachable!(),
    };
    assert_eq!(ok_a, ok_b, "both sides agree on the pairing outcome");
    ok_a
}

fn key(code: u16, down: bool) -> Captured {
    Captured::Key {
        vk: code,
        scan: 0x1E,
        extended: false,
        down,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_nodes_end_to_end() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("sharedesk_core=info")
        .with_test_writer()
        .try_init();

    let mut a = start("Desktop-A", 48_101, 48_102).await;
    let mut b = start("Laptop-B", 48_102, 48_101).await;
    let a_id = a.node.device_id();
    let b_id = b.node.device_id();

    // --- discovery + connection -------------------------------------------
    wait_for("A connected to B", 20, || {
        a.node
            .peers()
            .into_iter()
            .find(|p| p.device_id == b_id && p.connected)
    })
    .await;
    wait_for("B connected to A", 20, || {
        b.node
            .peers()
            .into_iter()
            .find(|p| p.device_id == a_id && p.connected)
    })
    .await;
    assert!(!a.node.peers()[0].paired);

    // Untrusted peers cannot inject input.
    let before = b.sink.events.lock().len();
    a.node.on_captured(Captured::MouseMove { x: 1920, y: 540 });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(b.sink.events.lock().len(), before);

    // --- pairing: wrong PIN first, then the right one ----------------------
    assert!(
        !pair(&mut a, &mut b, Some("000000")).await,
        "wrong PIN rejected"
    );
    assert!(!a.node.peers().iter().any(|p| p.paired));
    assert!(pair(&mut a, &mut b, None).await, "correct PIN pairs");
    let pa = a
        .node
        .peers()
        .into_iter()
        .find(|p| p.device_id == b_id)
        .unwrap();
    assert!(pa.paired);
    assert_eq!(
        pa.side,
        Some(Side::Right),
        "first paired device goes to the right"
    );
    wait_for("B places A on its left (mirrored layout)", 10, || {
        b.node
            .peers()
            .into_iter()
            .find(|p| p.device_id == a_id && p.paired && p.side == Some(Side::Left))
    })
    .await;
    // Moving B below A on A's side moves A above B on B's side.
    a.node.set_side(&b_id, Some(Side::Bottom)).unwrap();
    wait_for("B mirrors the new layout", 10, || {
        b.node
            .peers()
            .into_iter()
            .find(|p| p.device_id == a_id && p.side == Some(Side::Top))
    })
    .await;
    a.node.set_side(&b_id, Some(Side::Right)).unwrap();
    wait_for("B back to left", 10, || {
        b.node
            .peers()
            .into_iter()
            .find(|p| p.device_id == a_id && p.side == Some(Side::Left))
    })
    .await;

    // --- input forwarding ---------------------------------------------------
    assert!(
        a.node.on_captured(Captured::MouseMove { x: 1920, y: 540 }),
        "edge swallows"
    );
    assert_eq!(a.node.control_state().0.as_deref(), Some(b_id.as_str()));
    wait_for("B receives Enter", 10, || {
        b.sink
            .events
            .lock()
            .iter()
            .any(|e| matches!(e, InputEvent::MouseAbs { x: 3, y: 540 }))
            .then_some(())
    })
    .await;
    assert_eq!(
        *b.sink.locks.lock(),
        Some(LockKeys {
            caps: true,
            num: true,
            scroll: false
        }),
        "lock keys synced on enter"
    );
    assert_eq!(b.node.control_state().1.as_deref(), Some(a_id.as_str()));

    a.node.on_captured(Captured::MouseMove { x: 1060, y: 540 }); // +100 px
    a.node.on_captured(key(0x41, true));
    a.node.on_captured(key(0x41, false));
    wait_for("B receives motion and keys", 10, || {
        let ev = b.sink.events.lock();
        (ev.contains(&InputEvent::MouseAbs { x: 103, y: 540 })
            && ev.contains(&InputEvent::Key {
                vk: 0x41,
                scan: 0x1E,
                extended: false,
                down: true,
            })
            && ev.contains(&InputEvent::Key {
                vk: 0x41,
                scan: 0x1E,
                extended: false,
                down: false,
            }))
        .then_some(())
    })
    .await;

    // Input latency: hook event on A → injected on B (loopback baseline).
    let mut samples = Vec::new();
    for i in 0..300 {
        let before = b.sink.events.lock().len();
        let started = std::time::Instant::now();
        let dx = if i % 2 == 0 { 3 } else { -3 };
        a.node.on_captured(Captured::MouseMove {
            x: 960 + dx,
            y: 540,
        });
        loop {
            if b.sink.events.lock().len() > before {
                break;
            }
            assert!(started.elapsed() < Duration::from_secs(2), "input lost");
            tokio::task::yield_now().await;
        }
        samples.push(started.elapsed());
    }
    samples.sort();
    let p50 = samples[samples.len() / 2];
    let p95 = samples[samples.len() * 95 / 100];
    eprintln!("input latency over loopback: p50 {p50:?}, p95 {p95:?}");
    assert!(
        p95 < Duration::from_millis(10),
        "p95 input latency {p95:?} exceeds 10 ms"
    );

    // Ctrl+Alt+Home returns control; B releases everything.
    a.node.on_captured(key(vk::LCONTROL, true));
    a.node.on_captured(key(vk::LMENU, true));
    assert!(a.node.on_captured(key(vk::HOME, true)));
    assert_eq!(a.node.control_state().0, None);
    wait_for("B released keys", 10, || {
        (*b.sink.releases.lock() > 0).then_some(())
    })
    .await;
    a.node.on_captured(key(vk::HOME, false));
    a.node.on_captured(key(vk::LMENU, false));
    a.node.on_captured(key(vk::LCONTROL, false));

    // --- clipboard ----------------------------------------------------------
    let link = ClipContent::Text("https://example.com/a?b=c".into());
    a.node.offer_clipboard(link.clone());
    match tokio::time::timeout(Duration::from_secs(10), b.clip.recv()).await {
        Ok(Some(Clip::Content(c))) => assert_eq!(c, link),
        _ => panic!("B did not receive text"),
    }
    let image = ClipContent::Image {
        dib: (0..300_000u32).map(|i| (i % 251) as u8).collect(),
    };
    b.node.offer_clipboard(image.clone());
    match tokio::time::timeout(Duration::from_secs(10), a.clip.recv()).await {
        Ok(Some(Clip::Content(c))) => assert_eq!(c, image),
        _ => panic!("A did not receive image"),
    }

    // --- large file transfer with checksum ----------------------------------
    let mb: u64 = std::env::var("SHAREDESK_TEST_FILE_MB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1024);
    let src_dir = tempfile::tempdir().unwrap();
    let folder = src_dir.path().join("Project");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("readme.txt"), b"hello from A").unwrap();
    let big = folder.join("big.bin");
    let expected = {
        let mut f = std::io::BufWriter::new(std::fs::File::create(&big).unwrap());
        let mut h = Sha256::new();
        let mut block = vec![0u8; 1 << 20];
        for i in 0..mb {
            for (j, b) in block.iter_mut().enumerate() {
                *b = (j as u64 ^ i.wrapping_mul(2_654_435_761)) as u8;
            }
            h.update(&block);
            f.write_all(&block).unwrap();
        }
        f.flush().unwrap();
        h.finalize()
    };

    a.node.offer_files(vec![folder.clone()], false);
    let files = match tokio::time::timeout(Duration::from_secs(10), b.clip.recv()).await {
        Ok(Some(Clip::Files(f))) => f,
        _ => panic!("B did not receive the file offer"),
    };
    let rels: Vec<_> = files.entries.iter().map(|e| e.rel_path.as_str()).collect();
    assert_eq!(rels, ["Project", "Project/big.bin", "Project/readme.txt"]);

    let opener = files.opener.clone();
    let started = std::time::Instant::now();
    let (got_hash, got_len, small) = tokio::task::spawn_blocking(move || {
        let mut r = opener.open(1).unwrap();
        let mut h = Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        let mut len = 0u64;
        loop {
            let n = r.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
            len += n as u64;
        }
        let mut small = String::new();
        opener.open(2).unwrap().read_to_string(&mut small).unwrap();
        (h.finalize(), len, small)
    })
    .await
    .unwrap();
    let secs = started.elapsed().as_secs_f64();
    eprintln!(
        "transferred {mb} MiB in {secs:.1}s ({:.0} MiB/s)",
        mb as f64 / secs
    );
    assert_eq!(got_len, mb << 20);
    assert_eq!(got_hash, expected, "received bytes match the source");
    assert_eq!(small, "hello from A");

    // Both sides record the transfer as done.
    wait_for("B transfer done", 10, || {
        b.node
            .transfers()
            .into_iter()
            .find(|t| !t.outgoing && t.state == TransferState::Done)
    })
    .await;
    wait_for("A transfer done", 10, || {
        a.node
            .transfers()
            .into_iter()
            .find(|t| t.outgoing && t.state == TransferState::Done)
    })
    .await;
    assert!(big.exists(), "copy (not cut) keeps the original");

    // --- game mode ------------------------------------------------------------
    a.node.on_captured(Captured::MouseMove { x: 1920, y: 300 });
    assert!(a.node.control_state().0.is_some());
    b.node.set_local_game_detected(true); // a game starts on B
    wait_for("A enters game mode", 10, || {
        a.node.game_mode().then_some(())
    })
    .await;
    a.node.on_captured(Captured::MouseMove { x: 970, y: 545 });
    wait_for("relative motion", 10, || {
        b.sink
            .events
            .lock()
            .contains(&InputEvent::MouseRel { dx: 10, dy: 5 })
            .then_some(())
    })
    .await;
    // While in game mode the clipboard is not synced.
    a.node.offer_clipboard(ClipContent::Text("ignored".into()));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(b.clip.try_recv().is_err());

    b.node.set_local_game_detected(false);
    wait_for("A leaves game mode", 10, || {
        (!a.node.game_mode()).then_some(())
    })
    .await;

    // --- forget ---------------------------------------------------------------
    a.node.forget(&b_id).unwrap();
    wait_for("B forgets A too", 10, || {
        b.node
            .peers()
            .into_iter()
            .find(|p| p.device_id == a_id && !p.paired)
    })
    .await;
    assert_eq!(
        a.node.control_state().0,
        None,
        "control returned when forgotten"
    );

    a.node.shutdown().await;
    b.node.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cut_moves_originals_when_enabled() {
    let mut a = start("Cut-A", 48_111, 48_112).await;
    let mut b = start("Cut-B", 48_112, 48_111).await;
    let b_id = b.node.device_id();
    wait_for("connected", 20, || {
        a.node
            .peers()
            .into_iter()
            .find(|p| p.device_id == b_id && p.connected)
    })
    .await;
    assert!(pair(&mut a, &mut b, None).await);
    a.node
        .update_config(|c| c.clipboard.cut_moves = true)
        .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("move-me.txt");
    std::fs::write(&f, b"moving").unwrap();
    a.node.offer_files(vec![f.clone()], true);
    let files = loop {
        match tokio::time::timeout(Duration::from_secs(10), b.clip.recv()).await {
            Ok(Some(Clip::Files(f))) => break f,
            Ok(Some(_)) => continue,
            _ => panic!("no offer"),
        }
    };
    let content = tokio::task::spawn_blocking(move || {
        let mut s = String::new();
        files
            .opener
            .open(0)
            .unwrap()
            .read_to_string(&mut s)
            .unwrap();
        s
    })
    .await
    .unwrap();
    assert_eq!(content, "moving");
    wait_for("original deleted after verified move", 10, || {
        (!f.exists()).then_some(())
    })
    .await;
    a.node.shutdown().await;
    b.node.shutdown().await;
}
