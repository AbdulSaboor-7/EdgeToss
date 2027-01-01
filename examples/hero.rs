//! Paints the two moments in docs/hero.png. docs/hero.py adds the desktops.
use edgetoss::scene::*;

fn main() {
    let out = std::env::args().nth(1).expect("folder");
    let zoom = 3.0;
    let painter = Painter::new().unwrap();
    let canvas = Canvas::new(zoom).unwrap();
    let base = Scene {
        out: 1.0, scale: 1.0, initial: "S".into(), online: true, ring: None, tick: 0.0, badge: 0, label: String::new(),
        label_in: 0.0, heading: String::new(), rows: vec![], choices: None, card_in: 0.0, hint: "Select files and press Ctrl + Alt + S".into(), hover: Hit::Nothing,
        dark: false, visible: (0.0, H),
    };
    let row = Row {
        title: "Winter lookbook".into(), note: "From Sam, just now".into(), tone: Tone::Quiet, incoming: true, unread: true,
        progress: None, action: Some(ICON_OPEN_FOLDER), letter: None, button: None,
    };
    let scenes = [
        Scene { initial: "A".into(), scale: 1.2, label: "Drop to send to Ali".into(), label_in: 1.0, dark: true, ..base },
        Scene { heading: String::new(), choices: None, badge: 1, card_in: 1.0, rows: vec![row], label: String::new(), initial: "S".into(), hint: "Select files and press Ctrl + Alt + S".into(), ..base },
    ];
    for (n, scene) in scenes.iter().enumerate() {
        painter.paint(scene, canvas.dc, zoom).unwrap();
        std::fs::write(format!("{out}/{}-{}x{}.bgra", n + 1, canvas.width, canvas.height), canvas.pixels()).unwrap();
    }
}
