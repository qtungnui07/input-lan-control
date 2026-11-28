//! LAN discovery for ShareDesk.
//!
//! Two mechanisms run side by side and report into the same channel:
//! * **mDNS / DNS-SD** — service type `_sharedesk._udp.local.` (the transport is
//!   QUIC over UDP). Works across most home/office networks.
//! * **UDP beacon** — a small datagram broadcast every couple of seconds on
//!   every IPv4 interface, plus optional unicast targets. Fallback for networks
//!   where multicast is filtered, and the mechanism used by integration tests
//!   (two instances on one machine talk via `127.0.0.1`).

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::sync::mpsc::UnboundedSender;
use tokio::task::JoinHandle;

pub const SERVICE_TYPE: &str = "_sharedesk._udp.local.";
pub const DEFAULT_BEACON_PORT: u16 = 47_811;
const BEACON_MAGIC: &[u8; 4] = b"SHDK";

/// What this device announces about itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Announcement {
    pub device_id: String,
    pub name: String,
    /// QUIC listen port.
    pub port: u16,
    pub protocol: u32,
    pub app_version: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Mdns,
    Beacon,
}

/// A device seen on the network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discovered {
    pub device_id: String,
    pub name: String,
    pub addrs: Vec<SocketAddr>,
    pub protocol: u32,
    pub app_version: String,
    pub source: Source,
}

#[derive(Debug, Clone)]
pub struct DiscoveryConfig {
    pub mdns: bool,
    pub beacon: bool,
    /// UDP port the beacon listens on and broadcasts to.
    pub beacon_port: u16,
    /// Broadcast the beacon on every IPv4 interface.
    pub broadcast: bool,
    /// Extra unicast destinations for the beacon (e.g. `127.0.0.1:47812`).
    pub unicast_targets: Vec<SocketAddr>,
    pub interval: Duration,
}

impl Default for DiscoveryConfig {
    fn default() -> Self {
        Self {
            mdns: true,
            beacon: true,
            beacon_port: DEFAULT_BEACON_PORT,
            broadcast: true,
            unicast_targets: Vec::new(),
            interval: Duration::from_secs(2),
        }
    }
}

/// Running discovery. Dropping it stops announcing and browsing.
pub struct Discovery {
    tasks: Vec<JoinHandle<()>>,
    mdns: Option<mdns_sd::ServiceDaemon>,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for Discovery {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        for t in &self.tasks {
            t.abort();
        }
        if let Some(d) = self.mdns.take() {
            let _ = d.shutdown();
        }
    }
}

/// Encode a beacon datagram.
pub fn encode_beacon(a: &Announcement) -> Vec<u8> {
    let mut v = BEACON_MAGIC.to_vec();
    v.extend(postcard::to_stdvec(a).expect("announcement serializes"));
    v
}

/// Decode a beacon datagram; `None` if it is not ours or malformed.
pub fn decode_beacon(buf: &[u8]) -> Option<Announcement> {
    let body = buf.strip_prefix(BEACON_MAGIC)?;
    postcard::from_bytes(body).ok()
}

/// IPv4 broadcast address of each non-loopback interface.
pub fn broadcast_addrs() -> Vec<Ipv4Addr> {
    let mut out = Vec::new();
    if let Ok(ifs) = if_addrs::get_if_addrs() {
        for i in ifs {
            if i.is_loopback() {
                continue;
            }
            if let if_addrs::IfAddr::V4(v4) = i.addr {
                let b = v4
                    .broadcast
                    .unwrap_or_else(|| Ipv4Addr::from(u32::from(v4.ip) | !u32::from(v4.netmask)));
                if !out.contains(&b) {
                    out.push(b);
                }
            }
        }
    }
    out
}

/// Non-loopback IPv4 addresses of this machine.
pub fn local_ipv4s() -> Vec<Ipv4Addr> {
    if_addrs::get_if_addrs()
        .map(|ifs| {
            ifs.into_iter()
                .filter(|i| !i.is_loopback())
                .filter_map(|i| match i.addr {
                    if_addrs::IfAddr::V4(v4) => Some(v4.ip),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Start discovery. Must be called inside a Tokio runtime.
pub async fn start(
    cfg: DiscoveryConfig,
    me: Announcement,
    tx: UnboundedSender<Discovered>,
) -> anyhow::Result<Discovery> {
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut tasks = Vec::new();
    let mut mdns = None;

    if cfg.beacon {
        let sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, cfg.beacon_port)).await?;
        sock.set_broadcast(true)?;
        let sock = Arc::new(sock);

        // Sender.
        {
            let sock = sock.clone();
            let cfg = cfg.clone();
            let packet = encode_beacon(&me);
            tasks.push(tokio::spawn(async move {
                loop {
                    let mut dests: Vec<SocketAddr> = cfg.unicast_targets.clone();
                    if cfg.broadcast {
                        dests.extend(
                            broadcast_addrs()
                                .into_iter()
                                .map(|b| SocketAddr::new(IpAddr::V4(b), cfg.beacon_port)),
                        );
                    }
                    for d in dests {
                        if let Err(e) = sock.send_to(&packet, d).await {
                            tracing::trace!("beacon to {d} failed: {e}");
                        }
                    }
                    tokio::time::sleep(cfg.interval).await;
                }
            }));
        }
        // Receiver.
        {
            let tx = tx.clone();
            let my_id = me.device_id.clone();
            tasks.push(tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                loop {
                    let (n, from) = match sock.recv_from(&mut buf).await {
                        Ok(v) => v,
                        Err(e) => {
                            // Windows reports ICMP port-unreachable as a recv error.
                            tracing::trace!("beacon recv error: {e}");
                            continue;
                        }
                    };
                    let Some(a) = decode_beacon(&buf[..n]) else {
                        continue;
                    };
                    if a.device_id == my_id {
                        continue;
                    }
                    let _ = tx.send(Discovered {
                        device_id: a.device_id,
                        name: a.name,
                        addrs: vec![SocketAddr::new(from.ip(), a.port)],
                        protocol: a.protocol,
                        app_version: a.app_version,
                        source: Source::Beacon,
                    });
                }
            }));
        }
    }

    if cfg.mdns {
        match start_mdns(&me, tx.clone(), stop.clone()) {
            Ok(d) => mdns = Some(d),
            Err(e) => tracing::warn!("mDNS unavailable, relying on UDP beacon: {e:#}"),
        }
    }

    Ok(Discovery { tasks, mdns, stop })
}

fn start_mdns(
    me: &Announcement,
    tx: UnboundedSender<Discovered>,
    stop: Arc<std::sync::atomic::AtomicBool>,
) -> anyhow::Result<mdns_sd::ServiceDaemon> {
    let daemon = mdns_sd::ServiceDaemon::new()?;
    let ips: Vec<IpAddr> = local_ipv4s().into_iter().map(IpAddr::V4).collect();
    if !ips.is_empty() {
        let mut props = HashMap::new();
        props.insert("id".to_string(), me.device_id.clone());
        props.insert("name".to_string(), me.name.clone());
        props.insert("proto".to_string(), me.protocol.to_string());
        props.insert("ver".to_string(), me.app_version.clone());
        // Instance names must be unique; the device id is.
        let host = format!(
            "sharedesk-{}.local.",
            &me.device_id[..8.min(me.device_id.len())]
        );
        let info = mdns_sd::ServiceInfo::new(
            SERVICE_TYPE,
            &me.device_id,
            &host,
            &ips[..],
            me.port,
            props,
        )?;
        daemon.register(info)?;
    }

    let rx = daemon.browse(SERVICE_TYPE)?;
    let my_id = me.device_id.clone();
    std::thread::Builder::new()
        .name("mdns-browse".into())
        .spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let ev = match rx.recv_timeout(Duration::from_millis(500)) {
                    Ok(ev) => ev,
                    // Timeout or daemon gone; the stop flag ends the loop.
                    Err(_) => continue,
                };
                if let mdns_sd::ServiceEvent::ServiceResolved(info) = ev {
                    let Some(id) = info.get_property_val_str("id") else {
                        continue;
                    };
                    if id == my_id {
                        continue;
                    }
                    let port = info.get_port();
                    let addrs = info
                        .get_addresses_v4()
                        .into_iter()
                        .map(|ip| SocketAddr::new(IpAddr::V4(*ip), port))
                        .collect();
                    let d = Discovered {
                        device_id: id.to_string(),
                        name: info.get_property_val_str("name").unwrap_or(id).to_string(),
                        addrs,
                        protocol: info
                            .get_property_val_str("proto")
                            .and_then(|p| p.parse().ok())
                            .unwrap_or(0),
                        app_version: info.get_property_val_str("ver").unwrap_or("").to_string(),
                        source: Source::Mdns,
                    };
                    if tx.send(d).is_err() {
                        break;
                    }
                }
            }
        })?;
    Ok(daemon)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ann(id: &str, port: u16) -> Announcement {
        Announcement {
            device_id: id.into(),
            name: format!("PC {id}"),
            port,
            protocol: 1,
            app_version: "0.1.0".into(),
        }
    }

    #[test]
    fn beacon_round_trip() {
        let a = ann("abc", 5000);
        assert_eq!(decode_beacon(&encode_beacon(&a)), Some(a));
        assert_eq!(decode_beacon(b"XXXXjunk"), None);
    }

    #[tokio::test]
    async fn two_instances_find_each_other_over_loopback() {
        let cfg = |own: u16, other: u16| DiscoveryConfig {
            mdns: false,
            beacon: true,
            beacon_port: own,
            broadcast: false,
            unicast_targets: vec![SocketAddr::from(([127, 0, 0, 1], other))],
            interval: Duration::from_millis(100),
        };
        let (tx_a, mut rx_a) = tokio::sync::mpsc::unbounded_channel();
        let (tx_b, mut rx_b) = tokio::sync::mpsc::unbounded_channel();
        let _a = start(cfg(47_921, 47_922), ann("device-a", 1111), tx_a)
            .await
            .unwrap();
        let _b = start(cfg(47_922, 47_921), ann("device-b", 2222), tx_b)
            .await
            .unwrap();

        let seen_by_a = tokio::time::timeout(Duration::from_secs(5), rx_a.recv())
            .await
            .unwrap()
            .unwrap();
        let seen_by_b = tokio::time::timeout(Duration::from_secs(5), rx_b.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(seen_by_a.device_id, "device-b");
        assert_eq!(seen_by_a.addrs[0].port(), 2222);
        assert_eq!(seen_by_b.device_id, "device-a");
        assert_eq!(seen_by_b.addrs[0].port(), 1111);
    }
}
