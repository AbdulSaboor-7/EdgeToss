//! Two copies of the app talking to each other. Run it on an invisible desktop
//! with tests/hidden.ps1; it writes drive.log and pictures into DRIVE_DIR.
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, w};

fn nap(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

struct Side {
    home: PathBuf,
    name: &'static str,
    port: u16,
    other: u16,
}

impl Side {
    fn command(&self) -> Command {
        let mut c = Command::new(std::env::var("TOSS_EXE").unwrap());
        c.env("TOSS_HOME", &self.home)
            .env("TOSS_NAME", self.name)
            .env("TOSS_LISTEN", format!("127.0.0.1:{}", self.port))
            .env("TOSS_PEER", format!("127.0.0.1:{}", self.other));
        c
    }
    fn window(&self) -> HWND {
        for _ in 0..100 {
            if let Ok(w) = unsafe { FindWindowW(w!("TossWindow"), &HSTRING::from(self.home.as_path())) } {
                return w;
            }
            nap(50);
        }
        panic!("{} has no window", self.name);
    }
    fn send(&self, path: &Path) {
        self.command().arg("--send").arg(path).status().unwrap();
    }
    fn post(&self, message: u32, w: usize, l: isize) {
        unsafe { PostMessageW(Some(self.window()), message, WPARAM(w), LPARAM(l)).unwrap() };
    }
    fn shot(&self, n: usize) {
        self.post(WM_APP + 3, n, 0);
        nap(120);
    }
    fn click_circle(&self) {
        let mut r = RECT::default();
        unsafe { GetClientRect(self.window(), &mut r).unwrap() };
        let at = ((r.bottom / 2) << 16 | (r.right - 6)) as isize;
        self.post(WM_LBUTTONDOWN, 1, at);
        self.post(WM_LBUTTONUP, 0, at);
    }
}

fn main() {
    let dir = PathBuf::from(std::env::var("DRIVE_DIR").unwrap());
    let mut log = std::fs::File::create(dir.join("drive.log")).unwrap();
    let hook = dir.join("drive.log");
    std::panic::set_hook(Box::new(move |i| {
        drop(std::fs::OpenOptions::new().append(true).open(&hook).map(|mut f| writeln!(f, "FAILED {i}")))
    }));
    let a = Side { home: dir.join("a"), name: "Sam", port: 48701, other: 48702 };
    let b = Side { home: dir.join("b"), name: "Ali", port: 48702, other: 48701 };
    let got = |name: &str| b.home.join("Downloads/From Sam").join(name);
    let until = |what: &str, test: &dyn Fn() -> bool| {
        let clock = Instant::now();
        while !test() {
            assert!(clock.elapsed().as_secs() < 40, "never happened: {what}");
            nap(10);
        }
        clock.elapsed()
    };

    let note = dir.join("price list.txt");
    std::fs::write(&note, "hello").unwrap();
    let designs = dir.join("Winter lookbook");
    std::fs::create_dir_all(designs.join("inside")).unwrap();
    for n in 0..3 {
        std::fs::write(designs.join(format!("inside/{n}.psd")), vec![n as u8; 500 << 20]).unwrap();
    }

    let clock = Instant::now();
    let mut first: Child = a.command().spawn().unwrap();
    a.window();
    writeln!(log, "window after {:?}", clock.elapsed()).unwrap();
    nap(900);
    a.shot(0);
    let busy = |id: u32| {
        let script = format!("(Get-Process -Id {id}).TotalProcessorTime.TotalMilliseconds");
        String::from_utf8_lossy(&Command::new("powershell").args(["-NoProfile", "-Command", &script]).output().unwrap().stdout).trim().parse::<f64>().unwrap()
    };
    nap(8000);
    let before = busy(first.id());
    nap(6000);
    writeln!(log, "alone for 6 s, other side off: {} ms of processor time", busy(first.id()) - before).unwrap();
    a.send(&note);
    nap(700);
    a.shot(1);

    let mut second = b.command().spawn().unwrap();
    b.window();
    let took = until("waiting file goes by itself", &|| got("price list.txt").exists());
    writeln!(log, "waiting file arrived {took:?} after the other side started").unwrap();
    nap(600);
    a.shot(2);
    b.shot(3);

    let clock = Instant::now();
    a.send(&designs);
    nap(450);
    a.shot(4);
    b.shot(5);
    until("folder", &|| got("Winter lookbook/inside/2.psd").exists());
    writeln!(log, "1.5 GB folder in {:?}", clock.elapsed()).unwrap();
    nap(700);
    b.shot(6);
    a.send(&dir.join("not there.pdf"));
    nap(900);
    a.shot(7);
    nap(4000);
    b.click_circle();
    nap(700);
    b.shot(8);

    nap(9000);
    let ids = format!("{},{}", first.id(), second.id());
    let look = || {
        let script = format!("Get-Process -Id {ids} | ForEach-Object {{ \"cpu $($_.CPU) s, private $([int]($_.PrivateMemorySize64/1MB)) MB, working $([int]($_.WorkingSet64/1MB)) MB, threads $($_.Threads.Count)\" }}");
        String::from_utf8_lossy(&Command::new("powershell").args(["-NoProfile", "-Command", &script]).output().unwrap().stdout).into_owned()
    };
    writeln!(log, "idle start:\n{}", look()).unwrap();
    nap(10000);
    writeln!(log, "10 s later:\n{}", look()).unwrap();
    a.post(WM_CLOSE, 0, 0);
    b.post(WM_CLOSE, 0, 0);
    let clock = Instant::now();
    let mut done = false;
    while !done && clock.elapsed().as_secs() < 5 {
        done = first.try_wait().unwrap().is_some() && second.try_wait().unwrap().is_some();
        nap(50);
    }
    writeln!(log, "both closed: {done}").unwrap();
    if !done {
        let _ = (first.kill(), second.kill());
    }
    writeln!(log, "END").unwrap();
}
