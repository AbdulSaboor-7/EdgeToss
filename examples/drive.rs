//! Whole laptops on a pretend network, using the real program. Run it on an
//! invisible desktop with tests/hidden.ps1. Needs DRIVE_DIR, EDGETOSS_EXE and
//! TOSS_EXE (the released 0.1.0). Writes drive.log and pictures.
use edgetoss::scene::*;
use edgetoss::tailnet::{Device, Tailnet};
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

static LOG: Mutex<Option<fs::File>> = Mutex::new(None);

fn say(text: String) {
    writeln!(LOG.lock().unwrap().as_mut().unwrap(), "{text}").unwrap();
}

fn nap(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn until(what: &str, test: impl Fn() -> bool) -> Duration {
    let clock = Instant::now();
    while !test() {
        assert!(clock.elapsed().as_secs() < 40, "never happened: {what}");
        nap(20);
    }
    clock.elapsed()
}

fn run(program: &str, args: &[&str]) -> String {
    String::from_utf8_lossy(&Command::new(program).args(args).output().unwrap().stdout).trim().to_string()
}

struct Laptop {
    root: PathBuf,
    name: &'static str,
}

impl Laptop {
    fn new(dir: &Path, n: u8, name: &'static str, others: &[u8]) -> Laptop {
        let root = dir.join(format!("{}-{name}", std::process::id()));
        fs::create_dir_all(root.join("local")).unwrap();
        let device = |n: u8| Device { id: format!("n{n}"), ip: [127, 0, 0, n].into(), machine: format!("laptop-{n}"), online: true };
        let net = Tailnet { me: [127, 0, 0, n].into(), others: others.iter().map(|o| device(*o)).collect() };
        fs::write(root.join("tailnet.json"), serde_json::to_vec(&net).unwrap()).unwrap();
        Laptop { root, name }
    }
    fn home(&self) -> PathBuf {
        self.root.join("local").join("EdgeToss")
    }
    fn start(&self, args: &[&str]) {
        let mut c = Command::new(std::env::var("EDGETOSS_EXE").unwrap());
        c.env("EDGETOSS_TEST", &self.root).args(["--name", self.name]);
        if !args.is_empty() {
            c = Command::new(std::env::var("EDGETOSS_EXE").unwrap());
            c.env("EDGETOSS_TEST", &self.root).args(args);
        }
        assert!(c.status().unwrap().success());
    }
    fn send(&self, path: &Path) {
        self.start(&["--send", path.to_str().unwrap()]);
    }
    fn up(&self) -> Option<HWND> {
        unsafe { FindWindowW(w!("EdgeTossWindow"), &HSTRING::from(self.home().as_path())).ok() }
    }
    fn window(&self) -> HWND {
        until("a window", || self.up().is_some());
        self.up().unwrap()
    }
    fn post(&self, message: u32, w: usize, l: isize) {
        unsafe { PostMessageW(Some(self.window()), message, WPARAM(w), LPARAM(l)).unwrap() };
    }
    fn stop(&self) {
        self.post(WM_CLOSE, 0, 0);
        until("closing", || self.up().is_none());
        nap(300);
    }
    fn shot(&self, n: usize) {
        nap(700);
        self.post(WM_APP + 3, n, 0);
        nap(120);
    }
    /// Clicks a part of a card with this many rows, where the app draws it.
    fn click(&self, rows: usize, choices: bool, want: Hit) {
        let row = Row {
            title: String::new(), note: String::new(), tone: Tone::Quiet, incoming: true, unread: false, progress: None, action: None,
            letter: None, button: (!choices).then(|| "Pair".into()),
        };
        let scene = Scene {
            out: 1.0, scale: 1.0, initial: String::new(), online: true, ring: None, tick: 0.0, badge: 0, label: String::new(), label_in: 0.0,
            heading: "x".into(), rows: vec![row; rows], choices: choices.then(|| ["".into(), "".into()]), card_in: 1.0, hint: String::new(),
            hover: Hit::Nothing, dark: false, visible: (0.0, H),
        };
        let spots: Vec<(f32, f32)> = (0..H as i32)
            .flat_map(|y| (0..W as i32).map(move |x| (x as f32, y as f32)))
            .filter(|(x, y)| scene.hit(*x, *y) == want)
            .collect();
        let middle = |of: fn(&(f32, f32)) -> f32| spots.iter().map(of).sum::<f32>() / spots.len() as f32;
        let (x, y) = (middle(|s| s.0), middle(|s| s.1));
        let mut r = RECT::default();
        unsafe { GetClientRect(self.window(), &mut r).unwrap() };
        let zoom = r.right as f32 / W;
        let at = ((y * zoom) as isize) << 16 | (x * zoom) as isize;
        self.post(WM_LBUTTONDOWN, 1, at);
        self.post(WM_LBUTTONUP, 0, at);
    }
    fn json(&self, name: &str) -> Value {
        fs::read(self.home().join(name)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
    }
    fn paired(&self) -> String {
        self.json("settings.json")["paired"]["id"].as_str().unwrap_or_default().into()
    }
    fn got(&self, from: &str, name: &str) -> PathBuf {
        self.root.join("Downloads").join(format!("From {from}")).join(name)
    }
    fn key(&self) -> String {
        format!(r"HKCU\Software\EdgeTossTest\{}", self.root.file_name().unwrap().to_str().unwrap())
    }
    fn startup(&self) -> String {
        run("reg", &["query", &self.key()]).lines().filter(|l| l.contains("REG_SZ")).map(|l| l.trim().to_string()).collect::<Vec<_>>().join(" | ")
    }
}

fn together(dir: &Path) {
    let me = Laptop::new(dir, 2, "Sam", &[3, 4]);
    let ali = Laptop::new(dir, 3, "Ali", &[2, 4]);
    let sara = Laptop::new(dir, 4, "Sara", &[2, 3]);
    let file = |name: &str| {
        let path = me.root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, name).unwrap();
        path
    };
    me.start(&[]);
    me.window();
    say(format!("installed: {}, startup: {}", me.home().join("edgetoss.exe").exists(), me.startup().contains("EdgeToss")));
    me.send(&file("early.txt"));
    me.shot(1);
    ali.start(&[]);
    sara.start(&[]);
    nap(6000);
    me.shot(2);
    me.click(2, false, Hit::Action(0));
    nap(2500);
    me.shot(3);
    ali.shot(4);
    assert!(me.paired().is_empty() && ali.paired().is_empty(), "paired without asking");
    ali.click(1, true, Hit::Choice(1));
    until("paired", || me.paired() == "n3" && ali.paired() == "n2");
    me.shot(5);
    let took = until("the early file", || ali.got("Sam", "early.txt").exists());
    say(format!("paired by clicking; the early file came {took:?} later"));

    ali.stop();
    me.send(&file("secret.txt"));
    nap(17000);
    me.shot(6);
    assert!(!sara.root.join("Downloads").exists(), "Sara got something");
    assert_eq!(me.paired(), "n3");
    ali.start(&[]);
    let took = until("the waiting file", || ali.got("Sam", "secret.txt").exists());
    say(format!("Ali off for 17 s: Sara got nothing; Ali had it {took:?} after starting"));

    file("Pack/tools/setup.exe");
    file("Pack/readme.docx");
    me.send(&me.root.join("Pack"));
    until("the folder", || ali.got("Sam", "Pack/readme.docx").exists());
    let zone = |name: &str| fs::read_to_string(format!("{}:Zone.Identifier", ali.got("Sam", name).display())).is_ok();
    say(format!("marked: setup.exe {}, readme.docx {}", zone("Pack/tools/setup.exe"), zone("Pack/readme.docx")));
    ali.shot(7);

    let big = me.root.join("Big");
    fs::create_dir_all(&big).unwrap();
    for n in 0..3 {
        fs::write(big.join(format!("{n}.psd")), vec![n as u8; 500 << 20]).unwrap();
    }
    let clock = Instant::now();
    me.send(&big);
    until("the big folder", || ali.got("Sam", "Big/2.psd").exists());
    say(format!("1.5 GB folder in {:?}", clock.elapsed()));

    // Ali is off again, and the menu is used to move to Sara.
    ali.stop();
    me.send(&file("for ali.txt"));
    nap(15000);
    me.post(WM_RBUTTONUP, 0, 0);
    nap(700);
    for key in [0x28, 0x28, 0x0D] {
        me.post(WM_KEYDOWN, key, 0);
        nap(150);
    }
    nap(5000);
    me.shot(8);
    me.click(2, false, Hit::Action(1));
    nap(2500);
    sara.shot(9);
    sara.click(1, true, Hit::Choice(1));
    until("changed to Sara", || me.paired() == "n4" && sara.paired() == "n2");
    me.send(&file("for sara.txt"));
    until("Sara's file", || sara.got("Sam", "for sara.txt").exists());
    nap(1000);
    let waiting = me.json("outbox.json").as_array().unwrap().iter().find(|i| i["title"] == "for ali.txt").cloned().unwrap();
    say(format!("changed to Sara: 'for ali.txt' is {} for {}, Sara has it: {}", waiting["state"], waiting["to"], sara.got("Sam", "for ali.txt").exists()));

    sara.stop();
    let id = {
        let mut id = 0;
        unsafe { GetWindowThreadProcessId(me.window(), Some(&mut id)) };
        id
    };
    sara.start(&[]);
    nap(16000);
    let look = || run("powershell", &["-NoProfile", "-Command", &format!("$p=Get-Process -Id {id}; \"$([int]$p.TotalProcessorTime.TotalMilliseconds) ms, private $([math]::Round($p.PrivateMemorySize64/1MB,1)) MB, threads $($p.Threads.Count)\"")]);
    let before = look();
    nap(15000);
    say(format!("idle, connected: {before}\n  15 s later:    {}", look()));

    ali.start(&[]);
    ali.window();
    ali.start(&["--uninstall"]);
    until("uninstalled", || !ali.home().exists());
    say(format!("uninstalled: folder gone, startup [{}], received files kept: {}", ali.startup(), ali.got("Sam", "secret.txt").exists()));
    for laptop in [&me, &sara] {
        laptop.stop();
        run("reg", &["delete", &laptop.key(), "/f"]);
    }
    run("reg", &["delete", &ali.key(), "/f"]);
}

/// The released 0.1.0, with files waiting, updated to this version.
fn update(dir: &Path) {
    let me = Laptop::new(dir, 12, "Old", &[13]);
    let ali = Laptop::new(dir, 13, "AliB", &[12]);
    let old = me.root.join("local").join("Toss");
    fs::create_dir_all(&old).unwrap();
    fs::create_dir_all(ali.home()).unwrap();
    let paired = json!({ "name": "Ali", "paired": { "id": "n12", "name": "Old", "machine": "laptop-12" } });
    fs::write(ali.home().join("settings.json"), paired.to_string()).unwrap();
    let settings = json!({ "name": "Sam", "folder": me.root.join("Downloads"), "height": 0.4, "peer": "127.0.0.13:48677", "peer_name": "Ali" });
    fs::write(old.join("settings.json"), settings.to_string()).unwrap();
    fs::write(old.join("received.json"), r#"[{"id":"r1","from":"Ali","paths":["C:\\x.pdf"],"at":5,"opened":true}]"#).unwrap();
    let toss = || {
        let mut c = Command::new(std::env::var("TOSS_EXE").unwrap());
        c.env("LOCALAPPDATA", me.root.join("local")).env_remove("TOSS_HOME");
        c
    };
    let title = HSTRING::from(old.as_path());
    let old_up = || unsafe { FindWindowW(w!("TossWindow"), PCWSTR(title.as_ptr())).is_ok() };
    toss().status().unwrap();
    until("Toss 0.1.0", old_up);
    nap(500);
    let file = me.root.join("waiting since 0.1.0.txt");
    fs::write(&file, "hello").unwrap();
    toss().arg("--send").arg(&file).status().unwrap();
    until("queued in 0.1.0", || fs::read_to_string(old.join("outbox.json")).is_ok_and(|t| t.contains("waiting since")));
    run("reg", &["add", &me.key(), "/v", "Toss", "/d", "old", "/f"]);

    me.start(&["--nothing"]);
    me.window();
    say(format!("update: 0.1.0 still running {}, its folder exists {}, startup [{}]", old_up(), old.exists(), me.startup()));
    until("the old address becomes an ID", || me.paired() == "n13");
    let settings = me.json("settings.json");
    say(format!("  kept name {}, height {}, history {}", settings["name"], settings["height"], me.json("received.json").as_array().unwrap().len()));
    ali.start(&["--nothing"]);
    let took = until("the file from 0.1.0", || ali.got("Sam", "waiting since 0.1.0.txt").exists());
    say(format!("  the file waiting since 0.1.0 arrived {took:?} after the other laptop started, without pairing again"));
    for laptop in [&me, &ali] {
        laptop.stop();
        run("reg", &["delete", &laptop.key(), "/f"]);
    }
}

fn main() {
    let _ = unsafe { windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let dir = PathBuf::from(std::env::var("DRIVE_DIR").unwrap());
    *LOG.lock().unwrap() = Some(fs::File::create(dir.join("drive.log")).unwrap());
    let fail = dir.join("drive.log");
    std::panic::set_hook(Box::new(move |i| drop(fs::OpenOptions::new().append(true).open(&fail).map(|mut f| writeln!(f, "FAILED {i}")))));
    let other = dir.clone();
    let (script, proof) = (dir.join("Photos.cmd"), dir.join("proof.txt"));
    fs::write(&script, format!("@echo ran> \"{}\"", proof.display())).unwrap();
    let asked = unsafe { windows::Win32::System::Ole::OleInitialize(None) }.is_ok() && edgetoss::shell::open(&script);
    until("opening by exact item", || proof.exists());
    say(format!("opens the exact item: {asked}"));
    let updating = std::thread::spawn(move || update(&other));
    let all = std::panic::catch_unwind(|| together(&dir)).is_ok() & updating.join().is_ok();
    say(format!("END {}", if all { "all good" } else { "WITH FAILURES" }));
}
