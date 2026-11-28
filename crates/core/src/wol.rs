//! Wake-on-LAN magic packets.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};

pub const WOL_PORT: u16 = 9;
/// How many times each packet is sent (UDP is lossy).
pub const REPEAT: usize = 3;

/// 6 × 0xFF followed by the MAC repeated 16 times.
pub fn magic_packet(mac: [u8; 6]) -> [u8; 102] {
    let mut p = [0xFFu8; 102];
    for i in 0..16 {
        p[6 + i * 6..12 + i * 6].copy_from_slice(&mac);
    }
    p
}

/// Parse `AA:BB:CC:DD:EE:FF` or `AA-BB-CC-DD-EE-FF`.
pub fn parse_mac(s: &str) -> Option<[u8; 6]> {
    let parts: Vec<&str> = s.trim().split([':', '-']).collect();
    if parts.len() != 6 {
        return None;
    }
    let mut mac = [0u8; 6];
    for (i, p) in parts.iter().enumerate() {
        if p.len() != 2 {
            return None;
        }
        mac[i] = u8::from_str_radix(p, 16).ok()?;
    }
    Some(mac)
}

pub fn format_mac(mac: [u8; 6]) -> String {
    mac.iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// Send the magic packet for every MAC, `REPEAT` times, as a broadcast on
/// every IPv4 interface plus the limited broadcast address. Returns how many
/// datagrams were sent successfully.
pub fn wake(macs: &[[u8; 6]]) -> usize {
    let mut sent = 0;
    let mut targets: Vec<(Ipv4Addr, Ipv4Addr)> = Vec::new(); // (bind ip, broadcast)
    if let Ok(ifs) = if_addrs::get_if_addrs() {
        for i in ifs.into_iter().filter(|i| !i.is_loopback()) {
            if let if_addrs::IfAddr::V4(v4) = i.addr {
                let b = v4
                    .broadcast
                    .unwrap_or_else(|| Ipv4Addr::from(u32::from(v4.ip) | !u32::from(v4.netmask)));
                targets.push((v4.ip, b));
            }
        }
    }
    targets.push((Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST));
    for (bind, bcast) in targets {
        let Ok(sock) = UdpSocket::bind(SocketAddr::from((bind, 0))) else {
            continue;
        };
        if sock.set_broadcast(true).is_err() {
            continue;
        }
        for mac in macs {
            let pkt = magic_packet(*mac);
            for _ in 0..REPEAT {
                if sock.send_to(&pkt, (bcast, WOL_PORT)).is_ok() {
                    sent += 1;
                }
            }
        }
    }
    sent
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_format() {
        let mac = [0x00, 0x11, 0x22, 0x33, 0x44, 0x55];
        let p = magic_packet(mac);
        assert_eq!(p.len(), 102);
        assert_eq!(&p[..6], &[0xFF; 6]);
        for i in 0..16 {
            assert_eq!(&p[6 + i * 6..12 + i * 6], &mac);
        }
    }

    #[test]
    fn mac_parsing() {
        let m = parse_mac("aa-bb-cc-dd-ee-0f").unwrap();
        assert_eq!(m, [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0x0F]);
        assert_eq!(format_mac(m), "AA:BB:CC:DD:EE:0F");
        assert_eq!(parse_mac("AA:BB:CC:DD:EE"), None);
        assert_eq!(parse_mac("AA:BB:CC:DD:EE:GG"), None);
    }

    #[test]
    fn packet_reaches_a_listener() {
        // Unicast to loopback to prove the bytes on the wire are correct.
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mac = [1, 2, 3, 4, 5, 6];
        tx.send_to(&magic_packet(mac), rx.local_addr().unwrap())
            .unwrap();
        let mut buf = [0u8; 200];
        let (n, _) = rx.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], &magic_packet(mac)[..]);
    }
}
