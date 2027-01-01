//! Keeps the line to the other laptop: listens, finds it, notices it come back.
use crate::WM_NEWS;
use crate::setup::Config;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use toss::outbox::Outbox;
use toss::receive::{Event, Inbox, tailnet_only};
use toss::{send, shell, tailnet};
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
    pub online: AtomicBool,
    pub peer: Mutex<Option<SocketAddr>>,
    pub peer_name: Mutex<String>,
    pub coming: Mutex<HashMap<String, Coming>>,
    /// Arrived, but not shown yet.
    pub fresh: Mutex<Vec<String>>,
    wake: Mutex<Sender<()>>,
    outbox: OnceLock<Arc<Outbox>>,
    inbox: OnceLock<Arc<Inbox>>,
}

impl Shared {
    pub fn outbox(&self) -> &Outbox {
        self.outbox.get().unwrap()
    }

    pub fn inbox(&self) -> &Inbox {
        self.inbox.get().unwrap()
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
            Event::Opened { id } => self.outbox().opened(&id),
            Event::Seen => {
                // Only when we thought it was off, or two laptops would greet
                // each other forever.
                if !self.online.load(Ordering::Relaxed) {
                    let _ = self.wake.lock().unwrap().send(());
                }
                return;
            }
        }
        self.changed();
    }
}

pub fn start(config: &Config, window: HWND) -> Arc<Shared> {
    let (wake, woken) = channel();
    let shared = Arc::new(Shared {
        window: window.0 as isize,
        pending: AtomicBool::new(false),
        online: AtomicBool::new(false),
        peer: Mutex::new(config.peer),
        peer_name: Mutex::new(config.peer_name.clone()),
        coming: Mutex::default(),
        fresh: Mutex::default(),
        wake: Mutex::new(wake),
        outbox: OnceLock::new(),
        inbox: OnceLock::new(),
    });
    let tell = shared.clone();
    let outbox = Outbox::start(config.name.clone(), config.home.join("outbox.json"), Duration::from_secs(4), Box::new(move || tell.changed()));
    let tell = shared.clone();
    let allow: fn(IpAddr) -> bool = if config.testing { |ip| ip.is_loopback() } else { tailnet_only };
    let inbox = Inbox::new(
        config.name.clone(), config.folder.clone(), config.home.join("received.json"), allow, shell::free_space,
        Box::new(move |e| tell.event(e)),
    );
    let _ = shared.outbox.set(outbox);
    let _ = shared.inbox.set(Arc::new(inbox));
    let (line, config) = (shared.clone(), config.clone());
    std::thread::spawn(move || keep(line, config, woken));
    shared
}

fn listen(shared: &Shared, at: SocketAddr) -> bool {
    let Ok(listener) = TcpListener::bind(at) else { return false };
    let inbox = shared.inbox.get().unwrap().clone();
    std::thread::spawn(move || inbox.listen(listener));
    true
}

fn keep(shared: Arc<Shared>, config: Config, woken: Receiver<()>) {
    let mut listening = config.listen.filter(|at| listen(&shared, *at));
    let mut misses = 0;
    loop {
        let online = shared.online.load(Ordering::Relaxed);
        // Asking Tailscale starts a program, so only ask when something is off.
        // Only knock on our own door: a greeting would count as the other laptop.
        let deaf = listening.is_none_or(|at| TcpStream::connect_timeout(&at, Duration::from_secs(2)).is_err());
        let known = *shared.peer.lock().unwrap();
        let mut found = known.and_then(|at| send::ping(at).ok().map(|name| (at, name)));
        if !config.testing && (deaf || found.is_none()) {
            let net = tailnet::look();
            if let (true, Some(net)) = (deaf, &net) {
                let at = SocketAddr::new(net.me, config.port);
                listening = Some(at).filter(|at| listen(&shared, *at));
            }
            if let (None, Some(net)) = (&found, &net) {
                found = tailnet::find(&net.others, config.port);
            }
        }
        if let Some((at, name)) = &found {
            let renamed = *shared.peer_name.lock().unwrap() != *name;
            if known != Some(*at) || renamed {
                *shared.peer.lock().unwrap() = Some(*at);
                *shared.peer_name.lock().unwrap() = name.clone();
                Config::remember_peer(&config.home, *at, name);
            }
        }
        misses = if found.is_some() { 0 } else { misses + 1 };
        // A slow line can miss once. Look again before calling it offline.
        if online && misses == 1 {
            std::thread::sleep(Duration::from_secs(2));
            continue;
        }
        let now = found.is_some();
        if now != online || found.as_ref().is_some_and(|f| known != Some(f.0)) {
            shared.online.store(now, Ordering::Relaxed);
            shared.outbox().peer(found.map(|f| f.0));
            shared.changed();
        }
        let pause = if now { 12 } else { 15 };
        let _ = woken.recv_timeout(Duration::from_secs(pause));
        while woken.try_recv().is_ok() {}
    }
}
