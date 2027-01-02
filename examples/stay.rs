//! Two things that must stay true: the right-click menu stays in front, and a
//! card goes away by itself. Run on an invisible desktop, like drive.rs.
use edgetoss::scene::{H, W};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, w};

fn nap(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn main() {
    let _ = unsafe { windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let root = PathBuf::from(std::env::var("DRIVE_DIR").unwrap()).join(format!("{}-stay", std::process::id()));
    let home = root.join("local").join("EdgeToss");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(root.join("tailnet.json"), r#"{"me":"127.0.0.42","others":[]}"#).unwrap();
    let mut log = String::new();
    Command::new(std::env::var("EDGETOSS_EXE").unwrap()).env("EDGETOSS_TEST", &root).status().unwrap();
    let find = || unsafe { FindWindowW(w!("EdgeTossWindow"), &HSTRING::from(home.as_path())).ok() };
    (0..100).any(|_| find().is_some() || { nap(50); false });
    let window = find().expect("a window");
    let post = |message: u32, w: usize, l: isize| unsafe { PostMessageW(Some(window), message, WPARAM(w), LPARAM(l)).unwrap() };
    let mut area = RECT::default();
    nap(9500); // The first message is gone by then.
    unsafe { GetClientRect(window, &mut area).unwrap() };
    let zoom = area.right as f32 / W;
    let circle = ((H / 2.0 * zoom) as isize) << 16 | (area.right - 6) as isize;
    // Is there a card left of the circle, in the picture on screen?
    let card = |n: usize| {
        post(WM_APP + 3, n, 0);
        let path = root.join(format!("shot-{n}-{}x{}.bgra", area.right, area.bottom));
        let whole = (area.right * area.bottom * 4) as usize;
        let ready = || std::fs::read(&path).ok().filter(|p| p.len() == whole);
        let picture = (0..50).find_map(|_| ready().or_else(|| { nap(50); None })).expect("a picture");
        let at = (H / 2.0 * zoom) as usize * area.right as usize + (150.0 * zoom) as usize;
        picture[at * 4 + 3] > 128
    };
    let click = || {
        post(WM_LBUTTONDOWN, 1, circle);
        post(WM_LBUTTONUP, 0, circle);
        nap(900);
    };

    click();
    let opened = card(1);
    post(0x02A3, 0, 0); // The mouse leaves.
    nap(3500);
    log += &format!("card: opens {opened}, still there 3.5 s after the mouse left {}\n", card(2));
    if card(3) {
        click();
    }
    click();
    log += &format!("card: opens again with one click {}\n", card(4));

    post(WM_RBUTTONUP, 0, 0);
    nap(600);
    let menu = || unsafe { FindWindowW(w!("#32768"), None).ok().filter(|m| IsWindowVisible(*m).as_bool()) };
    let in_front = || {
        let Some(menu) = menu() else { return "no menu" };
        let mut above = unsafe { GetWindow(window, GW_HWNDPREV) };
        while let Ok(w) = above {
            if w == menu {
                return "in front";
            }
            above = unsafe { GetWindow(w, GW_HWNDPREV) };
        }
        "BEHIND"
    };
    let first = in_front();
    let card_behind_menu = card(5);
    nap(6500);
    log += &format!("menu: {first} at first, {} after 7 s, card open at the same time {card_behind_menu}\n", in_front());
    post(WM_KEYDOWN, 0x1B, 0);
    nap(400);
    post(WM_CLOSE, 0, 0);
    nap(1200);
    log += &format!("closed: {}\n", find().is_none());
    std::fs::write(root.join("../stay.log"), log).unwrap();
}
