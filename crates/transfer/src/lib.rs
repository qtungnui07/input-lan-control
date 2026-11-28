//! Chunked, resumable file transfer with SHA-256 verification.
//!
//! Wire format of one file stream (sender → receiver):
//!
//! ```text
//! [ file bytes from `offset` to EOF ][ 32-byte SHA-256 of the WHOLE file ]
//! ```
//!
//! The hash always covers the whole file, so a transfer resumed at `offset > 0`
//! is verified end to end: the sender hashes the prefix `[0, offset)` from disk
//! before streaming, and the receiver keeps its running hasher across resumes.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io;
use std::path::{Path, PathBuf};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt};

/// Size of one read/write chunk.
pub const CHUNK_SIZE: usize = 256 * 1024;

/// A file or directory offered to the peer. `rel_path` uses `/` separators and
/// is relative to the copied item's parent, e.g. `Photos/2024/a.jpg`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub rel_path: String,
    pub is_dir: bool,
    pub size: u64,
    /// Last write time as Windows FILETIME (100ns since 1601), if known.
    pub modified: Option<u64>,
}

/// An entry plus its absolute location on the sending machine.
#[derive(Debug, Clone)]
pub struct LocalItem {
    pub entry: FileEntry,
    pub abs: PathBuf,
}

/// Expand a clipboard file list (files and folders) into a flat list of
/// entries. Directories come before their contents.
pub fn list_items(paths: &[PathBuf]) -> io::Result<Vec<LocalItem>> {
    let mut out = Vec::new();
    for p in paths {
        let name = p
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?
            .to_string_lossy()
            .into_owned();
        walk(p, &name, &mut out)?;
    }
    Ok(out)
}

fn walk(abs: &Path, rel: &str, out: &mut Vec<LocalItem>) -> io::Result<()> {
    let meta = std::fs::metadata(abs)?;
    let modified = meta.modified().ok().and_then(system_time_to_filetime);
    if meta.is_dir() {
        out.push(LocalItem {
            entry: FileEntry {
                rel_path: rel.to_string(),
                is_dir: true,
                size: 0,
                modified,
            },
            abs: abs.to_path_buf(),
        });
        let mut children: Vec<_> = std::fs::read_dir(abs)?.collect::<Result<_, _>>()?;
        children.sort_by_key(|e| e.file_name());
        for child in children {
            let child_rel = format!("{rel}/{}", child.file_name().to_string_lossy());
            walk(&child.path(), &child_rel, out)?;
        }
    } else {
        out.push(LocalItem {
            entry: FileEntry {
                rel_path: rel.to_string(),
                is_dir: false,
                size: meta.len(),
                modified,
            },
            abs: abs.to_path_buf(),
        });
    }
    Ok(())
}

fn system_time_to_filetime(t: std::time::SystemTime) -> Option<u64> {
    // FILETIME epoch (1601-01-01) is 11_644_473_600 s before the Unix epoch.
    let d = t.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some((d.as_secs() + 11_644_473_600) * 10_000_000 + u64::from(d.subsec_nanos()) / 100)
}

/// Total payload bytes (files only) in a list.
pub fn total_size(items: &[FileEntry]) -> u64 {
    items.iter().filter(|e| !e.is_dir).map(|e| e.size).sum()
}

/// SHA-256 of a whole file.
pub async fn hash_file(path: &Path) -> io::Result<[u8; 32]> {
    let mut f = tokio::fs::File::open(path).await?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; CHUNK_SIZE];
    loop {
        let n = f.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().into())
}

/// Stream `path` starting at `offset` into `w`, followed by the 32-byte hash of
/// the whole file. `on_progress` is called with the number of bytes sent so far
/// (counting from `offset`); returning `false` cancels the transfer with
/// [`io::ErrorKind::Interrupted`]. Returns the hash.
pub async fn send_file<W>(
    path: &Path,
    offset: u64,
    w: &mut W,
    mut on_progress: impl FnMut(u64) -> bool,
) -> io::Result<[u8; 32]>
where
    W: AsyncWrite + Unpin,
{
    let mut f = tokio::fs::File::open(path).await?;
    let len = f.metadata().await?.len();
    if offset > len {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "resume offset beyond end of file",
        ));
    }
    let mut h = Sha256::new();
    let mut buf = vec![0u8; CHUNK_SIZE];

    // Hash the prefix the receiver already has.
    let mut remaining_prefix = offset;
    while remaining_prefix > 0 {
        let want = remaining_prefix.min(buf.len() as u64) as usize;
        f.read_exact(&mut buf[..want]).await?;
        h.update(&buf[..want]);
        remaining_prefix -= want as u64;
    }
    f.seek(io::SeekFrom::Start(offset)).await?;

    let mut remaining = len - offset;
    let mut sent = 0u64;
    while remaining > 0 {
        let want = remaining.min(buf.len() as u64) as usize;
        f.read_exact(&mut buf[..want]).await?;
        h.update(&buf[..want]);
        w.write_all(&buf[..want]).await?;
        remaining -= want as u64;
        sent += want as u64;
        if !on_progress(sent) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "transfer cancelled",
            ));
        }
    }
    let digest: [u8; 32] = h.finalize().into();
    w.write_all(&digest).await?;
    w.flush().await?;
    Ok(digest)
}

/// Outcome of a completed receive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verify {
    Ok([u8; 32]),
    Mismatch {
        expected: [u8; 32],
        actual: [u8; 32],
    },
}

/// Receiving side of one file. Survives interrupted streams: call
/// [`Receiver::receive`] again with a new stream that starts at
/// [`Receiver::offset`].
pub struct Receiver {
    size: u64,
    received: u64,
    hasher: Sha256,
}

impl Receiver {
    pub fn new(size: u64) -> Self {
        Self {
            size,
            received: 0,
            hasher: Sha256::new(),
        }
    }

    /// Bytes received and handed to the sink so far; resume from here.
    pub fn offset(&self) -> u64 {
        self.received
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn is_complete(&self) -> bool {
        self.received == self.size
    }

    /// Read the next piece of file data from `r`. Returns `Ok(None)` once the
    /// whole file has been received; then call [`Self::finish`].
    pub async fn next_chunk<R>(&mut self, r: &mut R, buf: &mut [u8]) -> io::Result<Option<usize>>
    where
        R: AsyncRead + Unpin,
    {
        if self.received >= self.size {
            return Ok(None);
        }
        let want = (self.size - self.received).min(buf.len() as u64) as usize;
        let n = r.read(&mut buf[..want]).await?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "stream ended before file was complete",
            ));
        }
        self.hasher.update(&buf[..n]);
        self.received += n as u64;
        Ok(Some(n))
    }

    /// Read the trailer hash and compare it with what was received.
    pub async fn finish<R>(&mut self, r: &mut R) -> io::Result<Verify>
    where
        R: AsyncRead + Unpin,
    {
        let mut expected = [0u8; 32];
        r.read_exact(&mut expected).await?;
        let actual: [u8; 32] = self.hasher.clone().finalize().into();
        Ok(if actual == expected {
            Verify::Ok(actual)
        } else {
            Verify::Mismatch { expected, actual }
        })
    }

    /// Read file bytes from `r` (which must start at [`Self::offset`]) and pass
    /// them to `sink`, then read and check the trailer hash.
    ///
    /// On an I/O error mid-stream the receiver keeps everything delivered so
    /// far, so the caller can reconnect and resume.
    pub async fn receive<R, F>(&mut self, r: &mut R, mut sink: F) -> io::Result<Verify>
    where
        R: AsyncRead + Unpin,
        F: FnMut(&[u8]) -> io::Result<()>,
    {
        let mut buf = vec![0u8; CHUNK_SIZE];
        while let Some(n) = self.next_chunk(r, &mut buf).await? {
            sink(&buf[..n])?;
        }
        self.finish(r).await
    }
}

/// Make a peer-supplied relative path safe to join under a destination
/// directory: rejects absolute paths, `..`, drive prefixes and empty names.
pub fn sanitize_rel_path(rel: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in rel.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') {
            return None;
        }
        out.push(part);
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    fn write_file(dir: &Path, name: &str, len: usize) -> PathBuf {
        let p = dir.join(name);
        let data: Vec<u8> = (0..len).map(|i| (i * 31 % 251) as u8).collect();
        std::fs::write(&p, data).unwrap();
        p
    }

    #[test]
    fn lists_folders_recursively_dirs_first() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("Photos");
        std::fs::create_dir_all(root.join("2024")).unwrap();
        write_file(&root, "a.txt", 10);
        write_file(&root.join("2024"), "b.bin", 20);
        let single = write_file(d.path(), "single.txt", 5);

        let items = list_items(&[root, single]).unwrap();
        let rels: Vec<_> = items.iter().map(|i| i.entry.rel_path.as_str()).collect();
        assert_eq!(
            rels,
            [
                "Photos",
                "Photos/2024",
                "Photos/2024/b.bin",
                "Photos/a.txt",
                "single.txt"
            ]
        );
        let entries: Vec<_> = items.into_iter().map(|i| i.entry).collect();
        assert_eq!(total_size(&entries), 35);
    }

    #[tokio::test]
    async fn round_trip_verifies() {
        let d = tempfile::tempdir().unwrap();
        let p = write_file(d.path(), "f.bin", CHUNK_SIZE * 3 + 123);
        let size = std::fs::metadata(&p).unwrap().len();
        let (mut a, mut b) = duplex(64 * 1024);
        let sender = tokio::spawn(async move { send_file(&p, 0, &mut a, |_| true).await });
        let mut rx = Receiver::new(size);
        let mut got = Vec::new();
        let v = rx
            .receive(&mut b, |c| {
                got.extend_from_slice(c);
                Ok(())
            })
            .await
            .unwrap();
        let sent_hash = sender.await.unwrap().unwrap();
        assert_eq!(v, Verify::Ok(sent_hash));
        assert_eq!(got.len() as u64, size);
    }

    #[tokio::test]
    async fn resumes_after_interruption() {
        let d = tempfile::tempdir().unwrap();
        let p = write_file(d.path(), "f.bin", CHUNK_SIZE * 2 + 777);
        let size = std::fs::metadata(&p).unwrap().len();
        let full = std::fs::read(&p).unwrap();

        // First attempt: the "network" only carries the first 300_000 bytes.
        let mut rx = Receiver::new(size);
        let mut got = Vec::new();
        let partial = full[..300_000].to_vec();
        let mut cut_stream: &[u8] = &partial;
        let err = rx
            .receive(&mut cut_stream, |c| {
                got.extend_from_slice(c);
                Ok(())
            })
            .await
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(rx.offset(), 300_000);

        // Second attempt resumes at the receiver's offset.
        let (mut a, mut b) = duplex(64 * 1024);
        let off = rx.offset();
        let p2 = p.clone();
        let sender = tokio::spawn(async move { send_file(&p2, off, &mut a, |_| true).await });
        let v = rx
            .receive(&mut b, |c| {
                got.extend_from_slice(c);
                Ok(())
            })
            .await
            .unwrap();
        let whole = hash_file(&p).await.unwrap();
        assert_eq!(sender.await.unwrap().unwrap(), whole);
        assert_eq!(v, Verify::Ok(whole));
        assert_eq!(got, full);
    }

    #[tokio::test]
    async fn detects_corruption() {
        let d = tempfile::tempdir().unwrap();
        let p = write_file(d.path(), "f.bin", 5000);
        let mut wire = std::fs::read(&p).unwrap();
        wire.extend_from_slice(&hash_file(&p).await.unwrap());
        wire[10] ^= 0xFF; // flip a payload byte
        let mut rx = Receiver::new(5000);
        let mut r: &[u8] = &wire;
        let v = rx.receive(&mut r, |_| Ok(())).await.unwrap();
        assert!(matches!(v, Verify::Mismatch { .. }));
    }

    #[tokio::test]
    async fn sender_can_cancel() {
        let d = tempfile::tempdir().unwrap();
        let p = write_file(d.path(), "f.bin", CHUNK_SIZE * 4);
        let mut sink = Vec::new();
        let err = send_file(&p, 0, &mut sink, |sent| sent < CHUNK_SIZE as u64 * 2)
            .await
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
        assert_eq!(sink.len(), CHUNK_SIZE * 2);
    }

    #[test]
    fn sanitizes_paths() {
        assert_eq!(
            sanitize_rel_path("a/b\\c.txt"),
            Some(PathBuf::from("a").join("b").join("c.txt"))
        );
        assert_eq!(sanitize_rel_path("../evil"), None);
        assert_eq!(sanitize_rel_path("C:/Windows"), None);
        assert_eq!(sanitize_rel_path("/"), None);
    }
}
