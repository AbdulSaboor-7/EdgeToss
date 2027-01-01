//! Everything on its way out. Kept on disk, so closing the laptop loses nothing.
use crate::send::{self, Line, Problem};
use crate::{receive, wire};
use serde::{Deserialize, Serialize};
use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const WORKERS: usize = 3; // A small file does not wait behind a large one.
const KEEP: usize = 50;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum State {
    /// Goes by itself as soon as the other laptop answers.
    Waiting,
    #[serde(skip)]
    Sending,
    Saved,
    Opened,
    Stuck(String),
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub paths: Vec<PathBuf>,
    pub state: State,
    /// The Tailscale ID of the laptop this is for. It never goes elsewhere.
    /// Empty when it was added before pairing with anyone.
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub to_name: String,
    #[serde(default)]
    pub at: u64,
    /// A pasted picture: our own copy, deleted once it has arrived.
    #[serde(default)]
    pub ours: bool,
    #[serde(skip)]
    pub done: u64,
    #[serde(skip)]
    pub total: u64,
}

struct Inner {
    items: Vec<Item>,
    /// The laptop that is there right now.
    online: Option<String>,
    retry_at: Instant,
}

pub struct Outbox {
    from: String,
    file: PathBuf,
    retry: Duration,
    inner: Mutex<Inner>,
    wake: Condvar,
    /// Finds the way to a laptop by its ID, just before sending.
    route: Box<dyn Fn(&str) -> Option<Line> + Send + Sync>,
    changed: Box<dyn Fn() + Send + Sync>,
}

pub fn new_id() -> String {
    let random = || std::collections::hash_map::RandomState::new().build_hasher().finish();
    format!("{:016x}{:016x}", random(), random())
}

impl Outbox {
    pub fn start(
        from: String,
        file: PathBuf,
        retry: Duration,
        route: Box<dyn Fn(&str) -> Option<Line> + Send + Sync>,
        changed: Box<dyn Fn() + Send + Sync>,
    ) -> Arc<Self> {
        let items = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let inner = Mutex::new(Inner { items, online: None, retry_at: Instant::now() });
        let outbox = Arc::new(Outbox { from, file, retry, inner, wake: Condvar::new(), route, changed });
        for _ in 0..WORKERS {
            let outbox = outbox.clone();
            std::thread::spawn(move || outbox.work());
        }
        outbox
    }

    pub fn items(&self) -> Vec<Item> {
        self.lock().items.clone()
    }

    pub fn add(&self, paths: Vec<PathBuf>, ours: bool, to: &str, to_name: &str) {
        if paths.is_empty() {
            return;
        }
        let name = |p: &PathBuf| p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().into_owned();
        let top: Vec<_> = paths.iter().map(|p| wire::Entry { path: name(p), size: 0, dir: false }).collect();
        let title = receive::title(&top);
        let (to, to_name) = (to.into(), to_name.into());
        let item = Item { id: new_id(), title, paths, to, to_name, state: State::Waiting, at: receive::now(), ours, done: 0, total: 0 };
        let mut inner = self.lock();
        inner.items.push(item);
        while inner.items.len() > KEEP {
            let Some(old) = inner.items.iter().position(|i| matches!(i.state, State::Saved | State::Opened)) else { break };
            inner.items.remove(old);
        }
        inner.retry_at = Instant::now();
        self.store(inner);
    }

    /// This laptop answered: send what is waiting for it, and only that.
    pub fn online(&self, id: Option<String>) {
        let mut inner = self.lock();
        inner.online = id;
        inner.retry_at = Instant::now();
        drop(inner);
        self.wake.notify_all();
    }

    pub fn retry(&self, id: &str) {
        self.set(id, |i| {
            if matches!(i.state, State::Stuck(_)) {
                i.state = State::Waiting
            }
        });
    }

    /// Gives files known under `old` to the laptop with this ID: ones added
    /// before pairing, or those of a laptop 0.1.0 knew only by address.
    pub fn hand_over(&self, old: &str, id: &str, name: &str) {
        let mut inner = self.lock();
        for item in inner.items.iter_mut().filter(|i| i.to == old) {
            (item.to, item.to_name) = (id.into(), name.into());
        }
        self.store(inner);
    }

    pub fn opened(&self, id: &str, by: &str) {
        self.set(id, |i| {
            if i.state == State::Saved && i.to == by {
                i.state = State::Opened
            }
        });
    }

    /// Stops it if it is running, and takes it off the list.
    pub fn remove(&self, id: &str) {
        let mut inner = self.lock();
        if let Some(at) = inner.items.iter().position(|i| i.id == id) {
            let item = inner.items.remove(at);
            clean(&item);
        }
        self.store(inner);
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap()
    }

    fn set(&self, id: &str, change: impl FnOnce(&mut Item)) {
        let mut inner = self.lock();
        if let Some(item) = inner.items.iter_mut().find(|i| i.id == id) {
            change(item);
        }
        self.store(inner);
    }

    fn store(&self, inner: MutexGuard<Inner>) {
        // Something half sent is waiting again after a restart.
        let mut items = inner.items.clone();
        items.iter_mut().filter(|i| i.state == State::Sending).for_each(|i| i.state = State::Waiting);
        let _ = receive::save(&self.file, &items);
        drop(inner);
        self.wake.notify_all();
        (self.changed)();
    }

    fn next(&self) -> Item {
        let mut inner = self.lock();
        loop {
            let wait = inner.retry_at.saturating_duration_since(Instant::now());
            if let (Some(there), true) = (inner.online.clone().filter(|id| !id.is_empty()), wait.is_zero())
                && let Some(item) = inner.items.iter_mut().find(|i| i.state == State::Waiting && i.to == there)
            {
                item.state = State::Sending;
                return item.clone();
            }
            inner = if wait.is_zero() {
                self.wake.wait(inner).unwrap()
            } else {
                self.wake.wait_timeout(inner, wait).unwrap().0
            };
        }
    }

    fn work(&self) {
        loop {
            let item = self.next();
            let mut shown = Instant::now() - Duration::from_secs(1);
            let Some(line) = (self.route)(&item.to) else {
                self.lock().retry_at = Instant::now() + self.retry;
                self.set(&item.id, |i| i.state = State::Waiting);
                continue;
            };
            let result = send::send(line, &item.id, &self.from, &item.paths, |done, total| {
                let mut inner = self.lock();
                let Some(now) = inner.items.iter_mut().find(|i| i.id == item.id) else { return false };
                (now.done, now.total) = (done, total);
                drop(inner);
                if shown.elapsed() > Duration::from_millis(30) || done == total {
                    shown = Instant::now();
                    (self.changed)();
                }
                true
            });
            match result {
                Ok(()) => {
                    clean(&item);
                    self.set(&item.id, |i| i.state = State::Saved);
                }
                Err(Problem::Later(_)) => {
                    self.lock().retry_at = Instant::now() + self.retry;
                    self.set(&item.id, |i| i.state = State::Waiting);
                }
                Err(Problem::Stuck(why)) => self.set(&item.id, |i| i.state = State::Stuck(why)),
                Err(Problem::Cancelled) => {}
            }
        }
    }
}

fn clean(item: &Item) {
    if item.ours {
        item.paths.iter().for_each(|p| drop(std::fs::remove_file(p)));
    }
}
