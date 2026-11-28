//! The ShareDesk node: discovery, connections, pairing, input forwarding,
//! clipboard and file transfer, glued together.
//!
//! One QUIC connection per peer. The dialer opens one bidirectional *control*
//! stream carrying [`Msg`] frames (input events, pairing, offers). Bulk data —
//! clipboard payloads and file contents — travels on separate unidirectional
//! streams so a large transfer never delays mouse movement.

use crate::clip::{ClipContent, ClipboardSink, FileOpener, RemoteFiles};
use crate::config::{AppConfig, Paths, TrustStore, TrustedDevice};
use crate::controller::{Action, Controller, PeerSlot};
use crate::gamemode::GameMode;
use crate::identity::{short_fingerprint, Identity};
use crate::input::{Captured, InputEvent, InputSink};
use crate::layout::{Monitor, Rect, Side};
use crate::pairing::{generate_pin, Pairing, Role};
use crate::proto::{
    read_frame, write_frame, Hello, Msg, StreamHeader, MAX_BULK_HEADER, MAX_CONTROL_MSG,
    PROTOCOL_VERSION,
};
use crate::update::{compare_peer, PeerVersion};
use crate::{net, wol};
use parking_lot::{Mutex, RwLock};
use sharedesk_discovery::{self as discovery, Announcement, Discovered, DiscoveryConfig};
use sharedesk_transfer::{self as transfer, FileEntry, LocalItem, Verify};
use std::collections::{HashMap, HashSet};
use std::io::{self, Read};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

/// How long a woken peer has to come online before the UI says "no response".
pub const WAKE_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a reader waits for a dropped peer to come back before failing.
pub const RESUME_TIMEOUT: Duration = Duration::from_secs(60);
const PAIRING_TIMEOUT: Duration = Duration::from_secs(120);
const SEEN_TIMEOUT: Duration = Duration::from_secs(30);

pub struct NodeOptions {
    pub paths: Paths,
    pub config: AppConfig,
    pub identity: Identity,
    pub bind: SocketAddr,
    pub discovery: DiscoveryConfig,
    pub sink: Arc<dyn InputSink>,
    pub clipboard: Arc<dyn ClipboardSink>,
    pub screens: Vec<Monitor>,
    pub macs: Vec<[u8; 6]>,
    pub app_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    PeersChanged,
    /// Show this PIN; the user types it on `peer`.
    PairingPin {
        peer: String,
        name: String,
        pin: String,
    },
    PairingFinished {
        peer: String,
        name: String,
        ok: bool,
        error: Option<String>,
    },
    ControlChanged,
    GameMode(bool),
    TransfersChanged,
    ClipboardReceived {
        from: String,
        kind: &'static str,
    },
    Wake {
        peer: String,
        state: WakeState,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakeState {
    Waking,
    Awake,
    NoResponse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerStatus {
    Online,
    Offline,
    Waking,
    NoResponse,
}

#[derive(Debug, Clone)]
pub struct PeerInfo {
    pub device_id: String,
    pub name: String,
    pub app_version: String,
    pub paired: bool,
    pub connected: bool,
    pub status: PeerStatus,
    pub latency_ms: Option<u32>,
    pub side: Option<Side>,
    pub version: PeerVersion,
    pub addrs: Vec<SocketAddr>,
    pub short_fingerprint: Option<String>,
    pub screens: Vec<Monitor>,
    pub pairing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferState {
    Running,
    Done,
    Failed(String),
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct TransferInfo {
    pub id: u64,
    pub peer: String,
    pub peer_name: String,
    pub title: String,
    pub outgoing: bool,
    pub total: u64,
    pub done: u64,
    pub state: TransferState,
    pub started: Instant,
    pub finished: Option<Instant>,
    per_file: HashMap<u32, u64>,
}

impl TransferInfo {
    pub fn bytes_per_sec(&self) -> f64 {
        let end = self.finished.unwrap_or_else(Instant::now);
        let secs = end.duration_since(self.started).as_secs_f64().max(0.001);
        self.done as f64 / secs
    }
    pub fn fraction(&self) -> f32 {
        if self.total == 0 {
            1.0
        } else {
            (self.done as f64 / self.total as f64).min(1.0) as f32
        }
    }
}

struct Link {
    id: u64,
    conn: quinn::Connection,
    tx: mpsc::UnboundedSender<Msg>,
    fingerprint: String,
    trusted: bool,
    dialed_by_me: bool,
}

struct PairSession {
    role: Role,
    pin: Option<String>,
    pairing: Option<Pairing>,
    started: Instant,
}

struct Peer {
    device_id: String,
    name: String,
    addrs: Vec<SocketAddr>,
    app_version: String,
    protocol: u32,
    link: Option<Link>,
    dialing: bool,
    first_seen: Instant,
    last_seen: Instant,
    pairing: Option<PairSession>,
    latency_ms: Option<u32>,
    screens: Vec<Monitor>,
    macs: Vec<[u8; 6]>,
    game: bool,
    wake_started: Option<Instant>,
    no_response: bool,
}

impl Peer {
    fn new(device_id: String) -> Self {
        let now = Instant::now();
        Self {
            name: device_id.clone(),
            device_id,
            addrs: Vec::new(),
            app_version: String::new(),
            protocol: PROTOCOL_VERSION,
            link: None,
            dialing: false,
            first_seen: now,
            last_seen: now,
            pairing: None,
            latency_ms: None,
            screens: Vec::new(),
            macs: Vec::new(),
            game: false,
            wake_started: None,
            no_response: false,
        }
    }
    fn trusted_link(&self) -> Option<&Link> {
        self.link.as_ref().filter(|l| l.trusted)
    }
}

struct Outgoing {
    items: Vec<LocalItem>,
    cut: bool,
}

struct Incoming {
    peer: String,
    files: Vec<FileEntry>,
    verified: HashSet<u32>,
}

#[derive(Default)]
struct Transfers {
    list: Vec<TransferInfo>,
    outgoing: HashMap<u64, Outgoing>,
    incoming: HashMap<u64, Incoming>,
    cancelled: HashSet<u64>,
}

type FileWaiter = oneshot::Sender<(quinn::RecvStream, u64)>;

struct Shared {
    paths: Paths,
    identity: Identity,
    app_version: String,
    macs: Vec<[u8; 6]>,
    sink: Arc<dyn InputSink>,
    clipboard: Arc<dyn ClipboardSink>,
    config: RwLock<AppConfig>,
    trust: RwLock<TrustStore>,
    peers: Mutex<HashMap<String, Peer>>,
    controller: Mutex<Controller>,
    game: Mutex<GameMode>,
    controlled_by: Mutex<Option<String>>,
    screens: RwLock<Vec<Monitor>>,
    transfers: Mutex<Transfers>,
    file_waiters: Mutex<HashMap<(u64, u32), FileWaiter>>,
    last_clip_in: Mutex<Option<[u8; 32]>>,
    endpoint: quinn::Endpoint,
    events: mpsc::UnboundedSender<Event>,
    rt: tokio::runtime::Handle,
    next_id: AtomicU64,
    closed: AtomicBool,
}

/// Handle to a running node. Cheap to clone.
#[derive(Clone)]
pub struct Node {
    s: Arc<Shared>,
    _discovery: Arc<Mutex<Option<discovery::Discovery>>>,
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn rects(m: &[Monitor]) -> Vec<Rect> {
    m.iter().map(|m| m.rect).collect()
}

impl Node {
    /// Start listening, discovering and connecting. Must run inside Tokio.
    pub async fn start(
        opts: NodeOptions,
        events: mpsc::UnboundedSender<Event>,
    ) -> anyhow::Result<Node> {
        let endpoint = net::endpoint(&opts.identity, opts.bind)?;
        let trust = TrustStore::load(&opts.paths)?;
        let mut controller = Controller::new(rects(&opts.screens));
        controller.policy = opts.config.switch_policy();
        controller.hotkeys = opts.config.hotkeys();
        let game = GameMode::new(opts.config.game.auto_detect);
        let s = Arc::new(Shared {
            paths: opts.paths,
            identity: opts.identity,
            app_version: opts.app_version,
            macs: opts.macs,
            sink: opts.sink,
            clipboard: opts.clipboard,
            config: RwLock::new(opts.config),
            trust: RwLock::new(trust),
            peers: Mutex::new(HashMap::new()),
            controller: Mutex::new(controller),
            game: Mutex::new(game),
            controlled_by: Mutex::new(None),
            screens: RwLock::new(opts.screens),
            transfers: Mutex::new(Transfers::default()),
            file_waiters: Mutex::new(HashMap::new()),
            last_clip_in: Mutex::new(None),
            endpoint,
            events,
            rt: tokio::runtime::Handle::current(),
            next_id: AtomicU64::new(u64::from(rand::random::<u32>()) << 20),
            closed: AtomicBool::new(false),
        });

        // Known devices show up (offline) even before discovery sees them.
        {
            let trust = s.trust.read();
            let mut peers = s.peers.lock();
            for d in &trust.devices {
                let mut p = Peer::new(d.device_id.clone());
                p.name = d.name.clone();
                p.addrs = d.last_addr.into_iter().collect();
                p.macs = d.macs.iter().filter_map(|m| wol::parse_mac(m)).collect();
                peers.insert(d.device_id.clone(), p);
            }
        }
        s.refresh_controller();

        let port = s.endpoint.local_addr()?.port();
        let (dtx, mut drx) = mpsc::unbounded_channel();
        let cfg = s.config.read().clone();
        let disc = discovery::start(
            opts.discovery,
            Announcement {
                device_id: cfg.device_id.clone(),
                name: cfg.device_name.clone(),
                port,
                protocol: PROTOCOL_VERSION,
                app_version: s.app_version.clone(),
            },
            dtx,
        )
        .await?;

        {
            let s = s.clone();
            tokio::spawn(async move {
                while let Some(d) = drx.recv().await {
                    s.on_discovered(d);
                }
            });
        }
        {
            let s = s.clone();
            tokio::spawn(async move {
                while let Some(incoming) = s.endpoint.accept().await {
                    let s = s.clone();
                    tokio::spawn(async move {
                        match incoming.await {
                            Ok(conn) => s.run_connection(conn, false).await,
                            Err(e) => tracing::debug!("incoming connection failed: {e}"),
                        }
                    });
                }
            });
        }
        {
            let s = s.clone();
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_secs(1));
                while !s.closed.load(Ordering::Relaxed) {
                    tick.tick().await;
                    s.tick();
                }
            });
        }

        tracing::info!(
            "node {} listening on {}",
            cfg.device_id,
            s.endpoint.local_addr()?
        );
        Ok(Node {
            s,
            _discovery: Arc::new(Mutex::new(Some(disc))),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.s.endpoint.local_addr().expect("endpoint bound")
    }

    pub fn device_id(&self) -> String {
        self.s.config.read().device_id.clone()
    }

    pub fn fingerprint(&self) -> String {
        self.s.identity.fingerprint.clone()
    }

    pub fn config(&self) -> AppConfig {
        self.s.config.read().clone()
    }

    /// Change settings, save them and apply them immediately.
    pub fn update_config(&self, f: impl FnOnce(&mut AppConfig)) -> anyhow::Result<()> {
        let cfg = {
            let mut c = self.s.config.write();
            f(&mut c);
            c.clone()
        };
        cfg.save(&self.s.paths)?;
        {
            let mut ctl = self.s.controller.lock();
            ctl.policy = cfg.switch_policy();
            ctl.hotkeys = cfg.hotkeys();
        }
        {
            let mut g = self.s.game.lock();
            g.auto_enabled = cfg.game.auto_detect;
        }
        self.s.apply_game_mode();
        self.s.refresh_controller();
        self.s.emit(Event::PeersChanged);
        Ok(())
    }

    pub fn peers(&self) -> Vec<PeerInfo> {
        self.s.peer_infos()
    }

    /// This machine's monitors (as last detected).
    pub fn local_screens(&self) -> Vec<Monitor> {
        self.s.screens.read().clone()
    }

    /// Dial a device by address (manual "add by IP").
    pub fn connect_to(&self, addr: SocketAddr) {
        let s = self.s.clone();
        self.s.rt.spawn(async move { s.dial(None, addr).await });
    }

    /// Ask `peer` to show a PIN; then call [`Node::submit_pin`].
    pub fn request_pairing(&self, peer: &str) -> anyhow::Result<()> {
        let mut peers = self.s.peers.lock();
        let p = peers
            .get_mut(peer)
            .ok_or_else(|| anyhow::anyhow!("unknown device"))?;
        let link = p
            .link
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("device is not connected"))?;
        link.tx.send(Msg::PairRequest).ok();
        p.pairing = Some(PairSession {
            role: Role::Enterer,
            pin: None,
            pairing: None,
            started: Instant::now(),
        });
        drop(peers);
        self.s.emit(Event::PeersChanged);
        Ok(())
    }

    /// The user typed the PIN shown on `peer`.
    pub fn submit_pin(&self, peer: &str, pin: &str) -> anyhow::Result<()> {
        let my_id = self.device_id();
        let my_fp = self.s.identity.fingerprint.clone();
        let mut peers = self.s.peers.lock();
        let p = peers
            .get_mut(peer)
            .ok_or_else(|| anyhow::anyhow!("unknown device"))?;
        let link = p
            .link
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("device is not connected"))?;
        let pairing = Pairing::start(Role::Enterer, pin, peer, &my_id, &link.fingerprint, &my_fp)?;
        link.tx
            .send(Msg::PairSpake(pairing.message().to_vec()))
            .ok();
        p.pairing = Some(PairSession {
            role: Role::Enterer,
            pin: None,
            pairing: Some(pairing),
            started: Instant::now(),
        });
        Ok(())
    }

    pub fn cancel_pairing(&self, peer: &str) {
        let mut peers = self.s.peers.lock();
        if let Some(p) = peers.get_mut(peer) {
            if p.pairing.take().is_some() {
                if let Some(l) = &p.link {
                    l.tx.send(Msg::PairAbort("cancelled".into())).ok();
                }
            }
        }
        drop(peers);
        self.s.emit(Event::PeersChanged);
    }

    /// Remove a paired device ("Forget").
    pub fn forget(&self, peer: &str) -> anyhow::Result<()> {
        {
            let mut t = self.s.trust.write();
            t.remove(peer);
            t.save(&self.s.paths)?;
        }
        {
            let mut c = self.s.config.write();
            c.layout.remove(peer);
            c.save(&self.s.paths)?;
        }
        {
            let mut peers = self.s.peers.lock();
            if let Some(p) = peers.get_mut(peer) {
                if let Some(l) = p.link.as_mut() {
                    l.tx.send(Msg::Forgotten).ok();
                    l.trusted = false;
                }
            }
        }
        self.s.refresh_controller();
        self.s.emit(Event::PeersChanged);
        Ok(())
    }

    /// Place a paired device next to this one (or remove it from the layout).
    pub fn set_side(&self, peer: &str, side: Option<Side>) -> anyhow::Result<()> {
        self.update_config(|c| {
            if let Some(side) = side {
                // One device per side: whoever sat there moves out.
                c.layout.retain(|_, s| *s != side);
                c.layout.insert(peer.to_string(), side);
            } else {
                c.layout.remove(peer);
            }
        })?;
        if let Some(side) = side {
            self.s.send_to(peer, Msg::PlacedYou(side));
        }
        Ok(())
    }

    /// Feed one event from the local hooks. Returns `true` to swallow it.
    pub fn on_captured(&self, ev: Captured) -> bool {
        let decision = self.s.controller.lock().on_event(ev, Instant::now());
        self.s.execute(decision.actions);
        decision.swallow
    }

    pub fn set_local_screens(&self, screens: Vec<Monitor>) {
        *self.s.screens.write() = screens.clone();
        self.s.controller.lock().set_local_screens(rects(&screens));
        self.s.broadcast_trusted(Msg::Screens(screens));
    }

    /// Feed local game detection (full-screen app / listed game).
    pub fn set_local_game_detected(&self, detected: bool) {
        let changed = {
            let mut g = self.s.game.lock();
            let changed = g.local_detected != detected;
            g.set_local_detected(detected);
            changed
        };
        if changed {
            self.s.broadcast_trusted(Msg::GameState(detected));
            self.s.apply_game_mode();
        }
    }

    pub fn toggle_game_mode(&self) -> bool {
        self.s.game.lock().toggle();
        self.s.apply_game_mode()
    }

    pub fn game_mode(&self) -> bool {
        self.s.game.lock().active()
    }

    /// (peer we control, peer controlling us)
    pub fn control_state(&self) -> (Option<String>, Option<String>) {
        (
            self.s
                .controller
                .lock()
                .controlled_peer()
                .map(str::to_string),
            self.s.controlled_by.lock().clone(),
        )
    }

    /// Bring control back to this machine.
    pub fn return_home(&self) {
        let actions = self.s.controller.lock().return_home();
        self.s.execute(actions);
    }

    /// Local clipboard changed (text / HTML / image).
    pub fn offer_clipboard(&self, content: ClipContent) {
        self.s.offer_clipboard(content);
    }

    /// Files were copied (`cut == false`) or cut locally.
    pub fn offer_files(&self, paths: Vec<PathBuf>, cut: bool) {
        let s = self.s.clone();
        self.s
            .rt
            .spawn(async move { s.offer_files(paths, cut).await });
    }

    pub fn transfers(&self) -> Vec<TransferInfo> {
        self.s.transfers.lock().list.clone()
    }

    pub fn cancel_transfer(&self, id: u64) {
        self.s.cancel_transfer(id, true);
    }

    pub fn clear_finished_transfers(&self) {
        self.s
            .transfers
            .lock()
            .list
            .retain(|t| t.state == TransferState::Running);
        self.s.emit(Event::TransfersChanged);
    }

    /// Open a file offered by `peer` for reading (blocking reads, verified).
    pub fn open_remote_file(
        &self,
        peer: &str,
        transfer: u64,
        index: u32,
    ) -> io::Result<RemoteFileReader> {
        self.s.clone().open_remote_file(peer, transfer, index)
    }

    pub async fn shutdown(&self) {
        self.s.closed.store(true, Ordering::Relaxed);
        self.return_home();
        self._discovery.lock().take();
        self.s.endpoint.close(0u32.into(), b"bye");
        let _ = tokio::time::timeout(Duration::from_secs(1), self.s.endpoint.wait_idle()).await;
    }
}

impl Shared {
    fn emit(&self, e: Event) {
        let _ = self.events.send(e);
    }

    fn my_id(&self) -> String {
        self.config.read().device_id.clone()
    }

    fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    fn hello(&self) -> Hello {
        let c = self.config.read();
        Hello {
            device_id: c.device_id.clone(),
            name: c.device_name.clone(),
            app_version: self.app_version.clone(),
            protocol: PROTOCOL_VERSION,
            macs: self.macs.clone(),
            screens: self.screens.read().clone(),
        }
    }

    fn peer_infos(&self) -> Vec<PeerInfo> {
        let trust = self.trust.read();
        let cfg = self.config.read();
        let peers = self.peers.lock();
        let mut out: Vec<PeerInfo> = peers
            .values()
            .map(|p| {
                let paired = trust.get(&p.device_id).is_some();
                let connected = p.link.is_some();
                let status = if p.trusted_link().is_some() || (!paired && connected) {
                    PeerStatus::Online
                } else if p.wake_started.is_some() {
                    PeerStatus::Waking
                } else if p.no_response {
                    PeerStatus::NoResponse
                } else {
                    PeerStatus::Offline
                };
                PeerInfo {
                    device_id: p.device_id.clone(),
                    name: p.name.clone(),
                    app_version: p.app_version.clone(),
                    paired,
                    connected,
                    status,
                    latency_ms: p.latency_ms,
                    side: cfg.layout.get(&p.device_id).copied(),
                    version: if p.app_version.is_empty() {
                        PeerVersion::Same
                    } else {
                        compare_peer(
                            PROTOCOL_VERSION,
                            &self.app_version,
                            p.protocol,
                            &p.app_version,
                        )
                    },
                    addrs: p.addrs.clone(),
                    short_fingerprint: p.link.as_ref().map(|l| short_fingerprint(&l.fingerprint)),
                    screens: p.screens.clone(),
                    pairing: p.pairing.is_some(),
                }
            })
            .collect();
        out.sort_by(|a, b| b.paired.cmp(&a.paired).then(a.name.cmp(&b.name)));
        out
    }

    fn on_discovered(self: &Arc<Self>, d: Discovered) {
        let mut changed = false;
        {
            let mut peers = self.peers.lock();
            let p = peers.entry(d.device_id.clone()).or_insert_with(|| {
                changed = true;
                Peer::new(d.device_id.clone())
            });
            p.last_seen = Instant::now();
            if p.name != d.name {
                p.name = d.name.clone();
                changed = true;
            }
            for a in d.addrs {
                if !p.addrs.contains(&a) {
                    p.addrs.insert(0, a);
                    changed = true;
                }
            }
            p.addrs.truncate(6);
            if p.protocol != d.protocol || p.app_version != d.app_version {
                p.protocol = d.protocol;
                p.app_version = d.app_version;
                changed = true;
            }
        }
        if changed {
            self.emit(Event::PeersChanged);
        }
        self.maybe_dial(&d.device_id);
    }

    /// Dial a peer if we have no connection. The device with the smaller id
    /// dials right away; the other waits a few seconds so both rarely dial at
    /// once (duplicates are resolved in `register_link` anyway).
    fn maybe_dial(self: &Arc<Self>, device_id: &str) {
        let my_id = self.my_id();
        let addr = {
            let mut peers = self.peers.lock();
            let Some(p) = peers.get_mut(device_id) else {
                return;
            };
            if p.link.is_some() || p.dialing || p.protocol != PROTOCOL_VERSION {
                return;
            }
            let lower = my_id.as_str() < device_id;
            if !lower && p.first_seen.elapsed() < Duration::from_secs(3) {
                return;
            }
            let Some(addr) = p.addrs.first().copied() else {
                return;
            };
            p.dialing = true;
            addr
        };
        let s = self.clone();
        let id = device_id.to_string();
        self.rt.spawn(async move { s.dial(Some(id), addr).await });
    }

    async fn dial(self: Arc<Self>, device_id: Option<String>, addr: SocketAddr) {
        let res = async {
            let connecting = self.endpoint.connect(addr, net::SERVER_NAME)?;
            let conn = tokio::time::timeout(Duration::from_secs(5), connecting).await??;
            anyhow::Ok(conn)
        }
        .await;
        if let Some(id) = &device_id {
            if let Some(p) = self.peers.lock().get_mut(id) {
                p.dialing = false;
            }
        }
        match res {
            Ok(conn) => self.run_connection(conn, true).await,
            Err(e) => tracing::debug!("dial {addr} failed: {e:#}"),
        }
    }

    async fn run_connection(self: Arc<Self>, conn: quinn::Connection, dialed_by_me: bool) {
        let Some(fp) = net::peer_fingerprint(&conn) else {
            conn.close(1u32.into(), b"no certificate");
            return;
        };
        let streams = if dialed_by_me {
            conn.open_bi().await
        } else {
            conn.accept_bi().await
        };
        let Ok((mut send, mut recv)) = streams else {
            return;
        };
        if write_frame(&mut send, &Msg::Hello(self.hello()))
            .await
            .is_err()
        {
            return;
        }
        let hello = match tokio::time::timeout(
            Duration::from_secs(5),
            read_frame::<_, Msg>(&mut recv, MAX_CONTROL_MSG),
        )
        .await
        {
            Ok(Ok(Msg::Hello(h))) => h,
            _ => {
                conn.close(2u32.into(), b"expected hello");
                return;
            }
        };
        if hello.device_id == self.my_id() {
            conn.close(3u32.into(), b"self");
            return;
        }
        let peer_id = hello.device_id.clone();
        let remote = conn.remote_address();

        if hello.protocol != PROTOCOL_VERSION {
            {
                let mut peers = self.peers.lock();
                let p = peers
                    .entry(peer_id.clone())
                    .or_insert_with(|| Peer::new(peer_id.clone()));
                p.name = hello.name.clone();
                p.app_version = hello.app_version.clone();
                p.protocol = hello.protocol;
            }
            tracing::warn!(
                "{} speaks protocol {} (we speak {PROTOCOL_VERSION}); update needed",
                hello.name,
                hello.protocol
            );
            self.emit(Event::PeersChanged);
            conn.close(4u32.into(), b"protocol mismatch");
            return;
        }

        let (tx, mut rx) = mpsc::unbounded_channel::<Msg>();
        let link_id = self.next_id();
        let trusted = self.trust.read().is_trusted(&peer_id, &fp);
        if !self.register_link(
            &hello,
            remote,
            Link {
                id: link_id,
                conn: conn.clone(),
                tx: tx.clone(),
                fingerprint: fp.clone(),
                trusted,
                dialed_by_me,
            },
        ) {
            conn.close(5u32.into(), b"duplicate");
            return;
        }
        tracing::info!("connected to {} ({remote}), trusted={trusted}", hello.name);

        // Writer.
        tokio::spawn(async move {
            while let Some(m) = rx.recv().await {
                if write_frame(&mut send, &m).await.is_err() {
                    break;
                }
            }
        });
        // Bulk streams.
        {
            let s = self.clone();
            let conn = conn.clone();
            let peer_id = peer_id.clone();
            tokio::spawn(async move {
                while let Ok(stream) = conn.accept_uni().await {
                    let s = s.clone();
                    let peer_id = peer_id.clone();
                    tokio::spawn(async move { s.on_bulk(&peer_id, link_id, stream).await });
                }
            });
        }
        // Latency.
        {
            let tx = tx.clone();
            let conn = conn.clone();
            tokio::spawn(async move {
                let mut t = tokio::time::interval(Duration::from_secs(2));
                while conn.close_reason().is_none() {
                    t.tick().await;
                    if tx.send(Msg::Ping(now_millis())).is_err() {
                        break;
                    }
                }
            });
        }

        self.after_connect(&peer_id);

        // Reader.
        loop {
            match read_frame::<_, Msg>(&mut recv, MAX_CONTROL_MSG).await {
                Ok(m) => self.on_msg(&peer_id, link_id, m),
                Err(e) => {
                    tracing::info!("connection to {} ended: {e}", hello.name);
                    break;
                }
            }
        }
        conn.close(0u32.into(), b"closed");
        self.on_link_closed(&peer_id, link_id);
    }

    /// Store a new link; returns `false` if an existing link wins.
    fn register_link(&self, hello: &Hello, remote: SocketAddr, link: Link) -> bool {
        let my_id = self.my_id();
        let mut peers = self.peers.lock();
        let p = peers
            .entry(hello.device_id.clone())
            .or_insert_with(|| Peer::new(hello.device_id.clone()));
        if let Some(old) = &p.link {
            let old_alive = old.conn.close_reason().is_none();
            // Keep the connection dialed by the device with the smaller id.
            let preferred_dialer_is_me = my_id < hello.device_id;
            if old_alive && old.dialed_by_me == preferred_dialer_is_me {
                return false;
            }
            old.conn.close(5u32.into(), b"replaced");
        }
        p.name = hello.name.clone();
        p.app_version = hello.app_version.clone();
        p.protocol = hello.protocol;
        p.screens = hello.screens.clone();
        if !hello.macs.is_empty() {
            p.macs = hello.macs.clone();
        }
        if !p.addrs.contains(&remote) {
            p.addrs.insert(0, remote);
        }
        p.last_seen = Instant::now();
        p.link = Some(link);
        p.dialing = false;
        p.no_response = false;
        true
    }

    fn after_connect(self: &Arc<Self>, peer_id: &str) {
        let (trusted, woke) = {
            let mut peers = self.peers.lock();
            let Some(p) = peers.get_mut(peer_id) else {
                return;
            };
            let woke = p.wake_started.take().is_some();
            (p.trusted_link().is_some(), woke)
        };
        if trusted {
            self.remember_peer(peer_id);
            let local_game = self.game.lock().local_detected;
            if local_game {
                self.send_to(peer_id, Msg::GameState(true));
            }
        }
        if woke {
            self.emit(Event::Wake {
                peer: peer_id.into(),
                state: WakeState::Awake,
            });
        }
        self.refresh_controller();
        self.emit(Event::PeersChanged);
    }

    /// Update the trusted record (address, MACs, name) of a connected peer.
    fn remember_peer(&self, peer_id: &str) {
        let (name, addr, macs) = {
            let peers = self.peers.lock();
            let Some(p) = peers.get(peer_id) else { return };
            let addr = p.link.as_ref().map(|l| l.conn.remote_address());
            (
                p.name.clone(),
                addr,
                p.macs
                    .iter()
                    .map(|m| wol::format_mac(*m))
                    .collect::<Vec<_>>(),
            )
        };
        let mut t = self.trust.write();
        if let Some(d) = t.get_mut(peer_id) {
            let before = d.clone();
            d.name = name;
            if addr.is_some() {
                d.last_addr = addr;
            }
            if !macs.is_empty() {
                d.macs = macs;
            }
            if *d != before {
                if let Err(e) = t.save(&self.paths) {
                    tracing::warn!("saving devices.toml failed: {e:#}");
                }
            }
        }
    }

    fn on_link_closed(self: &Arc<Self>, peer_id: &str, link_id: u64) {
        {
            let mut peers = self.peers.lock();
            if let Some(p) = peers.get_mut(peer_id) {
                if p.link.as_ref().is_some_and(|l| l.id == link_id) {
                    p.link = None;
                    p.latency_ms = None;
                    p.pairing = None;
                    p.game = false;
                }
            }
        }
        // If that peer was controlling us, let go of every key it pressed.
        let was_controller = {
            let mut c = self.controlled_by.lock();
            if c.as_deref() == Some(peer_id) {
                *c = None;
                true
            } else {
                false
            }
        };
        if was_controller {
            self.sink.release_all();
            self.emit(Event::ControlChanged);
        }
        self.refresh_controller();
        self.emit(Event::PeersChanged);
    }

    fn send_to(&self, peer_id: &str, m: Msg) -> bool {
        let peers = self.peers.lock();
        peers
            .get(peer_id)
            .and_then(|p| p.trusted_link())
            .is_some_and(|l| l.tx.send(m).is_ok())
    }

    fn send_any(&self, peer_id: &str, m: Msg) {
        let peers = self.peers.lock();
        if let Some(l) = peers.get(peer_id).and_then(|p| p.link.as_ref()) {
            let _ = l.tx.send(m);
        }
    }

    fn broadcast_trusted(&self, m: Msg) {
        let peers = self.peers.lock();
        for p in peers.values() {
            if let Some(l) = p.trusted_link() {
                let _ = l.tx.send(m.clone());
            }
        }
    }

    fn trusted_conns(&self) -> Vec<(String, quinn::Connection)> {
        self.peers
            .lock()
            .values()
            .filter_map(|p| {
                p.trusted_link()
                    .map(|l| (p.device_id.clone(), l.conn.clone()))
            })
            .collect()
    }

    fn on_msg(self: &Arc<Self>, peer_id: &str, link_id: u64, m: Msg) {
        let trusted = {
            let peers = self.peers.lock();
            match peers.get(peer_id).and_then(|p| p.link.as_ref()) {
                Some(l) if l.id == link_id => l.trusted,
                _ => return,
            }
        };
        if !trusted && !m.allowed_untrusted() {
            // Never log the message itself: it may carry keystrokes.
            tracing::debug!("ignoring message from untrusted {peer_id}");
            return;
        }
        match m {
            Msg::Hello(_) => {}
            Msg::Ping(t) => self.send_any(peer_id, Msg::Pong(t)),
            Msg::Pong(t) => {
                let ms = now_millis().saturating_sub(t) as u32;
                if let Some(p) = self.peers.lock().get_mut(peer_id) {
                    p.latency_ms = Some(ms);
                }
            }
            Msg::PairRequest => self.on_pair_request(peer_id),
            Msg::PairSpake(msg) => self.on_pair_spake(peer_id, &msg),
            Msg::PairConfirm(tag) => self.on_pair_confirm(peer_id, &tag),
            Msg::PairAbort(reason) => {
                let had = self
                    .peers
                    .lock()
                    .get_mut(peer_id)
                    .and_then(|p| p.pairing.take())
                    .is_some();
                if had {
                    self.pairing_done(peer_id, false, Some(reason));
                }
            }
            Msg::Screens(s) => {
                if let Some(p) = self.peers.lock().get_mut(peer_id) {
                    p.screens = s;
                }
                self.refresh_controller();
            }
            Msg::Enter { x, y, locks } => {
                *self.controlled_by.lock() = Some(peer_id.to_string());
                self.sink.set_lock_keys(locks);
                self.sink.inject(&InputEvent::MouseAbs { x, y });
                self.emit(Event::ControlChanged);
            }
            Msg::Leave => {
                let mut c = self.controlled_by.lock();
                if c.as_deref() == Some(peer_id) {
                    *c = None;
                    drop(c);
                    self.sink.release_all();
                    self.emit(Event::ControlChanged);
                }
            }
            Msg::Input(ev) => {
                let accept = {
                    let c = self.controlled_by.lock();
                    c.as_deref() == Some(peer_id)
                };
                if accept {
                    self.sink.inject(&ev);
                }
            }
            Msg::GameState(on) => {
                if let Some(p) = self.peers.lock().get_mut(peer_id) {
                    p.game = on;
                }
                self.apply_game_mode();
            }
            Msg::FileOffer {
                transfer,
                files,
                cut: _,
            } => self.on_file_offer(peer_id, transfer, files),
            Msg::FileRequest {
                transfer,
                index,
                offset,
            } => {
                let s = self.clone();
                let peer = peer_id.to_string();
                self.rt
                    .spawn(async move { s.serve_file(&peer, transfer, index, offset).await });
            }
            Msg::TransferDone { transfer, ok } => self.on_transfer_done(peer_id, transfer, ok),
            Msg::TransferCancel { transfer } => self.cancel_transfer(transfer, false),
            Msg::PlacedYou(side) => {
                let want = side.opposite();
                let changed = {
                    let mut c = self.config.write();
                    let taken = c.layout.iter().any(|(id, s)| *s == want && id != peer_id);
                    if taken || c.layout.get(peer_id) == Some(&want) {
                        false
                    } else {
                        c.layout.insert(peer_id.to_string(), want);
                        let _ = c.save(&self.paths);
                        true
                    }
                };
                if changed {
                    self.refresh_controller();
                    self.emit(Event::PeersChanged);
                }
            }
            Msg::Forgotten => {
                {
                    let mut t = self.trust.write();
                    if t.remove(peer_id) {
                        let _ = t.save(&self.paths);
                    }
                }
                {
                    let mut c = self.config.write();
                    if c.layout.remove(peer_id).is_some() {
                        let _ = c.save(&self.paths);
                    }
                }
                if let Some(l) = self
                    .peers
                    .lock()
                    .get_mut(peer_id)
                    .and_then(|p| p.link.as_mut())
                {
                    l.trusted = false;
                }
                self.refresh_controller();
                self.emit(Event::PeersChanged);
            }
        }
    }

    // ---------------------------------------------------------------- pairing

    fn on_pair_request(&self, peer_id: &str) {
        let pin = generate_pin();
        let name = {
            let mut peers = self.peers.lock();
            let Some(p) = peers.get_mut(peer_id) else {
                return;
            };
            p.pairing = Some(PairSession {
                role: Role::Displayer,
                pin: Some(pin.clone()),
                pairing: None,
                started: Instant::now(),
            });
            p.name.clone()
        };
        self.emit(Event::PairingPin {
            peer: peer_id.into(),
            name,
            pin,
        });
        self.emit(Event::PeersChanged);
    }

    fn on_pair_spake(&self, peer_id: &str, msg: &[u8]) {
        let my_id = self.my_id();
        let my_fp = self.identity.fingerprint.clone();
        let result: Result<(), String> = (|| {
            let mut peers = self.peers.lock();
            let p = peers.get_mut(peer_id).ok_or("unknown")?;
            let link = p.link.as_ref().ok_or("not connected")?;
            let tx = link.tx.clone();
            let peer_fp = link.fingerprint.clone();
            let session = p.pairing.as_mut().ok_or("no pairing in progress")?;
            match session.role {
                Role::Displayer => {
                    let pin = session.pin.take().ok_or("PIN already used")?;
                    let mut pairing =
                        Pairing::start(Role::Displayer, &pin, &my_id, peer_id, &my_fp, &peer_fp)
                            .map_err(|e| e.to_string())?;
                    tx.send(Msg::PairSpake(pairing.message().to_vec())).ok();
                    let tag = pairing.receive(msg).map_err(|e| e.to_string())?;
                    tx.send(Msg::PairConfirm(tag)).ok();
                    session.pairing = Some(pairing);
                }
                Role::Enterer => {
                    let pairing = session.pairing.as_mut().ok_or("PIN not entered")?;
                    let tag = pairing.receive(msg).map_err(|e| e.to_string())?;
                    tx.send(Msg::PairConfirm(tag)).ok();
                }
            }
            Ok(())
        })();
        if let Err(e) = result {
            self.send_any(peer_id, Msg::PairAbort(e.clone()));
            if let Some(p) = self.peers.lock().get_mut(peer_id) {
                p.pairing = None;
            }
            self.pairing_done(peer_id, false, Some(e));
        }
    }

    fn on_pair_confirm(&self, peer_id: &str, tag: &[u8]) {
        let outcome = {
            let mut peers = self.peers.lock();
            let Some(p) = peers.get_mut(peer_id) else {
                return;
            };
            let Some(session) = p.pairing.take() else {
                return;
            };
            let role = session.role;
            let Some(pairing) = session.pairing else {
                return;
            };
            match pairing.verify(tag) {
                Ok(()) => {
                    let fp = p.link.as_ref().map(|l| l.fingerprint.clone());
                    if let Some(l) = p.link.as_mut() {
                        l.trusted = true;
                    }
                    Ok((
                        p.name.clone(),
                        fp,
                        p.macs.clone(),
                        p.link.as_ref().map(|l| l.conn.remote_address()),
                        role,
                    ))
                }
                Err(e) => Err(e.to_string()),
            }
        };
        match outcome {
            Ok((name, Some(fp), macs, addr, role)) => {
                {
                    let mut t = self.trust.write();
                    t.upsert(TrustedDevice {
                        device_id: peer_id.into(),
                        name,
                        fingerprint: fp,
                        macs: macs.iter().map(|m| wol::format_mac(*m)).collect(),
                        last_addr: addr,
                    });
                    if let Err(e) = t.save(&self.paths) {
                        tracing::warn!("saving devices.toml failed: {e:#}");
                    }
                }
                // The device that started pairing picks the layout and tells
                // the other one, which mirrors it (see `PlacedYou`).
                let placed = if role == Role::Enterer {
                    let mut c = self.config.write();
                    let side = c.layout.get(peer_id).copied().or_else(|| c.free_side());
                    if let Some(side) = side {
                        c.layout.insert(peer_id.into(), side);
                        let _ = c.save(&self.paths);
                    }
                    side
                } else {
                    None
                };
                // The peer needs our screens now that it trusts us.
                self.send_to(peer_id, Msg::Screens(self.screens.read().clone()));
                if let Some(side) = placed {
                    self.send_to(peer_id, Msg::PlacedYou(side));
                }
                self.refresh_controller();
                self.pairing_done(peer_id, true, None);
            }
            Ok((_, None, _, _, _)) => {
                self.pairing_done(peer_id, false, Some("not connected".into()))
            }
            // No PairAbort here: the peer's own confirmation check fails the
            // same way, and a late abort could kill a fresh retry.
            Err(e) => self.pairing_done(peer_id, false, Some(e)),
        }
    }

    fn pairing_done(&self, peer_id: &str, ok: bool, error: Option<String>) {
        let name = self
            .peers
            .lock()
            .get(peer_id)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        tracing::info!("pairing with {name}: ok={ok} {error:?}");
        self.emit(Event::PairingFinished {
            peer: peer_id.into(),
            name,
            ok,
            error,
        });
        self.emit(Event::PeersChanged);
    }

    // ------------------------------------------------------- input / control

    fn refresh_controller(&self) {
        let slots: Vec<PeerSlot> = {
            let cfg = self.config.read();
            let trust = self.trust.read();
            let peers = self.peers.lock();
            cfg.layout
                .iter()
                .filter(|(id, _)| trust.get(id).is_some())
                .map(|(id, side)| {
                    let p = peers.get(id);
                    let screens = p
                        .map(|p| rects(&p.screens))
                        .filter(|r| !r.is_empty())
                        .unwrap_or_else(|| vec![Rect::new(0, 0, 1920, 1080)]);
                    PeerSlot {
                        device_id: id.clone(),
                        side: *side,
                        screens,
                        online: p.is_some_and(|p| p.trusted_link().is_some()),
                        can_wake: p.is_some_and(|p| !p.macs.is_empty()),
                    }
                })
                .collect()
        };
        let actions = self.controller.lock().set_peers(slots);
        self.execute(actions);
    }

    fn execute(&self, actions: Vec<Action>) {
        for a in actions {
            match a {
                Action::Send { peer, ev } => {
                    self.send_to(&peer, Msg::Input(ev));
                }
                Action::Enter { peer, x, y } => {
                    let locks = self.sink.lock_keys();
                    self.send_to(&peer, Msg::Enter { x, y, locks });
                    let park = self.controller.lock().park();
                    self.sink.hide_cursor_at(Some(park));
                    self.apply_game_mode();
                    self.emit(Event::ControlChanged);
                }
                Action::Leave { peer } => {
                    self.send_to(&peer, Msg::Leave);
                    self.sink.hide_cursor_at(None);
                    self.apply_game_mode();
                    self.emit(Event::ControlChanged);
                }
                Action::WarpLocal { x, y } => self.sink.warp_cursor(x, y),
                Action::InjectLocal(ev) => self.sink.inject(&ev),
                Action::Wake { peer } => self.wake(&peer),
                Action::ToggleGameMode => {
                    self.game.lock().toggle();
                    self.apply_game_mode();
                }
            }
        }
    }

    fn wake(&self, peer_id: &str) {
        let macs = {
            let mut peers = self.peers.lock();
            let Some(p) = peers.get_mut(peer_id) else {
                return;
            };
            p.wake_started = Some(Instant::now());
            p.no_response = false;
            p.macs.clone()
        };
        if macs.is_empty() {
            return;
        }
        tracing::info!("waking {peer_id}");
        self.rt.spawn_blocking(move || wol::wake(&macs));
        self.emit(Event::Wake {
            peer: peer_id.into(),
            state: WakeState::Waking,
        });
        self.emit(Event::PeersChanged);
    }

    /// Recompute game mode from local + controlled-peer detection; push the
    /// result into the controller. Returns whether it is active.
    fn apply_game_mode(&self) -> bool {
        let controlled = self.controller.lock().controlled_peer().map(str::to_string);
        let remote_game = controlled
            .and_then(|id| self.peers.lock().get(&id).map(|p| p.game))
            .unwrap_or(false);
        let (active, changed) = {
            let mut g = self.game.lock();
            g.set_remote_detected(remote_game);
            let active = g.active();
            let mut ctl = self.controller.lock();
            let changed = ctl.game_mode() != active;
            ctl.set_game_mode(active);
            (active, changed)
        };
        if changed {
            tracing::info!("game mode {}", if active { "on" } else { "off" });
            self.emit(Event::GameMode(active));
        }
        active
    }

    fn tick(self: &Arc<Self>) {
        let mut events = Vec::new();
        let mut dial = Vec::new();
        {
            let trust = self.trust.read();
            let mut peers = self.peers.lock();
            let now = Instant::now();
            peers.retain(|id, p| {
                trust.get(id).is_some()
                    || p.link.is_some()
                    || now.duration_since(p.last_seen) < SEEN_TIMEOUT
            });
            for p in peers.values_mut() {
                if let Some(t) = p.wake_started {
                    if p.link.is_none() && now.duration_since(t) > WAKE_TIMEOUT {
                        p.wake_started = None;
                        p.no_response = true;
                        events.push(Event::Wake {
                            peer: p.device_id.clone(),
                            state: WakeState::NoResponse,
                        });
                        events.push(Event::PeersChanged);
                    }
                }
                if let Some(s) = &p.pairing {
                    if now.duration_since(s.started) > PAIRING_TIMEOUT {
                        p.pairing = None;
                        events.push(Event::PairingFinished {
                            peer: p.device_id.clone(),
                            name: p.name.clone(),
                            ok: false,
                            error: Some("timeout".into()),
                        });
                    }
                }
                if p.link.is_none() && !p.dialing && !p.addrs.is_empty() {
                    dial.push(p.device_id.clone());
                }
            }
        }
        for e in events {
            self.emit(e);
        }
        for id in dial {
            self.maybe_dial(&id);
        }
    }

    // -------------------------------------------------------------- clipboard

    fn clipboard_allowed(&self) -> bool {
        self.config.read().clipboard.enabled && self.game.lock().effects().clipboard_sync
    }

    fn offer_clipboard(self: &Arc<Self>, content: ClipContent) {
        if !self.clipboard_allowed() {
            return;
        }
        if *self.last_clip_in.lock() == Some(content.digest()) {
            return; // we just received this from a peer
        }
        if content.size() as u64 > self.config.read().clipboard.max_auto_bytes {
            tracing::info!(
                "clipboard {} too large to sync ({} bytes)",
                content.kind(),
                content.size()
            );
            return;
        }
        let header = Arc::new(StreamHeader::Clipboard(content));
        for (peer, conn) in self.trusted_conns() {
            let header = header.clone();
            self.rt.spawn(async move {
                let r = async {
                    let mut s = conn.open_uni().await?;
                    s.set_priority(-1)?;
                    write_frame(&mut s, &*header).await?;
                    s.finish()?;
                    anyhow::Ok(())
                }
                .await;
                if let Err(e) = r {
                    tracing::debug!("clipboard to {peer} failed: {e:#}");
                }
            });
        }
    }

    async fn on_bulk(self: Arc<Self>, peer_id: &str, link_id: u64, mut stream: quinn::RecvStream) {
        let trusted = {
            let peers = self.peers.lock();
            peers
                .get(peer_id)
                .and_then(|p| p.link.as_ref())
                .is_some_and(|l| l.id == link_id && l.trusted)
        };
        if !trusted {
            let _ = stream.stop(1u32.into());
            return;
        }
        let header: StreamHeader = match read_frame(&mut stream, MAX_BULK_HEADER).await {
            Ok(h) => h,
            Err(e) => {
                tracing::debug!("bad bulk stream from {peer_id}: {e}");
                return;
            }
        };
        match header {
            StreamHeader::Clipboard(content) => {
                if !self.clipboard_allowed() {
                    return;
                }
                let kind = content.kind();
                *self.last_clip_in.lock() = Some(content.digest());
                self.clipboard.set_content(content);
                self.emit(Event::ClipboardReceived {
                    from: peer_id.into(),
                    kind,
                });
            }
            StreamHeader::File {
                transfer,
                index,
                offset: _,
                size,
            } => {
                let waiter = self.file_waiters.lock().remove(&(transfer, index));
                match waiter {
                    Some(w) => {
                        let _ = w.send((stream, size));
                    }
                    None => {
                        let _ = stream.stop(2u32.into());
                    }
                }
            }
        }
    }

    // ---------------------------------------------------------- file transfer

    async fn offer_files(self: Arc<Self>, paths: Vec<PathBuf>, cut: bool) {
        if !self.clipboard_allowed() || !self.game.lock().effects().file_transfers {
            return;
        }
        let items = match tokio::task::spawn_blocking(move || transfer::list_items(&paths)).await {
            Ok(Ok(items)) => items,
            Ok(Err(e)) => {
                tracing::warn!("cannot read copied files: {e}");
                return;
            }
            Err(_) => return,
        };
        if items.is_empty() {
            return;
        }
        let id = self.next_id();
        let files: Vec<FileEntry> = items.iter().map(|i| i.entry.clone()).collect();
        self.transfers
            .lock()
            .outgoing
            .insert(id, Outgoing { items, cut });
        tracing::info!(
            "offering {} entries (transfer {id}, cut={cut})",
            files.len()
        );
        self.broadcast_trusted(Msg::FileOffer {
            transfer: id,
            files,
            cut,
        });
    }

    fn on_file_offer(self: &Arc<Self>, peer_id: &str, transfer: u64, files: Vec<FileEntry>) {
        if !self.clipboard_allowed() {
            return;
        }
        self.transfers.lock().incoming.insert(
            transfer,
            Incoming {
                peer: peer_id.into(),
                files: files.clone(),
                verified: HashSet::new(),
            },
        );
        let opener = Arc::new(NodeOpener {
            s: Arc::downgrade(self),
            peer: peer_id.into(),
            transfer,
        });
        self.clipboard.set_files(RemoteFiles {
            from_peer: peer_id.into(),
            transfer,
            entries: files,
            opener,
        });
        self.emit(Event::ClipboardReceived {
            from: peer_id.into(),
            kind: "files",
        });
    }

    fn title_for(files: &[FileEntry]) -> String {
        let top: Vec<&FileEntry> = files.iter().filter(|f| !f.rel_path.contains('/')).collect();
        match top.as_slice() {
            [one] => one.rel_path.clone(),
            many => format!("{} items", many.len()),
        }
    }

    /// Create or update the transfer row for (`id`, `peer`, direction).
    fn progress(&self, id: u64, peer: &str, outgoing: bool, file: u32, bytes: u64) {
        let mut t = self.transfers.lock();
        let entry_idx = t
            .list
            .iter()
            .position(|x| x.id == id && x.peer == peer && x.outgoing == outgoing);
        let idx = match entry_idx {
            Some(i) => i,
            None => {
                let files: Vec<FileEntry> = if outgoing {
                    t.outgoing
                        .get(&id)
                        .map(|o| o.items.iter().map(|i| i.entry.clone()).collect())
                        .unwrap_or_default()
                } else {
                    t.incoming
                        .get(&id)
                        .map(|i| i.files.clone())
                        .unwrap_or_default()
                };
                let peer_name = self
                    .peers
                    .lock()
                    .get(peer)
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| peer.to_string());
                t.list.push(TransferInfo {
                    id,
                    peer: peer.into(),
                    peer_name,
                    title: Self::title_for(&files),
                    outgoing,
                    total: transfer::total_size(&files),
                    done: 0,
                    state: TransferState::Running,
                    started: Instant::now(),
                    finished: None,
                    per_file: HashMap::new(),
                });
                t.list.len() - 1
            }
        };
        let row = &mut t.list[idx];
        // Only byte counts change here. The state is owned by `finish_row`:
        // a late progress update (e.g. after the peer already confirmed the
        // transfer) must never flip a finished row back to Running.
        row.per_file.insert(file, bytes);
        row.done = row.per_file.values().sum();
        drop(t);
        self.emit(Event::TransfersChanged);
    }

    fn finish_row(&self, id: u64, peer: &str, outgoing: bool, state: TransferState) {
        let mut t = self.transfers.lock();
        if let Some(row) = t
            .list
            .iter_mut()
            .find(|x| x.id == id && x.peer == peer && x.outgoing == outgoing)
        {
            if row.state == TransferState::Running {
                row.state = state;
                row.finished = Some(Instant::now());
            }
        }
        drop(t);
        self.emit(Event::TransfersChanged);
    }

    fn is_cancelled(&self, id: u64) -> bool {
        self.transfers.lock().cancelled.contains(&id)
    }

    fn cancel_transfer(&self, id: u64, notify_peers: bool) {
        let peers: Vec<String> = {
            let mut t = self.transfers.lock();
            t.cancelled.insert(id);
            let mut peers = Vec::new();
            for row in t.list.iter_mut().filter(|r| r.id == id) {
                if row.state == TransferState::Running {
                    row.state = TransferState::Cancelled;
                    row.finished = Some(Instant::now());
                }
                peers.push(row.peer.clone());
            }
            peers
        };
        if notify_peers {
            for p in peers {
                self.send_to(&p, Msg::TransferCancel { transfer: id });
            }
        }
        self.emit(Event::TransfersChanged);
    }

    async fn serve_file(self: Arc<Self>, peer: &str, id: u64, index: u32, offset: u64) {
        if self.is_cancelled(id) {
            return;
        }
        let path = {
            let t = self.transfers.lock();
            t.outgoing
                .get(&id)
                .and_then(|o| o.items.get(index as usize))
                .filter(|i| !i.entry.is_dir)
                .map(|i| (i.abs.clone(), i.entry.size))
        };
        let Some((path, size)) = path else {
            tracing::warn!("{peer} asked for unknown file {id}/{index}");
            return;
        };
        let Some(conn) = self
            .peers
            .lock()
            .get(peer)
            .and_then(|p| p.trusted_link())
            .map(|l| l.conn.clone())
        else {
            return;
        };
        self.progress(id, peer, true, index, offset);
        let r = async {
            let mut s = conn.open_uni().await?;
            s.set_priority(-2)?;
            write_frame(
                &mut s,
                &StreamHeader::File {
                    transfer: id,
                    index,
                    offset,
                    size,
                },
            )
            .await?;
            let me = self.clone();
            let mut last = Instant::now();
            transfer::send_file(&path, offset, &mut s, |sent| {
                if last.elapsed() > Duration::from_millis(150) {
                    last = Instant::now();
                    me.progress(id, peer, true, index, offset + sent);
                }
                !me.is_cancelled(id)
            })
            .await?;
            s.finish()?;
            let _ = s.stopped().await;
            anyhow::Ok(())
        }
        .await;
        match r {
            Ok(()) => self.progress(id, peer, true, index, size),
            Err(e) => {
                tracing::info!("sending {} to {peer} stopped: {e:#}", path.display());
            }
        }
    }

    fn on_transfer_done(&self, peer: &str, id: u64, ok: bool) {
        let cut_items = {
            let t = self.transfers.lock();
            t.outgoing
                .get(&id)
                .filter(|o| o.cut && ok && self.config.read().clipboard.cut_moves)
                .map(|o| {
                    o.items
                        .iter()
                        .filter(|i| !i.entry.rel_path.contains('/'))
                        .map(|i| i.abs.clone())
                        .collect::<Vec<_>>()
                })
        };
        self.finish_row(
            id,
            peer,
            true,
            if ok {
                TransferState::Done
            } else {
                TransferState::Failed("peer reported an error".into())
            },
        );
        if let Some(paths) = cut_items {
            // Cut + paste on the other machine = move: remove the originals
            // only now that every file was verified there.
            self.rt.spawn_blocking(move || {
                for p in paths {
                    let r = if p.is_dir() {
                        std::fs::remove_dir_all(&p)
                    } else {
                        std::fs::remove_file(&p)
                    };
                    match r {
                        Ok(()) => tracing::info!("moved (deleted original) {}", p.display()),
                        Err(e) => tracing::warn!("could not delete {}: {e}", p.display()),
                    }
                }
            });
            self.transfers.lock().outgoing.remove(&id);
        }
    }

    fn open_remote_file(
        self: Arc<Self>,
        peer: &str,
        id: u64,
        index: u32,
    ) -> io::Result<RemoteFileReader> {
        let size = {
            let t = self.transfers.lock();
            let inc = t
                .incoming
                .get(&id)
                .filter(|i| i.peer == peer)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "transfer not offered"))?;
            let f = inc
                .files
                .get(index as usize)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such file"))?;
            if f.is_dir {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "is a directory",
                ));
            }
            f.size
        };
        let (tx, rx) = mpsc::channel(16);
        let dropped = Arc::new(AtomicBool::new(false));
        let peer = peer.to_string();
        let flag = dropped.clone();
        let rt = self.rt.clone();
        rt.spawn(async move { self.fetch(peer, id, index, size, tx, flag).await });
        Ok(RemoteFileReader {
            rx,
            buf: Vec::new(),
            pos: 0,
            eof: false,
            dropped,
        })
    }

    async fn wait_for_conn(&self, peer: &str, timeout: Duration) -> Option<quinn::Connection> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(c) = self
                .peers
                .lock()
                .get(peer)
                .and_then(|p| p.trusted_link())
                .map(|l| l.conn.clone())
            {
                return Some(c);
            }
            if Instant::now() >= deadline || self.closed.load(Ordering::Relaxed) {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    async fn fetch(
        self: Arc<Self>,
        peer: String,
        id: u64,
        index: u32,
        size: u64,
        tx: mpsc::Sender<io::Result<Vec<u8>>>,
        reader_dropped: Arc<AtomicBool>,
    ) {
        let mut rx = transfer::Receiver::new(size);
        let mut buf = vec![0u8; transfer::CHUNK_SIZE];
        let mut stalled_since = Instant::now();
        self.progress(id, &peer, false, index, 0);
        loop {
            if self.is_cancelled(id) || reader_dropped.load(Ordering::Relaxed) {
                let _ = tx
                    .send(Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled")))
                    .await;
                return;
            }
            if stalled_since.elapsed() > RESUME_TIMEOUT {
                let msg = "peer did not come back";
                self.finish_row(id, &peer, false, TransferState::Failed(msg.into()));
                let _ = tx
                    .send(Err(io::Error::new(io::ErrorKind::TimedOut, msg)))
                    .await;
                return;
            }
            if self.wait_for_conn(&peer, RESUME_TIMEOUT).await.is_none() {
                continue;
            }
            let (wtx, wrx) = oneshot::channel();
            self.file_waiters.lock().insert((id, index), wtx);
            if !self.send_to(
                &peer,
                Msg::FileRequest {
                    transfer: id,
                    index,
                    offset: rx.offset(),
                },
            ) {
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }
            let Ok(Ok((mut stream, _))) = tokio::time::timeout(Duration::from_secs(15), wrx).await
            else {
                self.file_waiters.lock().remove(&(id, index));
                continue;
            };
            let mut last = Instant::now();
            let interrupted = loop {
                match rx.next_chunk(&mut stream, &mut buf).await {
                    Ok(Some(n)) => {
                        stalled_since = Instant::now();
                        if tx.send(Ok(buf[..n].to_vec())).await.is_err() {
                            let _ = stream.stop(3u32.into());
                            return; // reader gone
                        }
                        if last.elapsed() > Duration::from_millis(150) {
                            last = Instant::now();
                            self.progress(id, &peer, false, index, rx.offset());
                        }
                        if self.is_cancelled(id) {
                            let _ = stream.stop(4u32.into());
                            break true;
                        }
                    }
                    Ok(None) => break false,
                    Err(e) => {
                        tracing::info!(
                            "file stream {id}/{index} interrupted at {}: {e}",
                            rx.offset()
                        );
                        break true;
                    }
                }
            };
            if interrupted {
                continue; // resume from rx.offset()
            }
            match rx.finish(&mut stream).await {
                Ok(Verify::Ok(_)) => {
                    self.progress(id, &peer, false, index, size);
                    let _ = tx.send(Ok(Vec::new())).await; // EOF marker
                    self.file_verified(&peer, id, index);
                    return;
                }
                Ok(Verify::Mismatch { .. }) => {
                    let msg = "SHA-256 mismatch";
                    self.finish_row(id, &peer, false, TransferState::Failed(msg.into()));
                    self.send_to(
                        &peer,
                        Msg::TransferDone {
                            transfer: id,
                            ok: false,
                        },
                    );
                    let _ = tx
                        .send(Err(io::Error::new(io::ErrorKind::InvalidData, msg)))
                        .await;
                    return;
                }
                Err(_) => continue,
            }
        }
    }

    fn file_verified(&self, peer: &str, id: u64, index: u32) {
        let all_done = {
            let mut t = self.transfers.lock();
            let Some(inc) = t.incoming.get_mut(&id) else {
                return;
            };
            inc.verified.insert(index);
            let n_files = inc.files.iter().filter(|f| !f.is_dir).count();
            inc.verified.len() == n_files
        };
        if all_done {
            self.finish_row(id, peer, false, TransferState::Done);
            self.send_to(
                peer,
                Msg::TransferDone {
                    transfer: id,
                    ok: true,
                },
            );
        }
    }
}

struct NodeOpener {
    s: std::sync::Weak<Shared>,
    peer: String,
    transfer: u64,
}

impl FileOpener for NodeOpener {
    fn open(&self, index: usize) -> io::Result<Box<dyn Read + Send>> {
        let s = self
            .s
            .upgrade()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "ShareDesk stopped"))?;
        Ok(Box::new(s.open_remote_file(
            &self.peer,
            self.transfer,
            index as u32,
        )?))
    }
}

/// Blocking reader over a remote file. Must not be used from inside the Tokio
/// runtime (it blocks); the Windows clipboard calls it from its COM thread.
pub struct RemoteFileReader {
    rx: mpsc::Receiver<io::Result<Vec<u8>>>,
    buf: Vec<u8>,
    pos: usize,
    eof: bool,
    dropped: Arc<AtomicBool>,
}

impl Read for RemoteFileReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.pos < self.buf.len() {
                let n = out.len().min(self.buf.len() - self.pos);
                out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
                self.pos += n;
                return Ok(n);
            }
            if self.eof {
                return Ok(0);
            }
            match self.rx.blocking_recv() {
                Some(Ok(v)) if v.is_empty() => self.eof = true,
                Some(Ok(v)) => {
                    self.buf = v;
                    self.pos = 0;
                }
                Some(Err(e)) => return Err(e),
                None => {
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "transfer aborted",
                    ))
                }
            }
        }
    }
}

impl Drop for RemoteFileReader {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::Relaxed);
    }
}
