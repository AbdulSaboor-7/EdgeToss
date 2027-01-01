mod common;
use common::*;
use edgetoss::outbox::State;
use edgetoss::{receive::Event, risk, send, send::Line};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

fn zone(path: &Path) -> Option<String> {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    std::fs::read_to_string(stream).ok()
}

#[test]
fn knows_what_can_run() {
    for name in [
        "setup.exe", "A.EXE", "run.bat", "x.cmd", "x.ps1", "x.vbs", "x.js", "x.hta", "x.msi", "x.msix", "x.appinstaller", "x.jar", "x.py",
        "Chrome.lnk", "x.url", "x.scr", "x.reg", "x.rdp", "x.iso", "x.vhdx", "x.chm", "x.xll", "x.search-ms", "x.ppkg", "photo.jpg.exe", "x.wsb",
    ] {
        assert!(risk::runs(Path::new(name)) && risk::needs_mark(Path::new(name)), "{name}");
    }
    for name in ["a.zip", "a.7z", "a.rar", "a.tar.gz", "a.docm", "a.XLSM", "a.xlsb", "a.pptm", "a.doc", "a.xls", "a.ppt"] {
        assert!(!risk::runs(Path::new(name)) && risk::needs_mark(Path::new(name)), "{name}");
    }
    for name in ["a.docx", "a.xlsx", "a.pptx", "a.pdf", "a.jpg", "a.png", "a.mp4", "a.psd", "a.txt", "a.csv", "no ending", "a.b c", ".exe "] {
        assert!(!risk::runs(Path::new(name)) && !risk::needs_mark(Path::new(name)), "{name}");
    }
}

#[test]
fn risky_files_arrive_marked_also_inside_folders() {
    let port = free_port();
    let (me, ali) = (Laptop::new(2, "Sam", port, Some(3)), Laptop::new(3, "Ali", port, Some(2)));
    ali.listen();
    for name in ["Mix/tools/setup.exe", "Mix/macro.xlsm", "Mix/photos.zip", "Mix/report.docx", "Mix/cat.jpg", "empty.bat"] {
        me.file(name, if name.contains("empty") { b"" } else { b"content" });
    }
    me.outbox.add(vec![me.root.join("out/Mix"), me.root.join("out/empty.bat")], false, "n3", "Ali");
    me.tick();
    until("arrived", || me.outbox.items()[0].state == State::Saved);
    let at = ali.root.join("in/From Sam");
    for name in ["Mix/tools/setup.exe", "Mix/macro.xlsm", "Mix/photos.zip", "empty.bat"] {
        assert!(zone(&at.join(name)).is_some_and(|z| z.contains("ZoneId=3")), "{name}");
    }
    for name in ["Mix/report.docx", "Mix/cat.jpg"] {
        assert!(zone(&at.join(name)).is_none(), "{name}");
    }
    assert_eq!(std::fs::read(at.join("Mix/tools/setup.exe")).unwrap(), b"content");
}

#[test]
fn a_disk_without_marks_still_gets_the_file() {
    let port = free_port();
    let (me, mut ali) = (Laptop::new(2, "Sam", port, Some(3)), Laptop::new(3, "Ali", port, Some(2)));
    Arc::get_mut(&mut ali.inbox).unwrap().mark = |_| Err(std::io::Error::other("not on this disk"));
    ali.listen();
    let line = Line { from: ip(2), to: SocketAddr::new(ip(3), port) };
    send::send(line, "00112233aabbccdd", "Sam", &[me.file("setup.exe", b"content")], |_, _| true).unwrap();
    assert!(ali.has("Sam", "setup.exe") && zone(&ali.root.join("in/From Sam/setup.exe")).is_none());
    assert!(ali.events.lock().unwrap().iter().any(|e| matches!(e, Event::Arrived(_))));
}
