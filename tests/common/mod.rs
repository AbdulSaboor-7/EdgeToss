#![allow(dead_code)]
//! Laptops on a pretend network: each has its own address on this computer.
use edgetoss::outbox::{Item, Outbox};
use edgetoss::pairing::{Paired, Pairing};
use edgetoss::receive::{Event, Inbox};
use edgetoss::tailnet::{Device, Directory, Found, Tailnet};
use std::net::{IpAddr, SocketAddr, TcpListener};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const NOW: Duration = Duration::ZERO;

pub fn ip(n: u8) -> IpAddr {
    IpAddr::from([127, 0, 0, n])
}

/// Laptop `n` has the ID `n<n>` and the Tailscale name `laptop-<n>`.
pub fn device(n: u8) -> Device {
    Device { id: format!("n{n}"), ip: ip(n), machine: format!("laptop-{n}"), online: true }
}

pub fn temp(name: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("edgetoss-{}-{n}-{name}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    root
}

pub fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

pub fn until(what: &str, mut test: impl FnMut() -> bool) {
    let clock = Instant::now();
    while !test() {
        assert!(clock.elapsed() < Duration::from_secs(20), "never happened: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub struct Laptop {
    pub n: u8,
    pub name: String,
    pub root: PathBuf,
    pub port: u16,
    pub pairing: Arc<Pairing>,
    pub inbox: Arc<Inbox>,
    pub outbox: Arc<Outbox>,
    pub events: Arc<Mutex<Vec<Event>>>,
}

impl Laptop {
    /// Knows laptops 2 to 5 (or the others given), and is paired with `with`.
    pub fn new(n: u8, name: &str, port: u16, with: Option<u8>) -> Laptop {
        Laptop::knowing(n, name, port, with, move || (2..6).filter(|o| *o != n).map(device).collect())
    }

    pub fn knowing(n: u8, name: &str, port: u16, with: Option<u8>, others: impl Fn() -> Vec<Device> + Send + Sync + 'static) -> Laptop {
        let root = temp(name);
        let directory = Arc::new(Directory::new(move || Some(Tailnet { me: ip(n), others: others() })));
        directory.get(NOW);
        let paired = with.map(|w| Paired { id: format!("n{w}"), name: format!("Person {w}"), machine: format!("laptop-{w}") });
        let pairing = Arc::new(Pairing::new(directory, name.into(), port, paired, Box::new(|_| {})));
        let events = Arc::new(Mutex::new(vec![]));
        let log = events.clone();
        let inbox = Arc::new(Inbox::new(
            name.into(), root.join("in"), root.join("received.json"), pairing.clone(), |_| None,
            Box::new(move |e| log.lock().unwrap().push(e)),
        ));
        let ways = pairing.clone();
        let outbox = Outbox::start(
            name.into(), root.join("outbox.json"), Duration::from_millis(50), Box::new(move |id| ways.recent_line(id)), Box::new(|| {}),
        );
        Laptop { n, name: name.into(), root, port, pairing, inbox, outbox, events }
    }

    pub fn listen(&self) {
        let listener = TcpListener::bind(SocketAddr::new(ip(self.n), self.port)).unwrap();
        let inbox = self.inbox.clone();
        std::thread::spawn(move || inbox.listen(listener));
    }

    /// Laptop `n` as seen in the list to choose from.
    pub fn found(&self, n: u8, name: &str) -> Found {
        Found { device: device(n), name: name.into() }
    }

    /// One round of what the app does in the background.
    pub fn tick(&self) {
        let there = self.pairing.check(NOW) == edgetoss::pairing::Link::On;
        self.outbox.online(self.pairing.paired().filter(|_| there).map(|p| p.id));
    }

    pub fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.root.join("out").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// Adds it the way the app does: for whoever we are paired with.
    pub fn drop_file(&self, name: &str) {
        let to = self.pairing.paired();
        let (id, who) = to.map(|p| (p.id, p.name)).unwrap_or_default();
        self.outbox.add(vec![self.file(name, name.as_bytes())], false, &id, &who);
    }

    pub fn item(&self, title: &str) -> Item {
        self.outbox.items().into_iter().find(|i| i.title == title).unwrap()
    }

    pub fn has(&self, from: &str, name: &str) -> bool {
        self.root.join("in").join(format!("From {from}")).join(name).exists()
    }

    /// Nothing at all was received, not even half a file.
    pub fn untouched(&self) -> bool {
        !self.root.join("in").exists() && self.inbox.arrivals().is_empty()
    }
}

impl Drop for Laptop {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
