//! What two laptops say to each other. Every message is a length and JSON;
//! file contents follow as plain bytes, all files back to back.
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::{self, Read, Write};

pub const MAGIC: &[u8; 6] = b"TOSS1\n";
const MAX_MESSAGE: usize = 32 << 20;
pub const CHUNK: usize = 256 << 10;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Entry {
    /// Relative, with forward slashes.
    pub path: String,
    pub size: u64,
    pub dir: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Offer {
    pub id: String,
    pub from: String,
    pub entries: Vec<Entry>,
}

impl Offer {
    pub fn total(&self) -> u64 {
        self.entries.iter().fold(0, |sum, e| sum.saturating_add(e.size))
    }
}

#[derive(Serialize, Deserialize, Debug)]
pub enum Hello {
    Ping,
    Offer(Offer),
    /// The receiver opened the files: the sender's second tick.
    Opened { id: String },
}

#[derive(Serialize, Deserialize, Debug)]
pub enum Answer {
    Pong { name: String },
    /// `have` bytes are already here, and this is their hash.
    Ready { have: u64, hash: String },
    /// Everything is on disk under its final name.
    Saved,
    /// The same transfer is still running on an older connection.
    Busy,
    Refused { reason: String },
}

pub fn put<T: Serialize>(to: &mut impl Write, message: &T) -> io::Result<()> {
    let body = serde_json::to_vec(message)?;
    if body.len() > MAX_MESSAGE {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "message too large"));
    }
    let mut out = Vec::with_capacity(body.len() + 4);
    out.extend((body.len() as u32).to_le_bytes());
    out.extend(body);
    to.write_all(&out)?;
    to.flush()
}

pub fn get<T: DeserializeOwned>(from: &mut impl Read) -> io::Result<T> {
    let mut length = [0; 4];
    from.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if length > MAX_MESSAGE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "message too large"));
    }
    let mut body = Vec::new();
    from.take(length as u64).read_to_end(&mut body)?;
    if body.len() != length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(serde_json::from_slice(&body)?)
}
