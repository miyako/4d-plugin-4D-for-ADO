//! Length-prefixed framing.
//!
//! Every frame starts with a 16-byte header, all integers big-endian:
//!
//! ```text
//! offset size field
//! 0      2    magic      "DG" (0x44 0x47)
//! 2      1    major      protocol major version (1)
//! 3      1    kind       1 = JSON control frame, 2 = blob chunk
//! 4      1    flags      bit 0 = MORE (blob continues in next chunk); other bits 0
//! 5      1    reserved   0
//! 6      2    aux        JSON frame: number of blobs that follow; blob chunk: 0
//! 8      4    request_id correlates a response with its request
//! 12     4    length     payload length in bytes
//! ```
//!
//! A message is one JSON frame followed by `aux` blobs. Each blob is one or more
//! blob-chunk frames with the same request id; every chunk except the last has
//! the MORE flag. An empty blob is a single zero-length chunk without MORE.

use crate::errors::{ErrorCode, WireError};
use std::io::{self, Read, Write};

pub const MAGIC: [u8; 2] = *b"DG";
pub const HEADER_LEN: usize = 16;
pub const KIND_JSON: u8 = 1;
pub const KIND_BLOB: u8 = 2;
pub const FLAG_MORE: u8 = 0x01;
/// Size of blob chunks written by this implementation.
pub const DEFAULT_CHUNK: usize = 1 << 20;

#[derive(Debug, Clone, Copy)]
pub struct FrameLimits {
    /// Maximum JSON payload length.
    pub max_json: usize,
    /// Maximum single blob-chunk payload length.
    pub max_chunk: usize,
    /// Maximum size of one reassembled blob.
    pub max_blob: usize,
    /// Maximum sum of all blob sizes in one message.
    pub max_total_blob: usize,
    /// Maximum number of blobs in one message.
    pub max_blobs: usize,
}

impl Default for FrameLimits {
    fn default() -> Self {
        FrameLimits {
            max_json: 16 << 20,
            max_chunk: 4 << 20,
            max_blob: 256 << 20,
            max_total_blob: 512 << 20,
            max_blobs: 4096,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub request_id: u32,
    pub json: Vec<u8>,
    pub blobs: Vec<Vec<u8>>,
}

#[derive(Debug)]
pub enum FrameError {
    /// Clean end of stream before any byte of a new message.
    Eof,
    Io(io::Error),
    Protocol(String),
    TooLarge(String),
}

impl From<io::Error> for FrameError {
    fn from(e: io::Error) -> Self {
        FrameError::Io(e)
    }
}

impl FrameError {
    pub fn to_wire(&self) -> WireError {
        match self {
            FrameError::Eof => WireError::new(ErrorCode::ConnectionLost, "connection closed by peer"),
            FrameError::Io(e) => match e.kind() {
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => {
                    WireError::new(ErrorCode::Timeout, format!("network timeout: {}", e))
                }
                _ => WireError::new(ErrorCode::ConnectionLost, format!("network error: {}", e)),
            },
            FrameError::Protocol(m) => WireError::new(ErrorCode::Protocol, m.clone()),
            FrameError::TooLarge(m) => WireError::new(ErrorCode::LimitExceeded, m.clone()),
        }
    }
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FrameError::Eof => write!(f, "end of stream"),
            FrameError::Io(e) => write!(f, "io: {}", e),
            FrameError::Protocol(m) => write!(f, "protocol: {}", m),
            FrameError::TooLarge(m) => write!(f, "too large: {}", m),
        }
    }
}

struct Header {
    kind: u8,
    flags: u8,
    aux: u16,
    request_id: u32,
    len: u32,
}

fn encode_header(kind: u8, flags: u8, aux: u16, request_id: u32, len: u32) -> [u8; HEADER_LEN] {
    let mut h = [0u8; HEADER_LEN];
    h[0..2].copy_from_slice(&MAGIC);
    h[2] = crate::PROTOCOL_MAJOR;
    h[3] = kind;
    h[4] = flags;
    h[5] = 0;
    h[6..8].copy_from_slice(&aux.to_be_bytes());
    h[8..12].copy_from_slice(&request_id.to_be_bytes());
    h[12..16].copy_from_slice(&len.to_be_bytes());
    h
}

fn read_header<R: Read>(r: &mut R, first: bool) -> Result<Header, FrameError> {
    let mut h = [0u8; HEADER_LEN];
    // Distinguish a clean EOF at a message boundary from a truncated frame.
    let mut got = 0;
    while got < HEADER_LEN {
        match r.read(&mut h[got..]) {
            Ok(0) => {
                if got == 0 && first {
                    return Err(FrameError::Eof);
                }
                return Err(FrameError::Io(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated frame header",
                )));
            }
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(FrameError::Io(e)),
        }
    }
    if h[0..2] != MAGIC {
        return Err(FrameError::Protocol("bad frame magic".into()));
    }
    if h[2] != crate::PROTOCOL_MAJOR {
        return Err(FrameError::Protocol(format!(
            "unsupported protocol major version {} (expected {})",
            h[2],
            crate::PROTOCOL_MAJOR
        )));
    }
    let kind = h[3];
    let flags = h[4];
    if kind != KIND_JSON && kind != KIND_BLOB {
        return Err(FrameError::Protocol(format!("unknown frame kind {}", kind)));
    }
    if flags & !FLAG_MORE != 0 || h[5] != 0 {
        return Err(FrameError::Protocol("reserved header bits set".into()));
    }
    Ok(Header {
        kind,
        flags,
        aux: u16::from_be_bytes([h[6], h[7]]),
        request_id: u32::from_be_bytes([h[8], h[9], h[10], h[11]]),
        len: u32::from_be_bytes([h[12], h[13], h[14], h[15]]),
    })
}

fn read_payload<R: Read>(r: &mut R, len: usize, out: &mut Vec<u8>) -> Result<(), FrameError> {
    let start = out.len();
    // Grow incrementally so that a lying length cannot force a huge allocation
    // before the bytes actually arrive.
    let mut remaining = len;
    while remaining > 0 {
        let step = remaining.min(64 * 1024);
        let at = out.len();
        out.resize(at + step, 0);
        r.read_exact(&mut out[at..at + step])?;
        remaining -= step;
    }
    debug_assert_eq!(out.len() - start, len);
    Ok(())
}

/// Read one complete message (JSON frame plus its blobs).
pub fn read_message<R: Read>(r: &mut R, limits: &FrameLimits) -> Result<Message, FrameError> {
    let h = read_header(r, true)?;
    if h.kind != KIND_JSON {
        return Err(FrameError::Protocol("message must start with a JSON frame".into()));
    }
    if h.flags != 0 {
        return Err(FrameError::Protocol("MORE flag on JSON frame".into()));
    }
    let len = h.len as usize;
    if len > limits.max_json {
        return Err(FrameError::TooLarge(format!(
            "JSON frame of {} bytes exceeds limit {}",
            len, limits.max_json
        )));
    }
    let nblobs = h.aux as usize;
    if nblobs > limits.max_blobs {
        return Err(FrameError::TooLarge(format!("{} blobs exceeds limit {}", nblobs, limits.max_blobs)));
    }
    let mut json = Vec::new();
    read_payload(r, len, &mut json)?;
    let mut blobs = Vec::with_capacity(nblobs);
    let mut total = 0usize;
    for _ in 0..nblobs {
        let mut blob = Vec::new();
        loop {
            let c = read_header(r, false)?;
            if c.kind != KIND_BLOB {
                return Err(FrameError::Protocol("expected blob chunk".into()));
            }
            if c.request_id != h.request_id {
                return Err(FrameError::Protocol("blob chunk request id mismatch".into()));
            }
            if c.aux != 0 {
                return Err(FrameError::Protocol("non-zero aux on blob chunk".into()));
            }
            let clen = c.len as usize;
            if clen > limits.max_chunk {
                return Err(FrameError::TooLarge(format!(
                    "blob chunk of {} bytes exceeds limit {}",
                    clen, limits.max_chunk
                )));
            }
            if blob.len() + clen > limits.max_blob {
                return Err(FrameError::TooLarge(format!(
                    "blob exceeds limit of {} bytes",
                    limits.max_blob
                )));
            }
            total += clen;
            if total > limits.max_total_blob {
                return Err(FrameError::TooLarge(format!(
                    "message blobs exceed limit of {} bytes",
                    limits.max_total_blob
                )));
            }
            read_payload(r, clen, &mut blob)?;
            if c.flags & FLAG_MORE == 0 {
                break;
            }
        }
        blobs.push(blob);
    }
    Ok(Message { request_id: h.request_id, json, blobs })
}

/// Write one complete message. The writer is flushed at the end.
pub fn write_message<W: Write>(w: &mut W, msg: &Message) -> io::Result<()> {
    write_message_chunked(w, msg, DEFAULT_CHUNK)
}

pub fn write_message_chunked<W: Write>(w: &mut W, msg: &Message, chunk: usize) -> io::Result<()> {
    let chunk = chunk.max(1);
    if msg.blobs.len() > u16::MAX as usize {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "too many blobs"));
    }
    if msg.json.len() > u32::MAX as usize {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "JSON too large"));
    }
    w.write_all(&encode_header(
        KIND_JSON,
        0,
        msg.blobs.len() as u16,
        msg.request_id,
        msg.json.len() as u32,
    ))?;
    w.write_all(&msg.json)?;
    for blob in &msg.blobs {
        if blob.is_empty() {
            w.write_all(&encode_header(KIND_BLOB, 0, 0, msg.request_id, 0))?;
            continue;
        }
        let mut chunks = blob.chunks(chunk).peekable();
        while let Some(c) = chunks.next() {
            let flags = if chunks.peek().is_some() { FLAG_MORE } else { 0 };
            w.write_all(&encode_header(KIND_BLOB, flags, 0, msg.request_id, c.len() as u32))?;
            w.write_all(c)?;
        }
    }
    w.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn msg() -> Message {
        Message {
            request_id: 7,
            json: br#"{"op":"ping"}"#.to_vec(),
            blobs: vec![vec![], vec![0, 1, 0, 2], (0..10_000u32).map(|i| (i % 251) as u8).collect()],
        }
    }

    #[test]
    fn round_trip_with_small_chunks() {
        let m = msg();
        let mut buf = Vec::new();
        write_message_chunked(&mut buf, &m, 3).unwrap();
        let got = read_message(&mut Cursor::new(&buf), &FrameLimits::default()).unwrap();
        assert_eq!(got, m);
    }

    #[test]
    fn clean_eof() {
        let r = read_message(&mut Cursor::new(Vec::<u8>::new()), &FrameLimits::default());
        assert!(matches!(r, Err(FrameError::Eof)));
    }

    #[test]
    fn truncated_is_io_error() {
        let mut buf = Vec::new();
        write_message(&mut buf, &msg()).unwrap();
        buf.truncate(buf.len() - 1);
        let r = read_message(&mut Cursor::new(&buf), &FrameLimits::default());
        assert!(matches!(r, Err(FrameError::Io(_))));
        let r = read_message(&mut Cursor::new(&buf[..5]), &FrameLimits::default());
        assert!(matches!(r, Err(FrameError::Io(_))));
    }

    #[test]
    fn rejects_bad_magic_version_kind() {
        let mut buf = Vec::new();
        write_message(&mut buf, &msg()).unwrap();
        let mut b = buf.clone();
        b[0] = b'X';
        assert!(matches!(read_message(&mut Cursor::new(&b), &FrameLimits::default()), Err(FrameError::Protocol(_))));
        let mut b = buf.clone();
        b[2] = 9;
        assert!(matches!(read_message(&mut Cursor::new(&b), &FrameLimits::default()), Err(FrameError::Protocol(_))));
        let mut b = buf.clone();
        b[3] = 2;
        assert!(matches!(read_message(&mut Cursor::new(&b), &FrameLimits::default()), Err(FrameError::Protocol(_))));
        let mut b = buf.clone();
        b[4] = 0x80;
        assert!(matches!(read_message(&mut Cursor::new(&b), &FrameLimits::default()), Err(FrameError::Protocol(_))));
    }

    #[test]
    fn rejects_oversized_without_allocating() {
        let mut h = encode_header(KIND_JSON, 0, 0, 1, u32::MAX).to_vec();
        h.extend_from_slice(b"{}");
        let r = read_message(&mut Cursor::new(&h), &FrameLimits::default());
        assert!(matches!(r, Err(FrameError::TooLarge(_))));

        let m = Message { request_id: 1, json: b"{}".to_vec(), blobs: vec![vec![1u8; 100]] };
        let mut buf = Vec::new();
        write_message(&mut buf, &m).unwrap();
        let lim = FrameLimits { max_blob: 99, ..FrameLimits::default() };
        assert!(matches!(read_message(&mut Cursor::new(&buf), &lim), Err(FrameError::TooLarge(_))));
        let lim = FrameLimits { max_blobs: 0, ..FrameLimits::default() };
        assert!(matches!(read_message(&mut Cursor::new(&buf), &lim), Err(FrameError::TooLarge(_))));
    }

    #[test]
    fn rejects_mismatched_request_id() {
        let mut buf = Vec::new();
        write_message(&mut buf, &Message { request_id: 1, json: b"{}".to_vec(), blobs: vec![vec![1]] }).unwrap();
        // blob chunk header request id at offset 16 + 2 + 8
        let off = HEADER_LEN + 2 + 8;
        buf[off + 3] = 2;
        assert!(matches!(read_message(&mut Cursor::new(&buf), &FrameLimits::default()), Err(FrameError::Protocol(_))));
    }

    const PING_VECTOR: &str =
        "4447010100000000000000010000000d7b226f70223a2270696e67227d";

    /// Golden test vector also published in protocol/test-vectors.
    #[test]
    fn test_vector_ping() {
        let m = Message { request_id: 1, json: br#"{"op":"ping"}"#.to_vec(), blobs: vec![] };
        let mut buf = Vec::new();
        write_message(&mut buf, &m).unwrap();
        let hex: String = buf.iter().map(|b| format!("{:02x}", b)).collect();
        assert_eq!(hex, PING_VECTOR);
    }
}
