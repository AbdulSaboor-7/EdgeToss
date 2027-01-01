//! Finds the other laptop, so nobody has to know what a device is called.
use crate::send;
use serde::Deserialize;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::os::windows::process::CommandExt;
use std::process::Command;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Device {
    #[serde(rename = "TailscaleIPs", default)]
    ips: Option<Vec<IpAddr>>,
    #[serde(rename = "OS", default)]
    os: String,
    #[serde(default)]
    online: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Status {
    backend_state: String,
    #[serde(rename = "Self")]
    this: Device,
    #[serde(default)]
    peer: Option<HashMap<String, Device>>,
}

#[derive(Debug, PartialEq)]
pub struct Tailnet {
    pub me: IpAddr,
    pub others: Vec<IpAddr>,
}

fn v4(device: &Device) -> Option<IpAddr> {
    device.ips.iter().flatten().copied().find(IpAddr::is_ipv4)
}

pub fn read(json: &[u8]) -> Option<Tailnet> {
    let status: Status = serde_json::from_slice(json).ok()?;
    if status.backend_state != "Running" {
        return None;
    }
    let peers = status.peer.unwrap_or_default();
    let others = peers.values().filter(|d| d.online && d.os == "windows").filter_map(v4).collect();
    Some(Tailnet { me: v4(&status.this)?, others })
}

/// None while Tailscale is off or not signed in.
pub fn look() -> Option<Tailnet> {
    const NO_WINDOW: u32 = 0x0800_0000;
    let run = |exe: &str| Command::new(exe).args(["status", "--json"]).creation_flags(NO_WINDOW).output();
    let out = run(r"C:\Program Files\Tailscale\tailscale.exe").or_else(|_| run("tailscale")).ok()?;
    read(&out.stdout)
}

/// The first device that answers as Toss, and its person's name.
pub fn find(devices: &[IpAddr], port: u16) -> Option<(SocketAddr, String)> {
    let (tell, hear) = std::sync::mpsc::channel();
    for ip in devices {
        let (tell, at) = (tell.clone(), SocketAddr::new(*ip, port));
        std::thread::spawn(move || {
            if let Ok(name) = send::ping(at) {
                let _ = tell.send((at, name));
            }
        });
    }
    drop(tell);
    hear.recv().ok()
}
