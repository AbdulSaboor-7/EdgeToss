use std::fs;
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use toss::outbox::{Outbox, State};
use toss::receive::Inbox;

fn root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("toss-queue-{}-{name}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    root
}

fn outbox(root: &Path) -> Arc<Outbox> {
    Outbox::start("Sam".into(), root.join("outbox.json"), Duration::from_millis(100), Box::new(|| {}))
}

fn receiver(root: &Path, listener: TcpListener) {
    let inbox = Inbox::new("B".into(), root.join("in"), root.join("h.json"), |ip| ip.is_loopback(), |_| None, Box::new(|_| {}));
    std::thread::spawn(move || Arc::new(inbox).listen(listener));
}

fn until(what: &str, mut test: impl FnMut() -> bool) {
    let clock = Instant::now();
    while !test() {
        assert!(clock.elapsed() < Duration::from_secs(20), "never happened: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn waits_for_the_other_laptop_even_across_a_restart() {
    let root = root("offline");
    let file = root.join("a.txt");
    fs::write(&file, "hello").unwrap();
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let first = outbox(&root);
    first.add(vec![file], false);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(first.items()[0].state, State::Waiting);

    // "Restarted": a new queue reads the same file, and the laptop is still off.
    let second = outbox(&root);
    second.peer(Some(port));
    std::thread::sleep(Duration::from_millis(300));
    receiver(&root, TcpListener::bind(port).unwrap());
    until("saved", || second.items()[0].state == State::Saved);
    assert_eq!(fs::read_to_string(root.join("in/From Sam/a.txt")).unwrap(), "hello");
    let id = second.items()[0].id.clone();
    second.opened(&id);
    assert_eq!(second.items()[0].state, State::Opened);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn many_at_once_missing_files_and_our_own_copies() {
    let root = root("many");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at: SocketAddr = listener.local_addr().unwrap();
    receiver(&root, listener);
    let queue = outbox(&root);
    for n in 0..20 {
        let file = root.join(format!("{n}.txt"));
        fs::write(&file, vec![n; 100_000]).unwrap();
        queue.add(vec![file], n == 0);
    }
    queue.add(vec![root.join("gone.txt")], false);
    queue.peer(Some(at));
    until("all done", || queue.items().iter().all(|i| !matches!(i.state, State::Waiting | State::Sending)));
    let items = queue.items();
    assert_eq!(items.iter().filter(|i| i.state == State::Saved).count(), 20);
    assert!(matches!(items[20].state, State::Stuck(_)));
    assert!(!root.join("0.txt").exists() && root.join("1.txt").exists());

    fs::write(root.join("gone.txt"), "back").unwrap();
    queue.retry(&items[20].id);
    until("retried", || queue.items()[20].state == State::Saved);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn reads_tailscale() {
    let json = br#"{"BackendState":"Running","Self":{"TailscaleIPs":["100.1.1.1","fd7a::1"],"OS":"windows","Online":true},
      "Peer":{"a":{"TailscaleIPs":["100.1.1.2"],"OS":"windows","Online":true},"b":{"TailscaleIPs":["100.1.1.3"],"OS":"android","Online":true},
      "c":{"TailscaleIPs":["100.1.1.4"],"OS":"windows","Online":false},"d":{"TailscaleIPs":null,"OS":"windows","Online":true}}}"#;
    let net = toss::tailnet::read(json).unwrap();
    assert_eq!(net.me.to_string(), "100.1.1.1");
    assert_eq!(net.others, ["100.1.1.2".parse::<std::net::IpAddr>().unwrap()]);
    assert!(toss::tailnet::read(br#"{"BackendState":"Stopped","Self":{}}"#).is_none());
    println!("this machine: {:?}", toss::tailnet::look());
}
