//! Which laptop we belong with. Both people have to agree, and only a person
//! can change it.
use crate::receive::{Gate, Who};
use crate::send::{self, Line};
use crate::tailnet::{Device, Directory, Found};
use crate::wire::Answer;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How old an answer from Tailscale may be when deciding who gets a file, or
/// who may send one.
const RECENT: Duration = Duration::from_secs(30);

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Paired {
    /// From Tailscale. `at:<address>` after an update from 0.1.0, until
    /// Tailscale has told us the ID behind that address.
    pub id: String,
    pub name: String,
    pub machine: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Link {
    Off,
    On,
    /// It answers, but is paired with another laptop now.
    LetGo,
}

#[derive(Default)]
struct State {
    paired: Option<Paired>,
    asking: Option<Found>,
    declined: Option<String>,
    request: Option<Found>,
    ignored: HashSet<String>,
}

pub struct Pairing {
    pub directory: Arc<Directory>,
    name: String,
    port: u16,
    state: Mutex<State>,
    changed: Box<dyn Fn(&Paired) + Send + Sync>,
}

impl Pairing {
    pub fn new(
        directory: Arc<Directory>,
        name: String,
        port: u16,
        paired: Option<Paired>,
        changed: Box<dyn Fn(&Paired) + Send + Sync>,
    ) -> Self {
        Pairing { directory, name, port, state: Mutex::new(State { paired, ..Default::default() }), changed }
    }

    pub fn paired(&self) -> Option<Paired> {
        self.state.lock().unwrap().paired.clone()
    }

    pub fn asking(&self) -> Option<Found> {
        self.state.lock().unwrap().asking.clone()
    }

    /// The laptop that did not accept, until we ask again.
    pub fn declined(&self) -> Option<String> {
        self.state.lock().unwrap().declined.clone()
    }

    pub fn request(&self) -> Option<Found> {
        self.state.lock().unwrap().request.clone()
    }

    /// Asking and accepting are the same thing: it is done when both have.
    pub fn ask(&self, who: Found) {
        let mut state = self.state.lock().unwrap();
        state.ignored.remove(&who.device.id);
        state.declined = None;
        if state.request.as_ref().is_some_and(|r| r.device.id == who.device.id) {
            state.request = None;
        }
        state.asking = Some(who);
    }

    pub fn cancel(&self) {
        self.state.lock().unwrap().asking = None;
    }

    pub fn accept(&self) {
        let request = self.request();
        if let Some(who) = request {
            self.ask(who);
        }
    }

    /// Not shown again until a restart, or until we ask them ourselves.
    pub fn ignore(&self) {
        let mut state = self.state.lock().unwrap();
        if let Some(who) = state.request.take() {
            state.ignored.insert(who.device.id);
        }
    }

    /// Repeats our question to the other laptop. Returns whether we are done.
    pub fn knock(&self) -> bool {
        let Some(who) = self.asking() else { return true };
        let Some(line) = self.line(&who.device.id, RECENT) else { return false };
        match send::pair(line, &self.name) {
            Ok(Answer::Paired) => {
                // Unless the person took it back while we were asking.
                if self.asking().is_some_and(|a| a.device.id == who.device.id) {
                    self.commit(&who);
                }
                true
            }
            Ok(Answer::Declined) => {
                let mut state = self.state.lock().unwrap();
                state.asking = None;
                state.declined = Some(who.device.id);
                true
            }
            _ => false,
        }
    }

    fn commit(&self, who: &Found) {
        let paired = Paired { id: who.device.id.clone(), name: who.name.clone(), machine: who.device.machine.clone() };
        let mut state = self.state.lock().unwrap();
        state.asking = None;
        state.declined = None;
        state.request = None;
        state.paired = Some(paired.clone());
        drop(state);
        (self.changed)(&paired);
    }

    /// The way to one laptop, looked up by its ID.
    pub fn line(&self, id: &str, age: Duration) -> Option<Line> {
        let net = self.directory.get(age)?;
        let device = net.others.iter().find(|d| d.id == id)?;
        Some(Line { from: net.me, to: SocketAddr::new(device.ip, self.port) })
    }

    pub fn recent_line(&self, id: &str) -> Option<Line> {
        self.line(id, RECENT)
    }

    /// Is our laptop there? Only ever asks that one.
    pub fn check(&self, age: Duration) -> Link {
        self.settle(age);
        let Some(paired) = self.paired() else { return Link::Off };
        let Some(line) = self.line(&paired.id, age) else { return Link::Off };
        match send::ping(line) {
            Ok((name, true)) => {
                if name != paired.name {
                    let paired = Paired { name, ..paired };
                    self.state.lock().unwrap().paired = Some(paired.clone());
                    (self.changed)(&paired);
                }
                Link::On
            }
            Ok((_, false)) => Link::LetGo,
            Err(_) => Link::Off,
        }
    }

    /// The laptop behind an `at:<address>` left by 0.1.0.
    pub fn behind(&self, id: &str, age: Duration) -> Option<Device> {
        let address = id.strip_prefix("at:")?;
        self.directory.get(age)?.others.into_iter().find(|d| d.ip.to_string() == address)
    }

    /// Version 0.1.0 only knew an address. Swap it for the ID behind it.
    fn settle(&self, age: Duration) {
        let Some(old) = self.paired() else { return };
        if let Some(device) = self.behind(&old.id, age) {
            let name = if old.name.is_empty() { device.machine.clone() } else { old.name.clone() };
            let paired = Paired { id: device.id.clone(), name, machine: device.machine.clone() };
            self.state.lock().unwrap().paired = Some(paired.clone());
            (self.changed)(&paired);
        }
    }
}

impl Gate for Pairing {
    fn likely(&self, ip: IpAddr) -> bool {
        self.paired().is_some_and(|p| self.directory.known_ip(&p.id) == Some(ip))
    }

    fn who(&self, ip: IpAddr) -> Who {
        let Some(net) = self.directory.get(RECENT) else { return Who::Nobody };
        let Some(device) = net.others.into_iter().find(|d| d.ip == ip) else { return Who::Nobody };
        match self.paired() {
            Some(paired) if paired.id == device.id => Who::Paired(device.id),
            _ => Who::Stranger(device),
        }
    }

    fn pair(&self, device: Device, name: String) -> Answer {
        let name: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
        let who = Found { name: if name.trim().is_empty() { device.machine.clone() } else { name }, device };
        let mut state = self.state.lock().unwrap();
        let id = &who.device.id;
        if state.paired.as_ref().is_some_and(|p| p.id == *id) {
            return Answer::Paired;
        }
        if state.asking.as_ref().is_some_and(|a| a.device.id == *id) {
            drop(state);
            self.commit(&who);
            return Answer::Paired;
        }
        if state.ignored.contains(id) {
            return Answer::Declined;
        }
        // One at a time: a second laptop waits its turn.
        if state.request.is_none() {
            state.request = Some(who);
        }
        Answer::Asked
    }
}
