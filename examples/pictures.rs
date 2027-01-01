//! Paints each state to a raw picture, to look at without opening a window.
use edgetoss::scene::*;

fn row(title: &str, note: &str, tone: Tone, incoming: bool) -> Row {
    Row { title: title.into(), note: note.into(), tone, incoming, unread: false, progress: None, action: Some(ICON_OPEN_FOLDER), letter: None, button: None }
}

fn main() {
    let out = std::env::args().nth(1).expect("folder");
    let painter = Painter::new().unwrap();
    let canvas = Canvas::new(1.5).unwrap();
    let base = |dark| Scene {
        out: 1.0, scale: 1.0, initial: "A".into(), online: true, ring: None, tick: 0.0, badge: 0, label: String::new(),
        label_in: 0.0, heading: String::new(), rows: vec![], choices: None, card_in: 0.0, hint: "Select files and press Ctrl + Alt + S".into(), hover: Hit::Nothing,
        dark, visible: (0.0, H),
    };
    let list = || {
        vec![
            Row { unread: true, ..row("Winter lookbook", "From Ali, just now", Tone::Quiet, true) },
            Row { progress: Some(0.62), action: Some(ICON_CANCEL), ..row("product-video-final-final-v3-export.mp4", "62%, 14 MB/s", Tone::Quiet, false) },
            Row { action: Some(ICON_CANCEL), ..row("price list.xlsx", "Waiting for Ali's laptop", Tone::Quiet, false) },
            row("invoice.pdf", "Saved on Ali's laptop", Tone::Good, false),
            Row { action: Some(ICON_CANCEL), ..row("backup.zip", "Ali's disk is full", Tone::Bad, false) },
        ]
    };
    let scenes = [
        Scene { out: 0.0, ..base(false) },
        Scene { scale: 1.18, label: "Drop to send to Ali".into(), label_in: 1.0, ..base(false) },
        Scene { ring: Some(0.62), label: "Sending Designs, 62%".into(), label_in: 1.0, ..base(true) },
        Scene { tick: 1.0, label: "Saved on Ali's laptop".into(), label_in: 1.0, ..base(false) },
        Scene { badge: 1, rows: list(), card_in: 1.0, hover: Hit::Action(0), ..base(false) },
        Scene { online: false, rows: list(), card_in: 1.0, hover: Hit::Row(1), ..base(true) },
    ];
    for (n, scene) in scenes.iter().enumerate() {
        painter.paint(scene, canvas.dc, 1.5).unwrap();
        std::fs::write(format!("{out}/{n}-{}x{}.bgra", canvas.width, canvas.height), canvas.pixels()).unwrap();
    }
    let clock = std::time::Instant::now();
    for _ in 0..200 {
        painter.paint(&scenes[4], canvas.dc, 1.5).unwrap();
    }
    println!("fullest picture: {:?} each", clock.elapsed() / 200);
}
