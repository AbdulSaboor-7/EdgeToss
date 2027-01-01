mod common;
use common::*;
use edgetoss::outbox::{Outbox, State};
use std::time::Duration;

#[test]
fn waits_for_the_other_laptop_even_across_a_restart() {
    let port = free_port();
    let me = Laptop::new(2, "Sam", port, Some(3));
    me.drop_file("a.txt");
    me.tick();
    assert_eq!(me.item("a.txt").state, State::Waiting);

    // "Restarted": a new queue reads the same file, and the laptop is still off.
    let ways = me.pairing.clone();
    let again = Outbox::start(
        "Sam".into(), me.root.join("outbox.json"), Duration::from_millis(50), Box::new(move |id| ways.recent_line(id)), Box::new(|| {}),
    );
    again.online(Some("n3".into()));
    std::thread::sleep(Duration::from_millis(200));
    let ali = Laptop::new(3, "Ali", port, Some(2));
    ali.listen();
    until("saved", || again.items()[0].state == State::Saved);
    assert!(ali.has("Sam", "a.txt"));
}

#[test]
fn many_at_once_missing_files_and_our_own_copies() {
    let port = free_port();
    let (me, ali) = (Laptop::new(2, "Sam", port, Some(3)), Laptop::new(3, "Ali", port, Some(2)));
    ali.listen();
    for n in 0..20 {
        me.outbox.add(vec![me.file(&format!("{n}.txt"), &[n; 100_000])], n == 0, "n3", "Ali");
    }
    me.outbox.add(vec![me.root.join("out/gone.txt")], false, "n3", "Ali");
    me.tick();
    until("all done", || me.outbox.items().iter().all(|i| !matches!(i.state, State::Waiting | State::Sending)));
    let items = me.outbox.items();
    assert_eq!(items.iter().filter(|i| i.state == State::Saved).count(), 20);
    assert!(matches!(items[20].state, State::Stuck(_)));
    assert!(!me.root.join("out/0.txt").exists() && me.root.join("out/1.txt").exists());

    me.file("gone.txt", b"back");
    me.outbox.retry(&items[20].id);
    until("retried", || me.outbox.items()[20].state == State::Saved);
}

#[test]
fn reads_tailscale() {
    let json = br#"{"BackendState":"Running","Self":{"ID":"n0","TailscaleIPs":["100.1.1.1","fd7a::1"],"OS":"windows","Online":true},
      "Peer":{"a":{"ID":"nA","DNSName":"Ali-PC.tail1.ts.net.","HostName":"Whatever","TailscaleIPs":["100.1.1.2"],"OS":"windows","Online":true},
      "b":{"ID":"nB","TailscaleIPs":["100.1.1.3"],"OS":"android","Online":true},
      "c":{"ID":"nC","HostName":"OFF","TailscaleIPs":["100.1.1.4"],"OS":"windows","Online":false},
      "d":{"ID":"nD","TailscaleIPs":null,"OS":"windows","Online":true},"e":{"TailscaleIPs":["100.1.1.5"],"OS":"windows","Online":true}}}"#;
    let net = edgetoss::tailnet::read(json).unwrap();
    assert_eq!(net.me.to_string(), "100.1.1.1");
    let seen: Vec<_> = net.others.iter().map(|d| (d.id.as_str(), d.machine.as_str(), d.online)).collect();
    assert_eq!(seen, [("nA", "ali-pc", true), ("nC", "off", false)]);
    assert!(edgetoss::tailnet::read(br#"{"BackendState":"Stopped","Self":{}}"#).is_none());
    // The real one, without printing it.
    if let Some(net) = edgetoss::tailnet::look() {
        assert!(net.others.iter().all(|d| !d.id.is_empty() && !d.machine.is_empty()));
    }
}
