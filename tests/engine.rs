use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use edgetoss::receive::{Event, Gate, Inbox, Who};
use edgetoss::send::{self, Line, Problem};
use edgetoss::tailnet::Device;
use edgetoss::wire::{self, Answer, Entry, Hello, Offer};

/// Lets everyone in: who may send is tested in pairing.rs.
struct Open;

impl Gate for Open {
    fn likely(&self, _: IpAddr) -> bool {
        true
    }
    fn who(&self, _: IpAddr) -> Who {
        Who::Paired("n1".into())
    }
    fn pair(&self, _: Device, _: String) -> Answer {
        Answer::Asked
    }
}

fn line(to: SocketAddr) -> Line {
    Line { from: [127, 0, 0, 1].into(), to }
}

struct Side {
    root: PathBuf,
    at: SocketAddr,
    events: Arc<Mutex<Vec<Event>>>,
}

fn side(free: fn(&Path) -> Option<u64>) -> Side {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("edgetoss-test-{}-{n}", std::process::id()));
    fs::create_dir_all(root.join("out")).unwrap();
    let events = Arc::new(Mutex::new(vec![]));
    let log = events.clone();
    let inbox = Inbox::new(
        "Brother".into(),
        root.join("in"),
        root.join("history.json"),
        Arc::new(Open),
        free,
        Box::new(move |e| log.lock().unwrap().push(e)),
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    std::thread::spawn(move || Arc::new(inbox).listen(listener));
    Side { root, at, events }
}

impl Side {
    fn file(&self, name: &str, size: usize) -> PathBuf {
        let path = self.root.join("out").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut x = size as u32 | 1;
        let bytes: Vec<u8> = (0..size)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        fs::write(&path, bytes).unwrap();
        path
    }
    fn got(&self, name: &str) -> PathBuf {
        self.root.join("in").join("From Sam").join(name)
    }
    fn send(&self, to: SocketAddr, id: &str, paths: &[PathBuf]) -> Result<(), Problem> {
        send::send(line(to), id, "Sam", paths, |_, _| true)
    }
    fn arrived(&self) -> usize {
        self.events.lock().unwrap().iter().filter(|e| matches!(e, Event::Arrived(_))).count()
    }
}

impl Drop for Side {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Passes `up` bytes to the receiver, then cuts the line. With `mute`, passes
/// everything but loses every answer after the first.
fn bad_line(to: SocketAddr, up: usize, mute: bool) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let (mut a, _) = listener.accept().unwrap();
        let mut b = TcpStream::connect(to).unwrap();
        let (mut a2, mut b2) = (a.try_clone().unwrap(), b.try_clone().unwrap());
        std::thread::spawn(move || {
            let mut buffer = [0; 4096];
            let mut first = true;
            while let Ok(n @ 1..) = b2.read(&mut buffer) {
                if mute && !first {
                    let _ = a2.shutdown(std::net::Shutdown::Both);
                    return;
                }
                first = false;
                if a2.write_all(&buffer[..n]).is_err() {
                    return;
                }
            }
        });
        let mut left = up;
        let mut buffer = [0; 4096];
        while left > 0 {
            let want = left.min(4096);
            match a.read(&mut buffer[..want]) {
                Ok(n @ 1..) => {
                    b.write_all(&buffer[..n]).unwrap();
                    left -= n;
                }
                _ => return,
            }
        }
        let _ = a.shutdown(std::net::Shutdown::Both);
        let _ = b.shutdown(std::net::Shutdown::Both);
    });
    at
}

const ID: &str = "00112233aabbccdd";

#[test]
fn folders_arrive_as_folders() {
    let s = side(|_| None);
    s.file("Designs/تصویر one.png", 300_000);
    s.file("Designs/deep/er/b.bin", 1_000_001);
    s.file("Designs/empty.txt", 0);
    fs::create_dir_all(s.root.join("out/Designs/nothing here")).unwrap();
    let single = s.file("note.txt", 12);
    s.send(s.at, ID, &[s.root.join("out/Designs"), single]).unwrap();
    for name in ["Designs/تصویر one.png", "Designs/deep/er/b.bin", "Designs/empty.txt", "note.txt"] {
        assert_eq!(fs::read(s.root.join("out").join(name)).unwrap(), fs::read(s.got(name)).unwrap(), "{name}");
    }
    assert!(s.got("Designs/nothing here").is_dir());
    assert!(!s.got(".arriving").exists());
}

#[test]
fn a_dropped_line_carries_on() {
    let s = side(|_| None);
    let files = [s.file("a.bin", 3_000_000), s.file("b.bin", 9_000_000)];
    assert!(matches!(s.send(bad_line(s.at, 7_000_000, false), ID, &files), Err(Problem::Later(_))));
    std::thread::sleep(std::time::Duration::from_millis(300));
    let mut first = None;
    send::send(line(s.at), ID, "Sam", &files, |done, _| {
        first.get_or_insert(done);
        true
    })
    .unwrap();
    assert!(first.unwrap() > 3_000_000, "started again from {first:?}");
    assert_eq!(fs::read(&files[1]).unwrap(), fs::read(s.got("b.bin")).unwrap());
}

#[test]
fn a_damaged_or_changed_half_is_not_trusted() {
    for damage_source in [false, true] {
        let s = side(|_| None);
        let file = s.file("big.bin", 8_000_000);
        let _ = s.send(bad_line(s.at, 5_000_000, false), ID, std::slice::from_ref(&file));
        std::thread::sleep(std::time::Duration::from_millis(300));
        let half = s.got(&format!(".arriving/{ID}/big.bin"));
        // What a power cut leaves: the right length, but zeros inside.
        let target = if damage_source { &file } else { &half };
        let mut bytes = fs::read(target).unwrap();
        bytes[1_000_000..1_100_000].fill(0);
        fs::write(target, bytes).unwrap();
        s.send(s.at, ID, std::slice::from_ref(&file)).unwrap();
        assert_eq!(fs::read(&file).unwrap(), fs::read(s.got("big.bin")).unwrap());
    }
}

#[test]
fn a_lost_answer_does_not_make_a_second_copy() {
    let s = side(|_| None);
    let file = s.file("once.bin", 500_000);
    assert!(s.send(bad_line(s.at, usize::MAX, true), ID, std::slice::from_ref(&file)).is_err());
    s.send(s.at, ID, &[file]).unwrap();
    assert_eq!(s.arrived(), 1);
    assert!(!s.got("once (2).bin").exists());
}

#[test]
fn same_names_are_kept_apart() {
    let s = side(|_| None);
    let (a, b) = (s.file("x/photo.jpg", 10), s.file("y/photo.jpg", 20));
    s.send(s.at, ID, &[a.clone(), b]).unwrap();
    s.send(s.at, "99887766aabbccdd", &[a]).unwrap();
    let sizes: Vec<u64> = ["photo.jpg", "photo (2).jpg", "photo (3).jpg"]
        .iter()
        .map(|n| fs::metadata(s.got(n)).unwrap().len())
        .collect();
    assert_eq!(sizes, [10, 20, 10]);
}

#[test]
fn problems_a_person_must_fix_are_told_apart() {
    let full = side(|_| Some(1000));
    let file = full.file("a.bin", 5000);
    assert!(matches!(full.send(full.at, ID, &[file]), Err(Problem::Stuck(r)) if r.contains("disk is full")));
    assert!(matches!(full.send(full.at, ID, &[full.root.join("gone")]), Err(Problem::Stuck(_))));
    let nobody = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let file = full.file("a.bin", 5000);
    assert!(matches!(full.send(nobody, ID, &[file]), Err(Problem::Later(_))));
}

#[test]
fn names_cannot_escape_the_folder() {
    let s = side(|_| None);
    for path in ["../evil", "a/../../evil", "C:/evil", "a\\..\\evil", "/evil", "nul.txt", "COM1", "a.", "a:b", ""] {
        let mut stream = TcpStream::connect(s.at).unwrap();
        stream.write_all(wire::MAGIC).unwrap();
        let entries = vec![Entry { path: path.into(), size: 1, dir: false }];
        wire::put(&mut stream, &Hello::Offer(Offer { id: ID.into(), from: "x".into(), entries })).unwrap();
        assert!(matches!(wire::get(&mut stream).unwrap(), Answer::Refused { .. }), "{path}");
    }
}

#[test]
fn says_who_is_there_and_measures_speed() {
    let s = side(|_| None);
    assert_eq!(send::ping(line(s.at)).unwrap(), ("Brother".into(), true));
    send::opened(line(s.at), ID).unwrap();
    assert!(s.events.lock().unwrap().iter().any(|e| matches!(e, Event::Opened { id, .. } if id == ID)));
    let file = s.file("large.bin", 400_000_000);
    let clock = std::time::Instant::now();
    s.send(s.at, ID, &[file]).unwrap();
    println!("400 MB in {:?}", clock.elapsed());
}

#[test]
fn only_old_unfinished_transfers_are_swept() {
    use edgetoss::receive::sweep;
    use std::time::Duration;
    let s = side(|_| None);
    let file = s.file("big.bin", 3_000_000);
    s.send(s.at, "99887766aabbccdd", &[s.file("done.bin", 10)]).unwrap();
    let _ = s.send(bad_line(s.at, 1_500_000, false), ID, &[file]);
    std::thread::sleep(Duration::from_millis(300));
    fs::create_dir_all(s.got(".arriving/my own folder")).unwrap();
    sweep(&s.root.join("in"), Duration::from_secs(60));
    assert!(s.got(&format!(".arriving/{ID}/big.bin")).exists(), "still fresh");
    sweep(&s.root.join("in"), Duration::from_millis(100));
    assert!(!s.got(&format!(".arriving/{ID}")).exists());
    assert!(s.got("done.bin").exists() && s.got(".arriving/my own folder").exists());
}
