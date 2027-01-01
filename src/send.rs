use crate::wire::{self, Answer, CHUNK, Entry, Hello, MAGIC, Offer};
use socket2::{Domain, Socket, Type};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug)]
pub enum Problem {
    /// Offline, dropped or busy. Trying again later is all it needs.
    Later(String),
    /// A person has to do something: a file is gone, or the disk is full.
    Stuck(String),
    Cancelled,
}

/// Always leaves from our own Tailscale address. When Tailscale is off that
/// address is gone, so nothing can go out over the ordinary network instead.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub from: IpAddr,
    pub to: SocketAddr,
}

fn later(e: io::Error) -> Problem {
    Problem::Later(e.to_string())
}

pub struct Parcel {
    pub entries: Vec<Entry>,
    sources: Vec<PathBuf>,
}

/// Lists everything to send. Folders are walked, so nothing needs zipping.
pub fn pack(paths: &[PathBuf]) -> Result<Parcel, Problem> {
    let mut parcel = Parcel { entries: vec![], sources: vec![] };
    let mut used = HashSet::new();
    for path in paths {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| Problem::Stuck(format!("Cannot send {}", path.display())))?;
        let name = crate::receive::free_name(name, |n| used.contains(&n.to_lowercase()));
        used.insert(name.to_lowercase());
        add(path, name, &mut parcel)?;
    }
    Ok(parcel)
}

fn add(path: &Path, name: String, parcel: &mut Parcel) -> Result<(), Problem> {
    let stuck = |e| unreadable(path, e);
    let about = fs::metadata(path).map_err(stuck)?;
    let dir = about.is_dir();
    parcel.entries.push(Entry { path: name.clone(), size: if dir { 0 } else { about.len() }, dir });
    parcel.sources.push(path.to_path_buf());
    if dir {
        let mut inside = fs::read_dir(path).map_err(stuck)?.collect::<Result<Vec<_>, _>>().map_err(stuck)?;
        inside.sort_by_key(|e| e.file_name());
        for entry in inside {
            // A link inside a folder can point back at the folder itself.
            if entry.file_type().map_err(stuck)?.is_symlink() {
                continue;
            }
            let child = entry.file_name();
            let child = child
                .to_str()
                .ok_or_else(|| Problem::Stuck(format!("Cannot send {}", entry.path().display())))?;
            add(&entry.path(), format!("{name}/{child}"), parcel)?;
        }
    }
    Ok(())
}

fn connect(line: Line) -> Result<TcpStream, Problem> {
    let socket = Socket::new(Domain::for_address(line.to), Type::STREAM, None).map_err(later)?;
    socket.bind(&SocketAddr::new(line.from, 0).into()).map_err(later)?;
    socket.connect_timeout(&line.to.into(), Duration::from_secs(8)).map_err(later)?;
    let mut stream: TcpStream = socket.into();
    // Long enough for the other side to hash a large half-finished file.
    stream.set_read_timeout(Some(Duration::from_secs(60))).map_err(later)?;
    stream.set_write_timeout(Some(Duration::from_secs(30))).map_err(later)?;
    stream.set_nodelay(true).map_err(later)?;
    stream.write_all(MAGIC).map_err(later)?;
    Ok(stream)
}

/// Asks who is there. Returns the person's name, and whether that laptop is
/// paired with us.
pub fn ping(line: Line) -> Result<(String, bool), Problem> {
    let mut stream = connect(line)?;
    wire::put(&mut stream, &Hello::Ping).map_err(later)?;
    match wire::get_up_to(&mut stream, wire::SHORT).map_err(later)? {
        Answer::Pong { name, paired } => Ok((wire::clean_name(&name), paired)),
        other => Err(Problem::Later(format!("unexpected answer: {other:?}"))),
    }
}

pub fn pair(line: Line, name: &str) -> Result<Answer, Problem> {
    let mut stream = connect(line)?;
    wire::put(&mut stream, &Hello::Pair { name: name.into() }).map_err(later)?;
    wire::get_up_to(&mut stream, wire::SHORT).map_err(later)
}

pub fn opened(line: Line, id: &str) -> Result<(), Problem> {
    let mut stream = connect(line)?;
    wire::put(&mut stream, &Hello::Opened { id: id.into() }).map_err(later)?;
    wire::get::<Answer>(&mut stream).map_err(later).map(|_| ())
}

/// Sends a parcel, carrying on where an earlier try stopped. Returns only once
/// the other laptop has everything saved. `progress` returns false to cancel.
pub fn send(
    line: Line,
    id: &str,
    from: &str,
    paths: &[PathBuf],
    mut progress: impl FnMut(u64, u64) -> bool,
) -> Result<(), Problem> {
    let parcel = pack(paths)?;
    let offer = Offer { id: id.into(), from: from.into(), entries: parcel.entries.clone() };
    let total = offer.total();
    let mut stream = connect(line)?;
    wire::put(&mut stream, &Hello::Offer(offer)).map_err(later)?;
    let (have, hash) = match wire::get(&mut stream).map_err(later)? {
        Answer::Ready { have, hash } => (have, hash),
        Answer::Saved => return Ok(()),
        Answer::Refused { reason } => return Err(Problem::Stuck(reason)),
        other => return Err(Problem::Later(format!("{other:?}"))),
    };
    // Carry on only if what they have is exactly what we would have sent.
    let start = if have > 0 && have <= total && prefix_hash(&parcel, have)? == hash { have } else { 0 };
    stream.write_all(&start.to_le_bytes()).map_err(later)?;

    let mut skip = start;
    let mut done = start;
    let mut buffer = vec![0; CHUNK];
    if !progress(done, total) {
        return Err(Problem::Cancelled);
    }
    for (entry, source) in parcel.entries.iter().zip(&parcel.sources) {
        if entry.dir || skip >= entry.size {
            skip -= entry.size.min(skip);
            continue;
        }
        let mut file = open(source)?;
        file.seek(SeekFrom::Start(skip)).map_err(|e| unreadable(source, e))?;
        let mut left = entry.size - skip;
        skip = 0;
        while left > 0 {
            let want = left.min(CHUNK as u64) as usize;
            let got = file.read(&mut buffer[..want]).map_err(|e| unreadable(source, e))?;
            if got == 0 {
                // It shrank since we listed it. The next try lists it again.
                return Err(Problem::Later(format!("{} changed while sending", source.display())));
            }
            stream.write_all(&buffer[..got]).map_err(later)?;
            left -= got as u64;
            done += got as u64;
            if !progress(done, total) {
                return Err(Problem::Cancelled);
            }
        }
    }
    match wire::get(&mut stream).map_err(later)? {
        Answer::Saved => Ok(()),
        Answer::Refused { reason } => Err(Problem::Stuck(reason)),
        other => Err(Problem::Later(format!("{other:?}"))),
    }
}

fn unreadable(path: &Path, e: io::Error) -> Problem {
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
    Problem::Stuck(match (e.kind(), e.raw_os_error()) {
        (io::ErrorKind::NotFound, _) => "It was moved or deleted".into(),
        (_, Some(32 | 33)) => format!("Another program is using {name}"),
        (io::ErrorKind::PermissionDenied, _) => format!("Windows does not allow reading {name}"),
        _ => format!("Cannot read {name}: {e}"),
    })
}

fn open(path: &Path) -> Result<File, Problem> {
    File::open(path).map_err(|e| unreadable(path, e))
}

fn prefix_hash(parcel: &Parcel, mut length: u64) -> Result<String, Problem> {
    let mut hasher = blake3::Hasher::new();
    for (entry, source) in parcel.entries.iter().zip(&parcel.sources) {
        if length == 0 {
            break;
        }
        if entry.dir || entry.size == 0 {
            continue;
        }
        let part = entry.size.min(length);
        io::copy(&mut open(source)?.take(part), &mut hasher).map_err(|e| unreadable(source, e))?;
        length -= part;
    }
    Ok(hasher.finalize().to_hex().to_string())
}
