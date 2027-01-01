//! Who is who in the Tailscale network. A laptop is known by the fixed ID
//! Tailscale gives it, never by a name it reports about itself.
use crate::send::{self, Line};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub ip: IpAddr,
    /// Its name in Tailscale, which is unique in the network.
    pub machine: String,
    pub online: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Tailnet {
    pub me: IpAddr,
    pub others: Vec<Device>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Peer {
    #[serde(rename = "ID", default)]
    id: String,
    #[serde(rename = "TailscaleIPs", default)]
    ips: Option<Vec<IpAddr>>,
    #[serde(rename = "OS", default)]
    os: String,
    #[serde(rename = "DNSName", default)]
    dns_name: String,
    #[serde(default)]
    host_name: String,
    #[serde(default)]
    online: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Status {
    backend_state: String,
    #[serde(rename = "Self")]
    this: Peer,
    #[serde(default)]
    peer: Option<HashMap<String, Peer>>,
}

fn v4(peer: &Peer) -> Option<IpAddr> {
    peer.ips.iter().flatten().copied().find(IpAddr::is_ipv4)
}

/// Reads `tailscale status --json`. Laptops that are off are listed too.
pub fn read(json: &[u8]) -> Option<Tailnet> {
    let status: Status = serde_json::from_slice(json).ok()?;
    if status.backend_state != "Running" {
        return None;
    }
    let peers = status.peer.unwrap_or_default().into_values();
    let mut others: Vec<Device> = peers
        .filter(|p| p.os == "windows" && !p.id.is_empty())
        .filter_map(|p| {
            let machine = p.dns_name.split('.').next().filter(|n| !n.is_empty()).unwrap_or(&p.host_name);
            Some(Device { ip: v4(&p)?, machine: machine.to_lowercase(), online: p.online, id: p.id })
        })
        .collect();
    others.sort_by(|a, b| a.machine.cmp(&b.machine));
    Some(Tailnet { me: v4(&status.this)?, others })
}

/// None while Tailscale is off or not signed in.
pub fn look() -> Option<Tailnet> {
    const NO_WINDOW: u32 = 0x0800_0000;
    let run = |exe: &str| Command::new(exe).args(["status", "--json"]).creation_flags(NO_WINDOW).output();
    let out = run(r"C:\Program Files\Tailscale\tailscale.exe").or_else(|_| run("tailscale")).ok()?;
    read(&out.stdout)
}

/// Remembers the last look, because each one starts a program.
pub struct Directory {
    look: Box<dyn Fn() -> Option<Tailnet> + Send + Sync>,
    last: Mutex<Option<(Instant, Tailnet)>>,
}

impl Directory {
    pub fn new(look: impl Fn() -> Option<Tailnet> + Send + Sync + 'static) -> Self {
        Directory { look: Box::new(look), last: Mutex::new(None) }
    }

    /// Never older than `age`. None when Tailscale cannot tell right now.
    pub fn get(&self, age: Duration) -> Option<Tailnet> {
        let mut last = self.last.lock().unwrap();
        if let Some((_, net)) = last.as_ref().filter(|(at, _)| at.elapsed() < age) {
            return Some(net.clone());
        }
        *last = (self.look)().map(|net| (Instant::now(), net));
        last.as_ref().map(|(_, net)| net.clone())
    }

    /// Where the last look found this laptop, without looking again.
    pub fn known_ip(&self, id: &str) -> Option<IpAddr> {
        let last = self.last.lock().unwrap();
        last.as_ref()?.1.others.iter().find(|d| d.id == id).map(|d| d.ip)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub device: Device,
    pub name: String,
}

/// Every laptop that answers as EdgeToss within a few seconds. Only used to
/// offer a choice.
pub fn find(net: &Tailnet, port: u16) -> Vec<Found> {
    let (tell, hear) = std::sync::mpsc::channel();
    for device in net.others.iter().filter(|d| d.online).cloned() {
        let line = Line { from: net.me, to: SocketAddr::new(device.ip, port) };
        let tell = tell.clone();
        std::thread::spawn(move || {
            if let Ok((name, _)) = send::ping(line) {
                let name = if name.is_empty() { device.machine.clone() } else { name };
                let _ = tell.send(Found { device, name });
            }
        });
    }
    drop(tell);
    let end = Instant::now() + Duration::from_secs(4);
    let mut found = vec![];
    while let Ok(one) = hear.recv_timeout(end.saturating_duration_since(Instant::now())) {
        found.push(one);
    }
    found.sort_by(|a, b| a.device.machine.cmp(&b.device.machine));
    found
}
