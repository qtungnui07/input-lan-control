//! Clipboard content model and the trait the platform clipboard implements.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sharedesk_transfer::FileEntry;
use std::io::Read;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClipContent {
    /// Plain text (links are text too).
    Text(String),
    /// Rich text: the Windows "HTML Format" payload plus a plain fallback.
    Html { html: String, text: String },
    /// Image as a packed DIB (`CF_DIB` bytes).
    Image { dib: Vec<u8> },
}

impl ClipContent {
    pub fn size(&self) -> usize {
        match self {
            ClipContent::Text(t) => t.len(),
            ClipContent::Html { html, text } => html.len() + text.len(),
            ClipContent::Image { dib } => dib.len(),
        }
    }

    /// Stable hash used to avoid echoing content we just received.
    pub fn digest(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        match self {
            ClipContent::Text(t) => {
                h.update(b"t");
                h.update(t.as_bytes());
            }
            ClipContent::Html { html, text } => {
                h.update(b"h");
                h.update(html.as_bytes());
                h.update(b"\0");
                h.update(text.as_bytes());
            }
            ClipContent::Image { dib } => {
                h.update(b"i");
                h.update(dib);
            }
        }
        h.finalize().into()
    }

    pub fn kind(&self) -> &'static str {
        match self {
            ClipContent::Text(_) => "text",
            ClipContent::Html { .. } => "html",
            ClipContent::Image { .. } => "image",
        }
    }
}

/// Opens one offered remote file for reading; reads pull data over the
/// network (blocking) and fail if the SHA-256 check fails at the end.
pub trait FileOpener: Send + Sync {
    fn open(&self, index: usize) -> std::io::Result<Box<dyn Read + Send>>;
}

/// Files offered by a peer, to be put on the local clipboard as virtual files.
#[derive(Clone)]
pub struct RemoteFiles {
    pub from_peer: String,
    pub transfer: u64,
    pub entries: Vec<FileEntry>,
    pub opener: Arc<dyn FileOpener>,
}

impl std::fmt::Debug for RemoteFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteFiles")
            .field("from_peer", &self.from_peer)
            .field("transfer", &self.transfer)
            .field("entries", &self.entries)
            .finish()
    }
}

/// The local clipboard, as seen by the engine.
pub trait ClipboardSink: Send + Sync {
    fn set_content(&self, content: ClipContent);
    fn set_files(&self, files: RemoteFiles);
}

/// Clipboard that ignores everything (headless).
#[derive(Default)]
pub struct NullClipboard;

impl ClipboardSink for NullClipboard {
    fn set_content(&self, _: ClipContent) {}
    fn set_files(&self, _: RemoteFiles) {}
}
