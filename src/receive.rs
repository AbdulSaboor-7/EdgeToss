use crate::risk;
use crate::tailnet::Device;
use crate::wire::{self, Answer, CHUNK, Entry, Hello, MAGIC, MAX_MESSAGE, Offer};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug)]
pub enum Event {
    Arriving { id: String, from: String, title: String, done: u64, total: u64 },
    /// The connection dropped. The sender will carry on by itself.
    Paused { id: String },
    Arrived(Arrival),
    /// The other side opened what we sent.
    Opened { id: String, by: String },
    /// Our laptop is there.
    Seen,
    /// Another laptop asked to pair.
    Asked,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Arrival {
    pub id: String,
    pub from: String,
    /// The Tailscale ID of the laptop that sent it.
    #[serde(default)]
    pub from_id: String,
    pub paths: Vec<PathBuf>,
    #[serde(default)]
    pub at: u64,
    #[serde(default)]
    pub opened: bool,
}

pub fn now() -> u64 {
    std::time::SystemTime::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs())
}

pub struct Inbox {
    pub name: String,
    /// Where files land, in one folder per person.
    pub folder: PathBuf,
    /// Remembers what has arrived, so a lost "saved" never makes a second copy.
    pub history: PathBuf,
    gate: Arc<dyn Gate>,
    /// Replaced in tests, to act like a disk that cannot store marks.
    pub mark: fn(&Path) -> io::Result<()>,
    pub free_space: fn(&Path) -> Option<u64>,
    pub events: Box<dyn Fn(Event) + Send + Sync>,
    arrivals: Mutex<Vec<Arrival>>,
    active: Mutex<HashSet<String>>,
    /// Open connections from laptops we are not paired with.
    strangers: AtomicUsize,
}

/// More than this at once is not someone asking to pair.
const STRANGERS: usize = 24;

#[derive(Debug, PartialEq)]
pub enum Who {
    /// The laptop we are paired with, and its Tailscale ID.
    Paired(String),
    Stranger(Device),
    /// Tailscale does not know this address, or cannot tell right now.
    Nobody,
}

/// Decides who may do what.
pub trait Gate: Send + Sync {
    /// A quick guess from memory. Never enough to let a file in.
    fn likely(&self, ip: IpAddr) -> bool;
    fn who(&self, ip: IpAddr) -> Who;
    fn pair(&self, device: Device, name: String) -> Answer;
}

impl Inbox {
    pub fn new(
        name: String,
        folder: PathBuf,
        history: PathBuf,
        gate: Arc<dyn Gate>,
        free_space: fn(&Path) -> Option<u64>,
        events: Box<dyn Fn(Event) + Send + Sync>,
    ) -> Self {
        let arrivals = fs::read(&history).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Inbox { name, folder, history, gate, mark: risk::mark, free_space, events, arrivals: Mutex::new(arrivals), active: Mutex::default(), strangers: AtomicUsize::new(0) }
    }

    pub fn arrivals(&self) -> Vec<Arrival> {
        self.arrivals.lock().unwrap().clone()
    }

    pub fn open(&self, id: &str) {
        let mut arrivals = self.arrivals.lock().unwrap();
        if let Some(arrival) = arrivals.iter_mut().find(|a| a.id == id) {
            arrival.opened = true;
        }
        let _ = save(&self.history, &*arrivals);
    }

    /// Returns when the address is gone, which happens when Tailscale restarts.
    pub fn listen(self: Arc<Self>, listener: TcpListener) {
        let mut failures = 0;
        for stream in listener.incoming() {
            let Ok(stream) = stream else {
                failures += 1;
                if failures > 20 {
                    return;
                }
                std::thread::sleep(Duration::from_millis(200));
                continue;
            };
            failures = 0;
            let Ok(ip) = stream.peer_addr().map(|a| a.ip()) else { continue };
            // Our own laptop is never turned away because of others.
            let likely = self.gate.likely(ip);
            if !likely && self.strangers.fetch_add(1, Ordering::SeqCst) >= STRANGERS {
                self.strangers.fetch_sub(1, Ordering::SeqCst);
                continue;
            }
            let inbox = self.clone();
            std::thread::spawn(move || {
                let _ = inbox.serve(stream, ip, likely);
                if !likely {
                    inbox.strangers.fetch_sub(1, Ordering::SeqCst);
                }
            });
        }
    }

    fn serve(&self, mut stream: TcpStream, ip: IpAddr, likely: bool) -> io::Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(if likely { 60 } else { 10 })))?;
        stream.set_write_timeout(Some(Duration::from_secs(30)))?;
        stream.set_nodelay(true)?;
        let mut magic = [0; 6];
        stream.read_exact(&mut magic)?;
        if &magic != MAGIC {
            return Ok(());
        }
        // A stranger has nothing long to say.
        let hello = wire::get_up_to(&mut stream, if likely { MAX_MESSAGE } else { wire::SHORT })?;
        if likely {
            (self.events)(Event::Seen);
        }
        if let Hello::Ping = hello {
            return wire::put(&mut stream, &Answer::Pong { name: self.name.clone(), paired: likely });
        }
        // Everything else needs to know for certain who this is.
        match (hello, self.gate.who(ip)) {
            (Hello::Offer(offer), Who::Paired(id)) => {
                stream.set_read_timeout(Some(Duration::from_secs(60)))?;
                self.take(stream, offer, &id)
            }
            (Hello::Opened { id }, Who::Paired(by)) => {
                (self.events)(Event::Opened { id, by });
                wire::put(&mut stream, &Answer::Saved)
            }
            (Hello::Pair { .. }, Who::Paired(_)) => wire::put(&mut stream, &Answer::Paired),
            (Hello::Pair { name }, Who::Stranger(device)) => {
                let answer = self.gate.pair(device, name);
                (self.events)(Event::Asked);
                wire::put(&mut stream, &answer)
            }
            _ => wire::put(&mut stream, &Answer::NotPaired),
        }
    }

    fn take(&self, mut stream: TcpStream, offer: Offer, from_id: &str) -> io::Result<()> {
        if let Some(reason) = wrong(&offer) {
            return wire::put(&mut stream, &Answer::Refused { reason });
        }
        if !self.active.lock().unwrap().insert(offer.id.clone()) {
            return wire::put(&mut stream, &Answer::Busy);
        }
        let result = self.take_one(&mut stream, &offer, from_id);
        self.active.lock().unwrap().remove(&offer.id);
        if result.is_err() {
            (self.events)(Event::Paused { id: offer.id });
        }
        result
    }

    fn take_one(&self, stream: &mut TcpStream, offer: &Offer, from_id: &str) -> io::Result<()> {
        if self.arrivals.lock().unwrap().iter().any(|a| a.id == offer.id) {
            return wire::put(stream, &Answer::Saved);
        }
        let home = self.folder.join(format!("From {}", tidy(&offer.from)));
        let staging = home.join(".arriving").join(&offer.id);
        fs::create_dir_all(&staging)?;
        let (have, hash) = already_here(&staging, &offer.entries)?;
        let total = offer.total();
        if (self.free_space)(&home).is_some_and(|free| free < (total - have).saturating_add(200 << 20)) {
            let reason = format!("{}'s disk is full", self.name);
            return wire::put(stream, &Answer::Refused { reason });
        }
        wire::put(stream, &Answer::Ready { have, hash })?;
        let mut start = [0; 8];
        stream.read_exact(&mut start)?;
        let start = u64::from_le_bytes(start);
        if start != 0 && start != have {
            return Err(io::ErrorKind::InvalidData.into());
        }

        // From here silence means the connection is gone.
        stream.set_read_timeout(Some(Duration::from_secs(20)))?;
        let title = title(&offer.entries);
        let report = |done| {
            (self.events)(Event::Arriving {
                id: offer.id.clone(),
                from: offer.from.clone(),
                title: title.clone(),
                done,
                total,
            })
        };
        let mut skip = start;
        let mut done = start;
        let mut buffer = vec![0; CHUNK];
        report(done);
        for entry in &offer.entries {
            let path = staging.join(&entry.path);
            if entry.dir {
                fs::create_dir_all(&path)?;
                continue;
            }
            if entry.size > 0 && skip >= entry.size {
                skip -= entry.size;
                continue;
            }
            let mut file = OpenOptions::new().create(true).write(true).truncate(skip == 0).open(&path)?;
            io::Seek::seek(&mut file, io::SeekFrom::Start(skip))?;
            let mut left = entry.size - skip;
            skip = 0;
            while left > 0 {
                let want = left.min(CHUNK as u64) as usize;
                let got = stream.read(&mut buffer[..want])?;
                if got == 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                file.write_all(&buffer[..got])?;
                left -= got as u64;
                done += got as u64;
                report(done);
            }
            file.sync_all()?;
        }
        for entry in offer.entries.iter().filter(|e| !e.dir) {
            let path = staging.join(&entry.path);
            if risk::needs_mark(&path) {
                // Some disks cannot store it. The file still has to arrive.
                let _ = (self.mark)(&path);
            }
        }

        let arrival = Arrival { id: offer.id.clone(), from: offer.from.clone(), from_id: from_id.into(), paths: settle(&staging, &home, &offer.entries)?, at: now(), opened: false };
        self.remember(arrival.clone())?;
        (self.events)(Event::Arrived(arrival));
        // The files are safe even if this answer is lost: the next try gets it.
        let _ = wire::put(stream, &Answer::Saved);
        Ok(())
    }

    fn remember(&self, arrival: Arrival) -> io::Result<()> {
        let mut arrivals = self.arrivals.lock().unwrap();
        arrivals.push(arrival);
        let extra = arrivals.len().saturating_sub(500);
        arrivals.drain(..extra);
        save(&self.history, &*arrivals)
    }
}

/// Removes what is left of transfers nobody has continued for a week, such as
/// cancelled ones. Only ever looks at unfinished files.
pub fn sweep(folder: &Path, age: Duration) {
    fn newest(path: &Path) -> Option<std::time::SystemTime> {
        let about = fs::symlink_metadata(path).ok()?;
        let inside = if about.is_dir() { fs::read_dir(path).ok()?.flatten().filter_map(|e| newest(&e.path())).max() } else { None };
        about.modified().ok().max(inside)
    }
    let people = fs::read_dir(folder).into_iter().flatten().flatten();
    for person in people.filter(|p| p.file_name().to_string_lossy().starts_with("From ")) {
        let arriving = person.path().join(".arriving");
        for half in fs::read_dir(&arriving).into_iter().flatten().flatten() {
            let ours = half.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_hexdigit());
            let old = newest(&half.path()).and_then(|t| t.elapsed().ok()).is_some_and(|t| t > age);
            if ours && old {
                let _ = fs::remove_dir_all(half.path());
            }
        }
        let _ = fs::remove_dir(&arriving);
    }
}

/// Replaces a file in one step, so a power cut never leaves half of it.
pub fn save<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let fresh = path.with_extension("new");
    let mut file = File::create(&fresh)?;
    file.write_all(&serde_json::to_vec_pretty(value)?)?;
    file.sync_all()?;
    drop(file);
    fs::rename(fresh, path)
}

fn already_here(staging: &Path, entries: &[Entry]) -> io::Result<(u64, String)> {
    let mut hasher = blake3::Hasher::new();
    let mut have = 0;
    for entry in entries.iter().filter(|e| !e.dir && e.size > 0) {
        let Ok(file) = File::open(staging.join(&entry.path)) else { break };
        let part = io::copy(&mut file.take(entry.size), &mut hasher)?;
        have += part;
        if part < entry.size {
            break;
        }
    }
    Ok((have, hasher.finalize().to_hex().to_string()))
}

fn settle(staging: &Path, home: &Path, entries: &[Entry]) -> io::Result<Vec<PathBuf>> {
    let mut paths = vec![];
    for entry in entries.iter().filter(|e| !e.path.contains('/')) {
        let target = home.join(free_name(&entry.path, |n| home.join(n).exists()));
        fs::rename(staging.join(&entry.path), &target)?;
        paths.push(target);
    }
    let _ = fs::remove_dir(staging);
    let _ = fs::remove_dir(home.join(".arriving"));
    Ok(paths)
}

/// "photo.jpg", then "photo (2).jpg": an older file is never replaced.
pub fn free_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.into();
    }
    let (stem, end) = match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    };
    (2..).map(|n| format!("{stem} ({n}){end}")).find(|n| !taken(n)).unwrap()
}

pub fn title(entries: &[Entry]) -> String {
    let mut top = entries.iter().filter(|e| !e.path.contains('/'));
    let first = top.next().map(|e| e.path.clone()).unwrap_or_default();
    match top.count() {
        0 => first,
        more => format!("{first} and {more} more"),
    }
}

fn tidy(name: &str) -> String {
    let name: String = name.chars().filter(|c| c.is_alphanumeric() || " -_".contains(*c)).take(40).collect();
    let name = name.trim();
    if name.is_empty() { "someone".into() } else { name.into() }
}

fn wrong(offer: &Offer) -> Option<String> {
    let id_ok = (8..=64).contains(&offer.id.len()) && offer.id.bytes().all(|b| b.is_ascii_hexdigit());
    if !id_ok || offer.entries.is_empty() {
        return Some("Nothing to receive".into());
    }
    let mut seen = HashSet::new();
    for entry in &offer.entries {
        if !entry.path.split('/').all(safe) || !seen.insert(entry.path.to_lowercase()) {
            return Some(format!("Windows cannot save the name {}", entry.path));
        }
    }
    None
}

/// A name that stays inside its folder and that Windows can store.
fn safe(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.chars().count() == 4
            && stem.chars().last().is_some_and(|c| c.is_ascii_digit() || "¹²³".contains(c)));
    !part.is_empty()
        && !device
        && !part.ends_with(['.', ' '])
        && !part.chars().any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
}
