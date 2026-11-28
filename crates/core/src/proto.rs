//! Wire protocol: messages on the control stream and headers of bulk streams.
//!
//! Framing: `u32` little-endian length followed by a postcard-encoded value.

use crate::clip::ClipContent;
use crate::input::{InputEvent, LockKeys};
use crate::layout::Monitor;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sharedesk_transfer::FileEntry;
use std::io;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Bumped whenever messages change incompatibly. Peers with a different
/// protocol version do not talk to each other and the UI asks to update.
pub const PROTOCOL_VERSION: u32 = 1;
pub const ALPN: &[u8] = b"sharedesk/1";

/// Limit for one control message.
pub const MAX_CONTROL_MSG: usize = 1 << 20;
/// Limit for one bulk header (clipboard payloads included).
pub const MAX_BULK_HEADER: usize = 512 << 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub device_id: String,
    pub name: String,
    pub app_version: String,
    pub protocol: u32,
    /// MAC addresses of the device's network adapters (for Wake-on-LAN).
    pub macs: Vec<[u8; 6]>,
    pub screens: Vec<Monitor>,
}

/// Messages on the control stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Msg {
    Hello(Hello),

    // --- pairing (allowed before the peer is trusted) ---
    /// "Please show a PIN, I will type it."
    PairRequest,
    PairSpake(Vec<u8>),
    PairConfirm(Vec<u8>),
    PairAbort(String),

    Ping(u64),
    Pong(u64),

    // --- everything below requires a trusted peer ---
    Screens(Vec<Monitor>),
    /// Control enters the receiver; cursor at (`x`, `y`).
    Enter {
        x: i32,
        y: i32,
        locks: LockKeys,
    },
    /// Control leaves the receiver; release everything.
    Leave,
    Input(InputEvent),
    /// The sender's game-mode detection changed.
    GameState(bool),
    /// Files were copied/cut on the sender; data is fetched on paste.
    FileOffer {
        transfer: u64,
        files: Vec<FileEntry>,
        cut: bool,
    },
    /// Receiver asks for one file starting at `offset`.
    FileRequest {
        transfer: u64,
        index: u32,
        offset: u64,
    },
    /// All files of a transfer were received and verified (or it failed).
    TransferDone {
        transfer: u64,
        ok: bool,
    },
    /// Sender (or receiver) cancelled a transfer.
    TransferCancel {
        transfer: u64,
    },
    /// The sender removed this device from its trusted list.
    Forgotten,
    /// "I placed you on my `Side`" — the receiver puts the sender on the
    /// opposite side so both layouts agree.
    PlacedYou(crate::layout::Side),
}

impl Msg {
    /// Messages an untrusted (not yet paired) peer may send.
    pub fn allowed_untrusted(&self) -> bool {
        matches!(
            self,
            Msg::Hello(_)
                | Msg::PairRequest
                | Msg::PairSpake(_)
                | Msg::PairConfirm(_)
                | Msg::PairAbort(_)
                | Msg::Ping(_)
                | Msg::Pong(_)
        )
    }
}

/// First frame of every unidirectional (bulk) stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StreamHeader {
    Clipboard(ClipContent),
    /// Followed by the raw file bytes from `offset` and a 32-byte SHA-256.
    File {
        transfer: u64,
        index: u32,
        offset: u64,
        size: u64,
    },
}

pub async fn write_frame<W, T>(w: &mut W, v: &T) -> io::Result<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let body = postcard::to_stdvec(v).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let len = u32::try_from(body.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "frame too large"))?;
    let mut buf = Vec::with_capacity(4 + body.len());
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(&body);
    w.write_all(&buf).await
}

pub async fn read_frame<R, T>(r: &mut R, max: usize) -> io::Result<T>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut len = [0u8; 4];
    r.read_exact(&mut len).await?;
    let len = u32::from_le_bytes(len) as usize;
    if len > max {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame exceeds limit",
        ));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await?;
    postcard::from_bytes(&body).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::MouseButton;

    #[tokio::test]
    async fn frames_round_trip() {
        let msgs = vec![
            Msg::Hello(Hello {
                device_id: "id".into(),
                name: "PC".into(),
                app_version: "0.1.0".into(),
                protocol: PROTOCOL_VERSION,
                macs: vec![[1, 2, 3, 4, 5, 6]],
                screens: vec![],
            }),
            Msg::Input(InputEvent::Button {
                button: MouseButton::X2,
                down: true,
            }),
            Msg::FileRequest {
                transfer: 7,
                index: 3,
                offset: 5_000_000_000,
            },
        ];
        let mut wire = Vec::new();
        for m in &msgs {
            write_frame(&mut wire, m).await.unwrap();
        }
        let mut r: &[u8] = &wire;
        for m in &msgs {
            let got: Msg = read_frame(&mut r, MAX_CONTROL_MSG).await.unwrap();
            assert_eq!(&got, m);
        }
    }

    #[tokio::test]
    async fn oversized_frame_rejected() {
        let mut wire = Vec::new();
        write_frame(&mut wire, &Msg::PairSpake(vec![0; 100]))
            .await
            .unwrap();
        let mut r: &[u8] = &wire;
        assert!(read_frame::<_, Msg>(&mut r, 10).await.is_err());
    }

    #[test]
    fn untrusted_gate() {
        assert!(Msg::PairRequest.allowed_untrusted());
        assert!(!Msg::Leave.allowed_untrusted());
        assert!(!Msg::Input(InputEvent::MouseRel { dx: 1, dy: 1 }).allowed_untrusted());
    }
}
