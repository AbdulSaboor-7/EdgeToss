mod common;
use common::*;
use edgetoss::outbox::State;
use edgetoss::pairing::Link;
use edgetoss::receive::{Event, Gate, Who};
use edgetoss::send::{self, Line, Problem};
use edgetoss::tailnet::{self, Device, Tailnet};
use edgetoss::wire::Answer;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const ID: &str = "00112233aabbccdd";

fn pause() {
    std::thread::sleep(Duration::from_millis(300));
}

#[test]
fn another_laptop_never_takes_the_place_of_ours() {
    let port = free_port();
    let me = Laptop::new(2, "Sam", port, Some(3));
    // Ali is off. Sara answers, and would even accept files from us.
    let sara = Laptop::new(4, "Sara", port, Some(2));
    sara.listen();
    me.drop_file("secret.txt");
    for _ in 0..4 {
        me.tick();
        pause();
    }
    assert_eq!(me.pairing.check(NOW), Link::Off);
    assert_eq!(me.pairing.paired().unwrap().id, "n3");
    assert_eq!(me.item("secret.txt").state, State::Waiting);
    assert!(sara.untouched());

    let ali = Laptop::new(3, "Ali", port, Some(2));
    ali.listen();
    me.tick();
    until("Ali gets it", || ali.has("Sam", "secret.txt"));
    assert!(sara.untouched());
}

#[test]
fn only_our_laptop_may_send_or_say_opened() {
    let port = free_port();
    let me = Laptop::new(2, "Sam", port, Some(3));
    me.listen();
    let ali = Laptop::new(3, "Ali", port, Some(2));
    ali.listen();
    // Calls itself Ali too, but Tailscale says it is another laptop.
    let fake = Laptop::new(4, "Ali", port, Some(2));
    me.drop_file("note.txt");
    me.tick();
    until("sent", || me.item("note.txt").state == State::Saved);
    let id = me.item("note.txt").id;

    let to = SocketAddr::new(ip(2), port);
    let file = fake.file("virus.exe", b"x");
    for from in [ip(4), ip(1)] {
        let line = Line { from, to };
        assert!(matches!(send::send(line, ID, "Ali", std::slice::from_ref(&file), |_, _| true), Err(Problem::Later(_))), "{from}");
        let _ = send::opened(line, &id);
        assert!(!send::ping(line).is_ok_and(|(_, paired)| paired), "{from}");
    }
    assert!(me.untouched());
    assert!(!me.events.lock().unwrap().iter().any(|e| matches!(e, Event::Opened { .. })));

    send::opened(Line { from: ip(3), to }, &id).unwrap();
    assert!(me.events.lock().unwrap().iter().any(|e| matches!(e, Event::Opened { by, .. } if by == "n3")));
    me.outbox.opened(&id, "n4");
    assert_eq!(me.item("note.txt").state, State::Saved);
    me.outbox.opened(&id, "n3");
    assert_eq!(me.item("note.txt").state, State::Opened);
}

#[test]
fn a_stranger_cannot_make_us_read_a_long_message() {
    use std::io::{Read, Write};
    let port = free_port();
    let me = Laptop::new(2, "Sam", port, Some(3));
    me.listen();
    let mut stream = std::net::TcpStream::connect((ip(2), port)).unwrap();
    stream.write_all(edgetoss::wire::MAGIC).unwrap();
    stream.write_all(&(20u32 << 20).to_le_bytes()).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    assert!(matches!(stream.read(&mut [0; 1]), Ok(0)) || stream.read(&mut [0; 1]).is_err_and(|e| e.kind() != std::io::ErrorKind::WouldBlock && e.kind() != std::io::ErrorKind::TimedOut));
}

#[test]
fn pairing_needs_both_people() {
    let port = free_port();
    let (me, ali) = (Laptop::new(2, "Sam", port, None), Laptop::new(3, "Ali", port, None));
    me.listen();
    ali.listen();
    me.drop_file("early.txt");
    let found = tailnet::find(&Tailnet { me: ip(2), others: vec![device(3), device(5)] }, port);
    assert_eq!(found, [me.found(3, "Ali")]);

    me.pairing.ask(found[0].clone());
    assert!(!me.pairing.knock());
    assert!(me.pairing.paired().is_none() && ali.pairing.paired().is_none());
    let request = ali.pairing.request().unwrap();
    assert_eq!((request.name.as_str(), request.device.machine.as_str()), ("Sam", "laptop-2"));
    me.tick();
    assert!(ali.untouched());

    ali.pairing.accept();
    assert!(ali.pairing.knock());
    assert_eq!(ali.pairing.paired().unwrap().id, "n2");
    assert_eq!(me.pairing.paired().unwrap().id, "n3");
    assert!(ali.pairing.request().is_none() && me.pairing.asking().is_none());

    // Dropped before pairing: it goes to the laptop that was then chosen.
    me.outbox.hand_over("", "n3", "Ali");
    me.tick();
    until("early file", || ali.has("Sam", "early.txt"));
}

#[test]
fn ignoring_and_taking_back() {
    let port = free_port();
    let (me, ali) = (Laptop::new(2, "Sam", port, None), Laptop::new(3, "Ali", port, Some(4)));
    me.listen();
    ali.listen();
    me.pairing.ask(me.found(3, "Ali"));
    me.pairing.knock();
    ali.pairing.ignore();
    assert!(me.pairing.knock());
    assert_eq!(me.pairing.declined().as_deref(), Some("n3"));
    me.pairing.ask(me.found(3, "Ali"));
    me.pairing.knock();
    assert!(ali.pairing.request().is_none(), "asked again after Ignore");
    assert_eq!(ali.pairing.paired().unwrap().id, "n4");

    // Taken back: accepting later only asks us, it does not pair us.
    let sara = Laptop::new(4, "Sara", port, None);
    sara.listen();
    me.pairing.ask(me.found(4, "Sara"));
    me.pairing.knock();
    me.pairing.cancel();
    sara.pairing.accept();
    assert!(!sara.pairing.knock());
    assert!(me.pairing.paired().is_none() && sara.pairing.paired().is_none());
    assert_eq!(me.pairing.request().unwrap().name, "Sara");
}

#[test]
fn waiting_files_stay_with_their_laptop_after_a_change() {
    let port = free_port();
    let me = Laptop::new(2, "Sam", port, Some(3));
    me.listen();
    me.drop_file("for ali.txt");
    let sara = Laptop::new(4, "Sara", port, None);
    sara.listen();
    me.pairing.ask(me.found(4, "Sara"));
    me.pairing.knock();
    sara.pairing.accept();
    assert!(sara.pairing.knock());
    me.drop_file("for sara.txt");
    // Ali comes back, and still thinks we are paired.
    let ali = Laptop::new(3, "Ali", port, Some(2));
    ali.listen();
    me.tick();
    until("Sara gets hers", || sara.has("Sam", "for sara.txt"));
    pause();
    assert!(!sara.has("Sam", "for ali.txt"));
    assert_eq!(me.item("for ali.txt").state, State::Waiting);
    assert!(ali.untouched());
    assert_eq!(ali.pairing.check(NOW), Link::LetGo);

    me.pairing.ask(me.found(3, "Ali"));
    assert!(me.pairing.knock());
    me.tick();
    until("Ali gets his", || ali.has("Sam", "for ali.txt"));
    assert_eq!(std::fs::read_dir(sara.root.join("in/From Sam")).unwrap().count(), 1);
}

#[test]
fn an_address_given_to_another_laptop_is_not_trusted() {
    let port = free_port();
    let moved = Arc::new(AtomicBool::new(false));
    let now = moved.clone();
    // Ali's laptop leaves the network, and a new one gets its old address.
    let me = Laptop::knowing(2, "Sam", port, Some(3), move || {
        if now.load(Ordering::Relaxed) { vec![Device { id: "new".into(), ..device(3) }] } else { vec![device(3)] }
    });
    let other = Laptop::new(3, "Ali", port, Some(2));
    other.listen();
    assert_eq!(me.pairing.check(NOW), Link::On);
    assert_eq!(me.pairing.who(ip(3)), Who::Paired("n3".into()));
    moved.store(true, Ordering::Relaxed);
    assert_eq!(me.pairing.check(NOW), Link::Off);
    assert!(matches!(me.pairing.who(ip(3)), Who::Stranger(d) if d.id == "new"));
    assert_eq!(me.pairing.who(ip(5)), Who::Nobody);
}

#[test]
fn nothing_leaves_when_tailscale_is_off() {
    let port = free_port();
    let ali = Laptop::new(3, "Ali", port, Some(2));
    ali.listen();
    // Our Tailscale address does not exist on this computer.
    let line = Line { from: "100.127.9.9".parse().unwrap(), to: SocketAddr::new(ip(3), port) };
    assert!(matches!(send::ping(line), Err(Problem::Later(_))));
}

#[test]
fn a_laptop_known_by_address_becomes_known_by_id() {
    let port = free_port();
    let me = Laptop::new(2, "Sam", port, None);
    assert_eq!(me.pairing.behind("at:127.0.0.3", NOW).unwrap().id, "n3");
    assert!(me.pairing.behind("at:127.0.0.99", NOW).is_none() && me.pairing.behind("n3", NOW).is_none());
    assert!(matches!(me.pairing.pair(device(3), "\n\t ".into()), Answer::Asked));
    assert_eq!(me.pairing.request().unwrap().name, "laptop-3");
}

#[test]
fn a_flood_of_strangers_does_not_lock_our_laptop_out() {
    let port = free_port();
    let me = Laptop::new(2, "Sam", port, Some(3));
    me.listen();
    let ali = Laptop::new(3, "Ali", port, Some(2));
    let held: Vec<_> = (0..200).filter_map(|_| std::net::TcpStream::connect((ip(2), port)).ok()).collect();
    pause();
    let stranger = Line { from: ip(4), to: SocketAddr::new(ip(2), port) };
    assert!(send::ping(stranger).is_err());
    assert_eq!(ali.pairing.check(NOW), Link::On);
    ali.drop_file("in a crowd.txt");
    ali.tick();
    until("our file", || me.has("Ali", "in a crowd.txt"));
    drop(held);
    until("strangers can ask again", || send::ping(stranger).is_ok());
}

#[test]
fn names_cannot_hide_anything() {
    use edgetoss::wire::clean_name;
    assert_eq!(clean_name("  Ali\u{202E}\u{200B}\n "), "Ali");
    assert_eq!(clean_name("عبدالصبور"), "عبدالصبور");
    assert_eq!(clean_name(&"x".repeat(5000)).len(), 40);
}
