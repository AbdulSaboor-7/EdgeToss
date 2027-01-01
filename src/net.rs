//! Keeps the line to our laptop: listens, pairs, and notices it come back.
use crate::WM_NEWS;
use crate::setup::Config;
use edgetoss::outbox::Outbox;
use edgetoss::pairing::{Link, Pairing};
use edgetoss::receive::{Event, Inbox, sweep};
use edgetoss::tailnet::{Directory, Found};
use edgetoss::{shell, tailnet};
use std::collections::HashMap;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub struct Coming {
    pub from: String,
    pub title: String,
    pub done: u64,
    pub total: u64,
}

pub struct Shared {
    window: isize,
    pub pending: AtomicBool,
    pub link: Mutex<Link>,
    /// Laptops to choose from.
    pub found: Mutex<Vec<Found>>,
    /// The list to choose from is on screen.
    pub choosing: AtomicBool,
    pub coming: Mutex<HashMap<String, Coming>>,
    /// Arrived, but not shown yet.
    pub fresh: Mutex<Vec<String>>,
    wake: Mutex<Sender<()>>,
    pairing: OnceLock<Arc<Pairing>>,
    outbox: OnceLock<Arc<Outbox>>,
    inbox: OnceLock<Arc<Inbox>>,
}

impl Shared {
    pub fn pairing(&self) -> &Arc<Pairing> {
        self.pairing.get().unwrap()
    }

    pub fn outbox(&self) -> &Outbox {
        self.outbox.get().unwrap()
    }

    pub fn inbox(&self) -> &Inbox {
        self.inbox.get().unwrap()
    }

    /// Looks at the connection now instead of at the next round.
    pub fn hurry(&self) {
        let _ = self.wake.lock().unwrap().send(());
    }

    /// Tells the window to look again. Many changes become one message.
    fn changed(&self) {
        if !self.pending.swap(true, Ordering::SeqCst) {
            let window = HWND(self.window as _);
            if unsafe { PostMessageW(Some(window), WM_NEWS, WPARAM(0), LPARAM(0)) }.is_err() {
                self.pending.store(false, Ordering::SeqCst);
            }
        }
    }

    fn event(&self, event: Event) {
        match event {
            Event::Arriving { id, from, title, done, total } => {
                let mut coming = self.coming.lock().unwrap();
                // Redrawing for every piece would slow the transfer down.
                let step = (total / 200).max(1);
                let old = coming.get(&id).map(|c| c.done / step);
                coming.insert(id, Coming { from, title, done, total });
                if old == Some(done / step) {
                    return;
                }
            }
            Event::Paused { id } => drop(self.coming.lock().unwrap().remove(&id)),
            Event::Arrived(arrival) => {
                self.coming.lock().unwrap().remove(&arrival.id);
                self.fresh.lock().unwrap().push(arrival.id);
            }
            Event::Opened { id, by } => self.outbox().opened(&id, &by),
            Event::Seen => {
                // Only when we thought it was off, or two laptops would greet
                // each other forever.
                if *self.link.lock().unwrap() != Link::On {
                    self.hurry();
                }
                return;
            }
            Event::Asked => {}
        }
        self.changed();
    }
}

pub fn start(config: &Config, window: HWND) -> Arc<Shared> {
    let (wake, woken) = channel();
    let shared = Arc::new(Shared {
        window: window.0 as isize,
        pending: AtomicBool::new(false),
        link: Mutex::new(Link::Off),
        found: Mutex::default(),
        choosing: AtomicBool::new(false),
        coming: Mutex::default(),
        fresh: Mutex::default(),
        wake: Mutex::new(wake),
        pairing: OnceLock::new(),
        outbox: OnceLock::new(),
        inbox: OnceLock::new(),
    });
    let directory = Arc::new(match config.test.clone() {
        Some(root) => Directory::new(move || serde_json::from_slice(&std::fs::read(root.join("tailnet.json")).ok()?).ok()),
        None => Directory::new(tailnet::look),
    });
    let (tell, home) = (shared.clone(), config.home.clone());
    let pairing = Arc::new(Pairing::new(
        directory, config.name.clone(), config.port, config.paired.clone(),
        Box::new(move |paired| {
            Config::change(&home, |c| c.paired = Some(paired.clone()));
            // What was dropped before there was anyone to send it to.
            tell.outbox().hand_over("", &paired.id, &paired.name);
            tell.changed();
            tell.hurry();
        }),
    ));
    let _ = shared.pairing.set(pairing.clone());
    let (tell, ways) = (shared.clone(), pairing.clone());
    let outbox = Outbox::start(
        config.name.clone(), config.home.join("outbox.json"), Duration::from_secs(4), Box::new(move |id| ways.recent_line(id)),
        Box::new(move || tell.changed()),
    );
    let _ = shared.outbox.set(outbox);
    let tell = shared.clone();
    let inbox = Inbox::new(
        config.name.clone(), config.folder.clone(), config.home.join("received.json"), pairing, shell::free_space,
        Box::new(move |e| tell.event(e)),
    );
    let _ = shared.inbox.set(Arc::new(inbox));
    let folder = config.folder.clone();
    std::thread::spawn(move || sweep(&folder, Duration::from_secs(7 * 86400)));
    let (line, port) = (shared.clone(), config.port);
    std::thread::spawn(move || keep(line, port, woken));
    shared
}

fn listen(shared: &Shared, at: SocketAddr) -> bool {
    let Ok(listener) = TcpListener::bind(at) else { return false };
    let inbox = shared.inbox.get().unwrap().clone();
    std::thread::spawn(move || inbox.listen(listener));
    true
}

fn keep(shared: Arc<Shared>, port: u16, woken: Receiver<()>) {
    let pairing = shared.pairing().clone();
    let mut listening = None;
    let mut missed = false;
    let mut last = (Link::Off, None);
    loop {
        let online = last.0 == Link::On;
        // Asking Tailscale starts a program, so while all is well ask rarely.
        let age = Duration::from_secs(if missed { 0 } else if online { 300 } else { 10 });
        if let Some(net) = pairing.directory.get(age) {
            let at = SocketAddr::new(net.me, port);
            // Only knock on our own door, without saying anything.
            let heard = || TcpStream::connect_timeout(&at, Duration::from_secs(2)).is_ok();
            if listening != Some(at) || !heard() {
                listening = Some(at).filter(|at| listen(&shared, *at));
            }
            for item in shared.outbox().items() {
                if let Some(device) = pairing.behind(&item.to, age) {
                    shared.outbox().hand_over(&item.to, &device.id, &item.to_name);
                }
            }
        }
        if pairing.asking().is_some() && pairing.knock() {
            shared.changed();
        }

        let link = pairing.check(age);
        // A slow line can miss once. Look again before calling it offline.
        if online && link == Link::Off && !missed {
            missed = true;
            std::thread::sleep(Duration::from_secs(2));
            continue;
        }
        missed = false;
        let now = (link, pairing.paired().map(|p| p.id));
        if now != last {
            *shared.link.lock().unwrap() = link;
            shared.outbox().online(now.1.clone().filter(|_| link == Link::On));
            last = now;
            shared.changed();
        }

        let asking = pairing.asking().is_some();
        let choosing = shared.choosing.load(Ordering::Relaxed);
        if (choosing || last.1.is_none()) && !asking {
            let net = pairing.directory.get(Duration::from_secs(10));
            let found = net.map(|net| tailnet::find(&net, port)).unwrap_or_default();
            let mut shown = shared.found.lock().unwrap();
            if *shown != found {
                *shown = found;
                drop(shown);
                shared.changed();
            }
        }
        let pause = if asking { 2 } else if choosing { 4 } else if link == Link::On { 12 } else { 15 };
        let _ = woken.recv_timeout(Duration::from_secs(pause));
        while woken.try_recv().is_ok() {}
    }
}
