//! The circle on the edge of the screen, and everything you can do with it.
#![windows_subsystem = "windows"]
mod net;
mod setup;

use net::Shared;
use setup::Config;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use edgetoss::outbox::{Item, State};
use edgetoss::pairing::{Link, Paired};
use edgetoss::receive::{Arrival, now};
use edgetoss::scene::*;
use edgetoss::tailnet::Found;
use edgetoss::{risk, send, shell};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::*;
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Ref, Result, implement, w};

pub const WM_NEWS: u32 = WM_APP + 1;
const WM_DRAG_SEEN: u32 = WM_APP + 2;
const WM_SHOT: u32 = WM_APP + 3;
const SLOW: usize = 1;
const QUICK: usize = 2;
const ROWS: usize = 6;
pub const SEND_FILES: usize = 0x544F5353;

struct Spring {
    at: f32,
    speed: f32,
    to: f32,
}

impl Spring {
    fn new(at: f32) -> Self {
        Spring { at, speed: 0.0, to: at }
    }
    /// Quick, with a small overshoot.
    fn step(&mut self, time: f32, calm: bool) -> bool {
        if calm {
            (self.at, self.speed) = (self.to, 0.0);
            return false;
        }
        let mut left = time.min(0.05);
        while left > 0.0 {
            let t = left.min(0.004);
            self.speed += ((self.to - self.at) * 420.0 - self.speed * 29.0) * t;
            self.at += self.speed * t;
            left -= t;
        }
        if (self.to - self.at).abs() < 0.002 && self.speed.abs() < 0.02 {
            (self.at, self.speed) = (self.to, 0.0);
        }
        self.at != self.to
    }
}

#[derive(Clone)]
enum Thing {
    Out(Item),
    In(Arrival),
    Coming { from: String, title: String, done: u64, total: u64, id: String },
    /// The laptop we are paired with.
    Ours(Paired),
    Laptop(Found),
}

#[derive(Clone, PartialEq)]
enum Card {
    Closed,
    Recent,
    /// Just these arrivals, shown the moment they land.
    New(Vec<String>),
    /// Laptops to pair with.
    Choose,
    /// Another laptop asks to pair.
    Asked,
}

/// What to do once the app state is no longer borrowed: these can run their
/// own message loop, which calls back into the window.
enum After {
    Nothing,
    DragOut(Vec<PathBuf>),
    Menu,
    Open(Arrival),
    Reveal(Vec<PathBuf>),
}

struct App {
    window: HWND,
    shared: Arc<Shared>,
    config: Config,
    painter: Painter,
    canvas: Canvas,
    zoom: f32,
    origin: POINT,
    visible: (f32, f32),
    screen: RECT,
    out: Spring,
    scale: Spring,
    label_in: Spring,
    card_in: Spring,
    tick: Spring,
    label: String,
    heading: String,
    message: Option<(String, Instant)>,
    tick_until: Instant,
    card: Card,
    card_until: Instant,
    /// Opened with a click, so a click elsewhere closes it again.
    by_hand: bool,
    /// The right-click menu is open.
    menu: bool,
    things: Vec<Thing>,
    hover: Hit,
    inside: bool,
    press: Option<(Hit, POINT, f32)>,
    moving: bool,
    drag: Option<bool>,
    drag_seen: Option<Instant>,
    own_drag: bool,
    states: HashMap<String, State>,
    speeds: HashMap<String, (Instant, u64, f64)>,
    shortcut: bool,
    /// Who we belonged with, to notice when that changes.
    paired: Option<Paired>,
    /// The list to choose from has been offered once.
    offered: bool,
    /// The request that was shown last.
    asked: Option<String>,
    declined: Option<String>,
    hidden: bool,
    last: Instant,
    quick: bool,
}

thread_local!(static APP: RefCell<Option<App>> = const { RefCell::new(None) });

fn with<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|app| app.try_borrow_mut().ok().and_then(|mut app| app.as_mut().map(f)))
}

fn seconds(n: f32) -> Instant {
    Instant::now() + Duration::from_secs_f32(n)
}

/// Whether a mouse button went down since the last time this was asked.
fn clicked() -> bool {
    let down = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(key.0 as i32) } != 0;
    down(VK_LBUTTON) | down(VK_RBUTTON)
}

fn ago(at: u64) -> String {
    match now().saturating_sub(at) {
        0..60 => "just now".into(),
        s @ 60..3600 => format!("{} min ago", s / 60),
        s @ 3600..86400 => format!("{} h ago", s / 3600),
        s @ 86400..172800 => format!("{} day ago", s / 86400),
        s => format!("{} days ago", s / 86400),
    }
}

fn percent(done: u64, total: u64) -> f32 {
    if total == 0 { 0.0 } else { done as f32 / total as f32 }
}

impl App {
    fn who(&self) -> String {
        self.shared.pairing().paired().map(|p| p.name).unwrap_or_default()
    }

    fn online(&self) -> bool {
        *self.shared.link.lock().unwrap() == Link::On
    }

    fn say(&mut self, text: String, time: f32) {
        self.message = Some((text, seconds(time)));
    }

    fn show(&mut self, card: Card, time: f32) {
        self.card = card;
        self.card_until = seconds(time);
        self.by_hand = false;
        self.message = None;
        let choosing = self.card == Card::Choose;
        if self.shared.choosing.swap(choosing, Ordering::Relaxed) != choosing && choosing {
            self.shared.hurry();
        }
    }

    fn show_by_hand(&mut self, card: Card, time: f32) {
        self.show(card, time);
        self.by_hand = true;
        clicked(); // Forget the click that opened it.
    }

    /// The mouse is gone: a card does not stay long after that.
    fn left(&mut self) {
        self.inside = false;
        self.hover = Hit::Nothing;
        let asking = self.shared.pairing().asking().is_some();
        let stay = match self.card {
            Card::Asked => return,
            Card::Choose if asking => 10.0,
            Card::Choose if !self.by_hand => 5.0,
            Card::Choose => 2.0,
            _ => 1.2,
        };
        self.card_until = self.card_until.min(seconds(stay)).max(seconds(0.6));
    }

    /// While a card is open: has the mouse gone, or clicked something else?
    fn watch_mouse(&mut self) {
        if self.inside && self.press.is_none() {
            let mut at = POINT::default();
            if unsafe { GetCursorPos(&mut at).is_ok() && WindowFromPoint(at) != self.window } {
                self.left();
            }
        }
        if clicked() && self.by_hand && !self.inside && matches!(self.card, Card::Recent | Card::Choose) {
            self.card = Card::Closed;
        }
    }

    /// Pairing: what is new, and what should be on screen because of it.
    fn pairing_news(&mut self) {
        let pairing = self.shared.pairing().clone();
        let paired = pairing.paired();
        let id = |p: &Option<Paired>| p.as_ref().map(|p| p.id.clone());
        if id(&paired) != id(&self.paired) {
            // Not when 0.1.0 only knew the address of the same laptop.
            if let (Some(now), false) = (&paired, self.paired.as_ref().is_some_and(|p| p.id.starts_with("at:"))) {
                self.card = Card::Closed;
                self.tick_until = seconds(3.0);
                self.say(format!("Paired with {}", now.name), 3.0);
            }
        }
        self.paired = paired;
        match pairing.request() {
            Some(who) if self.asked.as_ref() != Some(&who.device.id) => {
                self.asked = Some(who.device.id);
                self.show(Card::Asked, 120.0);
            }
            None => {
                self.asked = None;
                if self.card == Card::Asked {
                    self.card = Card::Closed;
                }
            }
            _ => {}
        }
        let declined = pairing.declined();
        if declined != self.declined && self.card == Card::Closed {
            let found = self.shared.found.lock().unwrap();
            let name = found.iter().find(|f| Some(&f.device.id) == declined.as_ref()).map(|f| f.name.clone());
            drop(found);
            if let Some(name) = name {
                self.say(format!("{name} did not accept"), 4.0);
            }
        }
        self.declined = declined;
        if self.paired.is_none() && !self.offered && !self.shared.found.lock().unwrap().is_empty() && self.card == Card::Closed {
            self.offered = true;
            self.show(Card::Choose, 120.0);
        }
    }

    fn send(&mut self, files: Vec<PathBuf>, ours: bool) {
        if files.is_empty() {
            return;
        }
        let Some(to) = self.shared.pairing().paired() else {
            // It goes to whoever is chosen now.
            self.shared.outbox().add(files, ours, "", "");
            self.show(Card::Choose, 60.0);
            return;
        };
        if !self.online() {
            self.say(format!("{} is offline. It sends by itself later", to.name), 4.0);
        }
        self.shared.outbox().add(files, ours, &to.id, &to.name);
    }

    fn shortcut(&mut self) {
        match shell::selected() {
            Some(files) if files.is_empty() => self.say("Select a file first".into(), 2.5),
            Some(files) => self.send(files, false),
            None => match shell::copied(self.window, &self.config.home.join("pictures")) {
                shell::Copied::Files(files) => self.send(files, false),
                shell::Copied::Picture(file) => self.send(vec![file], true),
                shell::Copied::Nothing => self.say("Select or copy a file first".into(), 2.5),
            },
        }
        self.refresh();
    }

    /// Something changed in the background: work out what is worth saying.
    fn news(&mut self) {
        self.pairing_news();
        for item in self.shared.outbox().items() {
            let before = self.states.insert(item.id.clone(), item.state.clone());
            if before.as_ref() == Some(&item.state) {
                continue;
            }
            let who = item.to_name.clone();
            match &item.state {
                State::Saved => {
                    self.tick_until = seconds(2.4);
                    self.say(format!("Saved on {who}'s laptop"), 2.4);
                }
                State::Opened => self.say(format!("{who} opened {}", item.title), 3.0),
                State::Stuck(_) => {
                    self.tick_until = Instant::now();
                    self.show(Card::Recent, 8.0);
                }
                State::Sending => {
                    self.tick_until = Instant::now();
                    self.say(format!("Sending {}", item.title), 2.5)
                }
                _ => {}
            }
        }
        let fresh: Vec<String> = self.shared.fresh.lock().unwrap().drain(..).collect();
        if !fresh.is_empty() {
            self.message = None;
            let mut ids = if let Card::New(old) = &self.card { old.clone() } else { vec![] };
            ids.extend(fresh);
            self.by_hand = false;
            self.card = Card::New(ids);
            self.card_until = seconds(12.0);
        }
        self.refresh();
    }

    fn speed(&mut self, id: &str, done: u64) -> String {
        let entry = self.speeds.entry(id.into()).or_insert((Instant::now(), done, 0.0));
        let time = entry.0.elapsed().as_secs_f64();
        if time > 0.5 {
            let speed = done.saturating_sub(entry.1) as f64 / time;
            *entry = (Instant::now(), done, if entry.2 == 0.0 { speed } else { entry.2 * 0.6 + speed * 0.4 });
        }
        match entry.2 {
            s if s >= 1e6 => format!(", {:.0} MB/s", s / 1e6),
            s if s >= 1e3 => format!(", {:.0} KB/s", s / 1e3),
            _ => String::new(),
        }
    }

    fn row(&mut self, thing: &Thing) -> Row {
        let row = Row {
            title: String::new(), note: String::new(), tone: Tone::Quiet, incoming: false, unread: false, progress: None,
            action: Some(ICON_OPEN_FOLDER), letter: None, button: None,
        };
        let first = |name: &str| name.chars().next().map(|c| c.to_uppercase().to_string());
        let pairing = self.shared.pairing().clone();
        match thing {
            Thing::Ours(p) => {
                let gone = *self.shared.link.lock().unwrap() == Link::LetGo;
                let asking = pairing.asking().is_some_and(|a| a.device.id == p.id);
                let row = Row { title: p.name.clone(), letter: first(&p.name), incoming: true, ..row };
                match (gone, asking) {
                    (true, true) => Row { note: format!("Waiting for {} to accept", p.name), action: Some(ICON_CANCEL), ..row },
                    (true, false) => Row { note: "No longer paired with you".into(), button: Some("Pair".into()), ..row },
                    _ => Row { note: "Paired now".into(), action: Some(ICON_DONE), ..row },
                }
            }
            Thing::Laptop(f) => {
                let id = Some(&f.device.id);
                let row = Row { title: f.name.clone(), letter: first(&f.name), incoming: true, ..row };
                if self.card == Card::Asked {
                    Row { note: f.device.machine.clone(), action: None, ..row }
                } else if pairing.asking().as_ref().map(|a| &a.device.id) == id {
                    Row { note: format!("Waiting for {} to accept", f.name), action: Some(ICON_CANCEL), ..row }
                } else if pairing.declined().as_ref() == id {
                    Row { note: format!("{} did not accept", f.name), button: Some("Pair".into()), ..row }
                } else {
                    Row { note: f.device.machine.clone(), button: Some("Pair".into()), ..row }
                }
            }
            Thing::Coming { from, title, done, total, id } => {
                let part = percent(*done, *total);
                let note = format!("From {from}, {:.0}%{}", part * 100.0, self.speed(id, *done));
                Row { title: title.clone(), note, incoming: true, progress: Some(part), action: None, ..row }
            }
            Thing::In(a) => {
                let name = |p: &PathBuf| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let more = if a.paths.len() > 1 { format!(" and {} more", a.paths.len() - 1) } else { String::new() };
                let title = a.paths.first().map(name).unwrap_or_default() + &more;
                Row { title, note: format!("From {}, {}", a.from, ago(a.at)), incoming: true, unread: !a.opened, ..row }
            }
            Thing::Out(i) => {
                let title = i.title.clone();
                let who = if i.to_name.is_empty() { "the other".to_string() } else { format!("{}'s", i.to_name) };
                match &i.state {
                    State::Waiting => {
                        let note = if i.to.is_empty() {
                            "Waiting until you pair".into()
                        } else if pairing.paired().is_some_and(|p| p.id != i.to && !i.to.starts_with("at:")) {
                            format!("Waiting for {}, not paired now", i.to_name)
                        } else {
                            format!("Waiting for {who} laptop")
                        };
                        Row { title, note, action: Some(ICON_CANCEL), ..row }
                    }
                    State::Sending => {
                        let part = percent(i.done, i.total);
                        let note = format!("{:.0}%{}", part * 100.0, self.speed(&i.id, i.done));
                        Row { title, note, progress: Some(part), action: Some(ICON_CANCEL), ..row }
                    }
                    State::Saved => {
                        Row { title, note: format!("Saved on {who} laptop, {}", ago(i.at)), tone: Tone::Good, ..row }
                    }
                    State::Opened => Row { title, note: format!("Opened, sent {}", ago(i.at)), tone: Tone::Good, ..row },
                    State::Stuck(why) => {
                        Row { title, note: format!("Click to retry. {why}"), tone: Tone::Bad, action: Some(ICON_CANCEL), ..row }
                    }
                }
            }
        }
    }

    fn collect(&self) -> Vec<Thing> {
        let pairing = self.shared.pairing();
        if self.card == Card::Asked {
            return pairing.request().map(Thing::Laptop).into_iter().collect();
        }
        if self.card == Card::Choose {
            let (paired, asking) = (pairing.paired(), pairing.asking());
            let mut found = self.shared.found.lock().unwrap().clone();
            // Keep the one we are asking in the list if it stops answering.
            found.extend(asking.filter(|a| !found.iter().any(|f| f.device.id == a.device.id)));
            found.retain(|f| paired.as_ref().is_none_or(|p| p.id != f.device.id));
            return paired.map(Thing::Ours).into_iter().chain(found.into_iter().map(Thing::Laptop)).take(ROWS).collect();
        }
        let arrivals = self.shared.inbox().arrivals();
        if let Card::New(ids) = &self.card {
            return arrivals.into_iter().rev().filter(|a| ids.contains(&a.id)).take(ROWS).map(Thing::In).collect();
        }
        let mut things: Vec<(u64, Thing)> = self
            .shared
            .coming
            .lock()
            .unwrap()
            .iter()
            .map(|(id, c)| {
                let (from, title) = (c.from.clone(), c.title.clone());
                (u64::MAX, Thing::Coming { from, title, done: c.done, total: c.total, id: id.clone() })
            })
            .collect();
        things.extend(self.shared.outbox().items().into_iter().rev().map(|i| {
            let first = matches!(i.state, State::Waiting | State::Sending | State::Stuck(_));
            (if first { u64::MAX - 1 } else { i.at }, Thing::Out(i))
        }));
        things.extend(arrivals.into_iter().rev().take(ROWS).map(|a| (a.at, Thing::In(a))));
        things.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        things.into_iter().take(ROWS).map(|(_, t)| t).collect()
    }

    /// Everything moving right now, both ways, as one number.
    fn ring(&self) -> Option<f32> {
        let (mut done, mut total) = (0, 0);
        for c in self.shared.coming.lock().unwrap().values() {
            done += c.done;
            total += c.total.max(1);
        }
        for i in self.shared.outbox().items().iter().filter(|i| i.state == State::Sending) {
            done += i.done;
            total += i.total.max(1);
        }
        (total > 0).then(|| percent(done, total))
    }

    /// Sets where everything should go. The springs take it there.
    fn refresh(&mut self) {
        let clock = Instant::now();
        if self.card != Card::Closed && clock > self.card_until && !self.inside {
            self.card = Card::Closed;
        }
        self.shared.choosing.store(self.card == Card::Choose, Ordering::Relaxed);
        if self.message.as_ref().is_some_and(|m| clock > m.1) {
            self.message = None;
        }
        // The drag ended somewhere else without telling us.
        if self.drag_seen.is_some() && self.drag.is_none() && unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } >= 0 {
            self.drag_seen = None;
        }
        let open = self.card != Card::Closed;
        let ring = self.ring();
        let over = self.drag == Some(true);
        let on_bubble = self.hover == Hit::Bubble && self.inside;
        let tick = clock < self.tick_until;
        let out = open || self.menu || ring.is_some() || over || on_bubble || tick || self.message.is_some() || self.drag_seen.is_some();
        self.out.to = out as u8 as f32;
        self.scale.to = if over { 1.2 } else if on_bubble { 1.08 } else { 1.0 };
        self.tick.to = tick as u8 as f32;
        self.card_in.to = open as u8 as f32;

        let who = self.who();
        let label = if over {
            Some(if who.is_empty() { "Drop to send".into() } else { format!("Drop to send to {who}") })
        } else if open {
            None
        } else if let Some((text, _)) = &self.message {
            Some(text.clone())
        } else if on_bubble {
            Some(match ring {
                _ if self.shared.pairing().request().is_some() => "Someone wants to pair".into(),
                _ if who.is_empty() => "Click to pair".into(),
                Some(part) => format!("{who}, {:.0}%", part * 100.0),
                None if self.online() => who,
                None if *self.shared.link.lock().unwrap() == Link::LetGo => format!("{who}, no longer paired with you"),
                None => format!("{who}, offline"),
            })
        } else {
            None
        };
        self.label_in.to = label.is_some() as u8 as f32;
        if let Some(label) = label {
            self.label = label;
        }
        if open {
            self.things = self.collect();
        }
        let quick = open || self.menu || tick || self.message.is_some() || self.drag_seen.is_some();
        if quick != self.quick {
            self.quick = quick;
            unsafe {
                if quick {
                    SetTimer(Some(self.window), QUICK, 200, None);
                } else {
                    let _ = KillTimer(Some(self.window), QUICK);
                }
            }
        }
    }

    fn scene(&mut self) -> Scene {
        let things = self.things.clone();
        let rows = if self.card_in.at > 0.01 { things.iter().map(|t| self.row(t)).collect() } else { vec![] };
        let (name, waiting) = (self.who(), |to: &str| {
            self.shared.outbox().items().iter().filter(|i| i.to == to && i.state == State::Waiting).count()
        });
        let paired = self.paired.as_ref().map(|p| p.id.as_str());
        let choices = (self.card == Card::Asked && !rows.is_empty()).then(|| ["Ignore".to_string(), "Accept".to_string()]);
        let heading = match &self.card {
            Card::Asked => things.first().map(|t| if let Thing::Laptop(f) = t { format!("{} wants to pair", f.name) } else { String::new() }),
            Card::Choose if paired.is_some() => Some("Change laptop".into()),
            Card::Choose => Some(["Looking for laptops", "Pair with this laptop?", "Which laptop?"][things.len().min(2)].into()),
            _ => None,
        };
        // While a card slides away it keeps what it said.
        if self.card != Card::Closed {
            self.heading = heading.unwrap_or_default();
        }
        let hint = match (&self.card, self.shortcut) {
            (Card::Asked, _) if paired.is_some() => format!("This replaces {name}."),
            (Card::Asked, _) => "You can then send files to each other.".into(),
            (Card::Choose, _) if things.is_empty() => "Start EdgeToss on the other laptop.".into(),
            (Card::Choose, _) => match paired.map_or(0, waiting) {
                0 => "They must accept on that laptop.".into(),
                1 => format!("1 file stays waiting for {name}."),
                n => format!("{n} files stay waiting for {name}."),
            },
            (_, true) => format!("Select files and press Ctrl + Alt + {}", self.config.shortcut),
            _ => "Drag files onto the circle to send".into(),
        };
        let asked = self.shared.pairing().request().is_some() as usize;
        let badge = self.shared.inbox().arrivals().iter().filter(|a| !a.opened).count() + asked;
        Scene {
            out: self.out.at,
            scale: self.scale.at,
            initial: self.who().chars().next().map_or("?".into(), |c| c.to_uppercase().to_string()),
            online: self.online(),
            ring: self.ring(),
            tick: self.tick.at,
            badge,
            label: self.label.clone(),
            label_in: self.label_in.at,
            heading: self.heading.clone(),
            rows,
            choices,
            card_in: self.card_in.at,
            hint,
            hover: if self.inside { self.hover } else { Hit::Nothing },
            dark: self.config.dark,
            visible: self.visible,
        }
    }

    fn place(&mut self) {
        unsafe {
            let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(monitor, &mut info);
            let (mut dpi, mut dpi_y) = (96, 96);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
            let zoom = dpi as f32 / 96.0;
            if zoom != self.zoom
                && let Ok(canvas) = Canvas::new(zoom)
            {
                (self.canvas, self.zoom) = (canvas, zoom);
            }
            let work = info.rcWork;
            let middle = work.top as f32 + (work.bottom - work.top) as f32 * self.config.height.clamp(0.06, 0.94);
            self.origin = POINT { x: work.right - self.canvas.width, y: (middle - H * self.zoom / 2.0) as i32 };
            let inside = |y: i32| (y - self.origin.y) as f32 / self.zoom;
            self.visible = (inside(work.top), inside(work.bottom));
            self.screen = info.rcMonitor;
        }
    }

    fn paint(&mut self) {
        let scene = self.scene();
        if self.painter.paint(&scene, self.canvas.dc, self.zoom).is_err() {
            // The drawing surface was lost, for example by a display change.
            if let Ok(painter) = Painter::new() {
                self.painter = painter;
            }
            return;
        }
        let size = SIZE { cx: self.canvas.width, cy: self.canvas.height };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
        unsafe {
            let _ = UpdateLayeredWindow(
                self.window, None, Some(&self.origin), Some(&size), Some(self.canvas.dc), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA,
            );
        }
    }

    /// Returns whether there is more movement to come.
    fn animate(&mut self) -> bool {
        let time = self.last.elapsed().as_secs_f32();
        self.last = Instant::now();
        let calm = self.config.calm;
        let mut moving = false;
        for spring in [&mut self.out, &mut self.scale, &mut self.label_in, &mut self.card_in, &mut self.tick] {
            moving |= spring.step(time, calm);
        }
        if !self.hidden {
            self.paint();
        }
        moving
    }

    /// Once every two seconds: hide behind games, and stay above new windows.
    fn housekeeping(&mut self) {
        let hide = shell::full_screen(&self.screen);
        unsafe {
            let back = self.hidden && !hide;
            if hide != self.hidden {
                self.hidden = hide;
                let _ = ShowWindow(self.window, if hide { SW_HIDE } else { SW_SHOWNOACTIVATE });
            }
            // Only when it was really pushed down: doing it every time puts it
            // in front of open menus, its own included.
            let pushed = GetWindowLongW(self.window, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 == 0;
            if !hide && (pushed || back) && self.drag.is_none() && !self.menu {
                let _ = SetWindowPos(self.window, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }

    fn point(&self, l: LPARAM) -> (f32, f32) {
        let (x, y) = (l.0 as i16 as f32, (l.0 >> 16) as i16 as f32);
        (x / self.zoom, y / self.zoom)
    }

    fn mouse_move(&mut self, l: LPARAM) -> After {
        if !self.inside {
            self.inside = true;
            let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.window, dwHoverTime: 0 };
            unsafe { drop(TrackMouseEvent(&mut track)) };
        }
        let (x, y) = self.point(l);
        self.hover = self.scene_hit(x, y);
        if let Some((what, from, height)) = self.press {
            let mut at = POINT::default();
            unsafe { drop(GetCursorPos(&mut at)) };
            let far = (at.x - from.x).abs().max((at.y - from.y).abs()) as f32 > 5.0 * self.zoom;
            match what {
                Hit::Bubble if far || self.moving => {
                    self.moving = true;
                    let tall = (self.visible.1 - self.visible.0) * self.zoom;
                    self.config.height = (height + (at.y - from.y) as f32 / tall).clamp(0.06, 0.94);
                    self.place();
                }
                Hit::Row(n) if far => {
                    self.press = None;
                    let paths = match self.things.get(n) {
                        Some(Thing::In(a)) => a.paths.clone(),
                        Some(Thing::Out(i)) => i.paths.clone(),
                        _ => vec![],
                    };
                    self.own_drag = true;
                    return After::DragOut(paths.into_iter().filter(|p| p.exists()).collect());
                }
                _ => {}
            }
        }
        self.refresh();
        After::Nothing
    }

    fn scene_hit(&mut self, x: f32, y: f32) -> Hit {
        self.scene().hit(x, y)
    }

    fn mouse_down(&mut self, l: LPARAM) {
        let (x, y) = self.point(l);
        let mut at = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut at);
            SetCapture(self.window);
        }
        self.moving = false;
        self.press = Some((self.scene_hit(x, y), at, self.config.height));
    }

    fn mouse_up(&mut self, l: LPARAM) -> After {
        unsafe { drop(ReleaseCapture()) };
        let Some((pressed, ..)) = self.press.take() else { return After::Nothing };
        if std::mem::take(&mut self.moving) {
            let height = self.config.height;
            Config::change(&self.config.home, |c| c.height = height);
            return After::Nothing;
        }
        let (x, y) = self.point(l);
        if self.scene_hit(x, y) != pressed {
            return After::Nothing;
        }
        let mut after = After::Nothing;
        match pressed {
            Hit::Bubble => {
                let pairing = self.shared.pairing();
                let (card, time) = if pairing.request().is_some() {
                    (Card::Asked, 120.0)
                } else if pairing.paired().is_none() {
                    (Card::Choose, 60.0)
                } else {
                    (Card::Recent, 5.0)
                };
                self.show_by_hand(if self.card == card { Card::Closed } else { card }, time);
            }
            Hit::Row(n) => match self.things.get(n).cloned() {
                Some(Thing::In(a)) => after = After::Open(a),
                Some(Thing::Out(i)) if matches!(i.state, State::Stuck(_)) => self.shared.outbox().retry(&i.id),
                Some(Thing::Out(i)) => after = After::Reveal(i.paths),
                _ => {}
            },
            Hit::Choice(n) => {
                let pairing = self.shared.pairing().clone();
                if let Some(who) = pairing.request() {
                    self.card = Card::Closed;
                    if n == 1 {
                        pairing.accept();
                        self.say(format!("Pairing with {}", who.name), 6.0);
                    } else {
                        pairing.ignore();
                    }
                    self.shared.hurry();
                }
            }
            Hit::Action(n) => match self.things.get(n).cloned() {
                Some(Thing::Laptop(f)) if self.card == Card::Choose => self.ask(f),
                Some(Thing::Ours(p)) if *self.shared.link.lock().unwrap() == Link::LetGo => {
                    let found = self.shared.found.lock().unwrap().iter().find(|f| f.device.id == p.id).cloned();
                    if let Some(f) = found {
                        self.ask(f);
                    }
                }
                Some(Thing::In(a)) => {
                    self.opened(&a);
                    after = After::Reveal(a.paths);
                }
                Some(Thing::Out(i)) if matches!(i.state, State::Saved | State::Opened) => after = After::Reveal(i.paths),
                Some(Thing::Out(i)) => self.shared.outbox().remove(&i.id),
                _ => {}
            },
            _ => {}
        }
        self.refresh();
        after
    }

    /// The button next to a laptop: asks it, or takes the question back.
    fn ask(&mut self, who: Found) {
        let pairing = self.shared.pairing().clone();
        if pairing.asking().is_some_and(|a| a.device.id == who.device.id) {
            pairing.cancel();
        } else {
            pairing.ask(who);
        }
        self.card_until = seconds(30.0);
        self.shared.hurry();
    }

    fn opened(&mut self, arrival: &Arrival) {
        if arrival.opened {
            return;
        }
        self.shared.inbox().open(&arrival.id);
        let (pairing, id) = (self.shared.pairing().clone(), arrival.id.clone());
        if let Some(to) = pairing.paired().filter(|p| arrival.from_id.is_empty() || p.id == arrival.from_id) {
            std::thread::spawn(move || pairing.recent_line(&to.id).map(|line| send::opened(line, &id)));
        }
    }
}

fn finish(window: HWND, after: After) {
    match after {
        After::Nothing => {}
        After::DragOut(paths) => {
            unsafe { drop(ReleaseCapture()) };
            shell::drag_out(window, &paths);
            with(|a| {
                a.own_drag = false;
                a.inside = false;
                a.card_until = seconds(1.0);
                a.refresh()
            });
        }
        After::Open(arrival) => {
            let program = matches!(arrival.paths.as_slice(), [one] if risk::runs(one));
            let done = match arrival.paths.as_slice() {
                [one] if !program => shell::open(one),
                many => shell::reveal(many),
            };
            with(|a| {
                if done {
                    a.opened(&arrival);
                    a.card = Card::Closed;
                    if program {
                        a.say("It can run, so only its folder opens".into(), 4.0);
                    }
                } else {
                    a.card = Card::Closed;
                    a.say("It was moved or deleted".into(), 3.0);
                }
                a.refresh()
            });
        }
        After::Reveal(paths) => {
            let done = shell::reveal(&paths);
            with(|a| {
                a.card = Card::Closed;
                if !done {
                    a.say("It was moved or deleted".into(), 3.0);
                }
                a.refresh()
            });
        }
        After::Menu => menu(window),
    }
}

fn menu(window: HWND) {
    let Some((folder, home, startup)) = with(|a| (a.config.folder.clone(), a.config.home.clone(), setup::starts_with_windows())) else {
        return;
    };
    // The menu takes over, so a card must not be in its way. It goes at once:
    // nothing moves smoothly while a menu is open.
    with(|a| {
        a.menu = true;
        a.card = Card::Closed;
        a.message = None;
        a.inside = false;
        a.hover = Hit::Nothing;
        a.refresh();
        (a.card_in.at, a.label_in.at, a.out.at) = (0.0, 0.0, 1.0);
        a.paint()
    });
    choose(window, &folder, &home, startup);
    with(|a| {
        a.menu = false;
        a.refresh()
    });
}

fn choose(window: HWND, folder: &Path, home: &Path, startup: bool) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, MF_STRING, 1, w!("Open received files"));
        let _ = AppendMenuW(menu, MF_STRING, 5, w!("Change laptop..."));
        let _ = AppendMenuW(menu, if startup { MF_CHECKED } else { MF_STRING }, 2, w!("Start with Windows"));
        let _ = AppendMenuW(menu, MF_STRING, 3, w!("Settings file"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, 6, w!("Uninstall EdgeToss..."));
        let _ = AppendMenuW(menu, MF_STRING, 4, w!("Quit EdgeToss"));
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        let _ = SetForegroundWindow(window);
        let choice = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTALIGN, at.x, at.y, None, window, None);
        // Windows needs this, or the next menu can close straight away.
        let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        match choice.0 {
            1 => {
                let _ = std::fs::create_dir_all(folder);
                shell::open(folder);
            }
            2 => setup::start_with_windows(!startup, home),
            3 => drop(shell::open(&home.join("settings.json"))),
            4 => drop(DestroyWindow(window)),
            5 => drop(with(|a| {
                a.show_by_hand(Card::Choose, 10.0);
                a.refresh()
            })),
            6 => {
                let text = w!("Remove EdgeToss, its settings and its lists from this laptop?\n\nReceived files stay where they are. Files still waiting to be sent will not be sent.");
                if MessageBoxW(None, text, w!("Uninstall EdgeToss"), MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2 | MB_TOPMOST) == IDYES {
                    setup::uninstall(home);
                }
            }
            _ => {}
        }
    }
}

#[implement(IDropTarget)]
struct Drop;

impl Drop_Impl {
    fn over(&self, files: Option<bool>, effect: *mut DROPEFFECT) {
        let yes = with(|a| {
            a.drag = files.filter(|_| !a.own_drag);
            a.refresh();
            a.drag == Some(true)
        });
        if !effect.is_null() {
            unsafe { *effect = if yes == Some(true) { DROPEFFECT_COPY } else { DROPEFFECT_NONE } };
        }
    }
}

impl IDropTarget_Impl for Drop_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.over(Some(data.as_ref().is_some_and(shell::has_files)), effect);
        Ok(())
    }
    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let yes = with(|a| a.drag == Some(true)).unwrap_or(false);
        unsafe { *effect = if yes { DROPEFFECT_COPY } else { DROPEFFECT_NONE } };
        Ok(())
    }
    fn DragLeave(&self) -> Result<()> {
        self.over(None, std::ptr::null_mut());
        Ok(())
    }
    fn Drop(&self, data: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let files = data.as_ref().map(shell::files_in).unwrap_or_default();
        with(|a| {
            let ok = a.drag.take() == Some(true);
            a.drag_seen = None;
            if ok {
                a.send(files, false);
            }
            a.refresh()
        });
        unsafe { *effect = DROPEFFECT_COPY };
        Ok(())
    }
}

/// Windows shows a picture under the mouse while files are dragged. Seeing it
/// appear is the cue to slide the circle out as a target.
unsafe extern "system" fn shown(_: HWINEVENTHOOK, _: u32, window: HWND, object: i32, _: i32, _: u32, _: u32) {
    if object != OBJID_WINDOW.0 {
        return;
    }
    let mut name = [0; 16];
    let length = unsafe { GetClassNameW(window, &mut name) } as usize;
    if name[..length].iter().copied().eq("SysDragImage".encode_utf16()) {
        with(|a| unsafe { drop(PostMessageW(Some(a.window), WM_DRAG_SEEN, WPARAM(0), LPARAM(0))) });
    }
}

unsafe extern "system" fn handle(window: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let after = match message {
        WM_NEWS => {
            with(|a| {
                a.shared.pending.store(false, Ordering::SeqCst);
                a.news()
            });
            After::Nothing
        }
        WM_DRAG_SEEN => {
            with(|a| {
                if !a.own_drag {
                    a.drag_seen = Some(Instant::now());
                }
                a.refresh()
            });
            After::Nothing
        }
        WM_TIMER => {
            with(|a| {
                if wp.0 == SLOW {
                    a.housekeeping();
                } else if a.card != Card::Closed {
                    a.watch_mouse();
                }
                a.refresh();
                if a.menu {
                    a.animate();
                }
            });
            After::Nothing
        }
        WM_HOTKEY => {
            with(App::shortcut);
            After::Nothing
        }
        WM_COPYDATA => {
            let data = unsafe { &*(lp.0 as *const COPYDATASTRUCT) };
            if data.dwData == SEND_FILES && !data.lpData.is_null() {
                let bytes = unsafe { std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize) };
                if let Ok(files) = serde_json::from_slice(bytes) {
                    with(|a| {
                        a.send(files, false);
                        a.refresh()
                    });
                }
            }
            return LRESULT(1);
        }
        WM_SHOT => {
            with(|a| {
                if let Some(root) = &a.config.test {
                    let name = format!("shot-{}-{}x{}.bgra", wp.0, a.canvas.width, a.canvas.height);
                    let _ = std::fs::write(root.join(name), a.canvas.pixels());
                }
            });
            After::Nothing
        }
        WM_MOUSEMOVE => with(|a| a.mouse_move(lp)).unwrap_or(After::Nothing),
        WM_MOUSELEAVE => {
            with(|a| {
                a.left();
                a.refresh()
            });
            After::Nothing
        }
        WM_LBUTTONDOWN => {
            with(|a| a.mouse_down(lp));
            After::Nothing
        }
        WM_LBUTTONUP => with(|a| a.mouse_up(lp)).unwrap_or(After::Nothing),
        WM_RBUTTONUP => After::Menu,
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE | WM_DPICHANGED => {
            with(|a| {
                a.config.look();
                a.place();
                a.refresh()
            });
            After::Nothing
        }
        WM_DESTROY => {
            unsafe {
                let _ = RevokeDragDrop(window);
                PostQuitMessage(0);
            }
            return LRESULT(0);
        }
        _ => return unsafe { DefWindowProcW(window, message, wp, lp) },
    };
    finish(window, after);
    LRESULT(0)
}

fn main() -> Result<()> {
    let Some(config) = setup::begin() else { return Ok(()) };
    unsafe {
        OleInitialize(None)?;
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(handle),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: setup::CLASS,
            ..Default::default()
        };
        RegisterClassW(&class);
        let window = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            setup::CLASS,
            &HSTRING::from(config.home.as_path()),
            WS_POPUP, 0, 0, 10, 10, None, None, Some(instance.into()), None,
        )?;
        let shared = net::start(&config, window);
        let key = config.shortcut.chars().next().unwrap_or('S').to_ascii_uppercase();
        let shortcut = RegisterHotKey(Some(window), 1, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, key as u32).is_ok();
        let states = shared.outbox().items().into_iter().map(|i| (i.id, i.state)).collect();
        let paired = shared.pairing().paired();
        let long_ago = Instant::now();
        let mut app = App {
            window, shared, config, painter: Painter::new()?, canvas: Canvas::new(1.0)?, zoom: 1.0, origin: POINT::default(),
            visible: (0.0, H), screen: RECT::default(), out: Spring::new(0.0), scale: Spring::new(1.0), label_in: Spring::new(0.0),
            card_in: Spring::new(0.0), tick: Spring::new(0.0), label: String::new(), heading: String::new(), message: None, tick_until: long_ago,
            card: Card::Closed, card_until: long_ago, by_hand: false, menu: false, things: vec![], hover: Hit::Nothing, inside: false, press: None, moving: false,
            drag: None, drag_seen: None, own_drag: false, states, speeds: HashMap::new(), shortcut, paired, offered: false, asked: None, declined: None, hidden: false, last: long_ago, quick: false,
        };
        app.place();
        if app.paired.is_none() {
            app.say("Looking for the other laptop".into(), 8.0);
        }
        app.refresh();
        APP.with(|a| *a.borrow_mut() = Some(app));
        let target: IDropTarget = Drop.into();
        RegisterDragDrop(window, &target)?;
        let hook = SetWinEventHook(EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, None, Some(shown), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
        SetTimer(Some(window), SLOW, 2000, None);

        let mut message = MSG::default();
        'run: loop {
            with(|a| a.last = Instant::now());
            while with(App::animate).unwrap_or(false) {
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    if message.message == WM_QUIT {
                        break 'run;
                    }
                    DispatchMessageW(&message);
                }
                // Wait for the screen, so movement is as smooth as it can be.
                if DwmFlush().is_err() {
                    std::thread::sleep(Duration::from_millis(8));
                }
            }
            // Nothing moves: sleep until something happens.
            if GetMessageW(&mut message, None, 0, 0).0 <= 0 {
                break;
            }
            DispatchMessageW(&message);
        }
        let _ = UnhookWinEvent(hook);
    }
    // Let go of the drawing tools now: Windows can hang if that is left to
    // the very end. Everything worth keeping is already on disk.
    drop(APP.with(|a| a.borrow_mut().take()));
    std::process::exit(0)
}
