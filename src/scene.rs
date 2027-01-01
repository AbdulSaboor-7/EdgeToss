//! What is on screen: where things are, and how they are painted. Knows
//! nothing about windows or the network, so it can be painted to a picture.
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::core::{Result, w};
use windows_numerics::{Matrix3x2, Vector2};

pub const W: f32 = 380.0;
pub const H: f32 = 460.0;
const MIDDLE: f32 = H / 2.0;
const CARD_RIGHT: f32 = W - 70.0;
const CARD_W: f32 = 296.0;
const ROW: f32 = 54.0;
const HINT: f32 = 32.0;
const PAD: f32 = 6.0;
const HEADING: f32 = 34.0;
const CHOICES: f32 = 42.0;
const BUTTON: f32 = 58.0;

pub const ICON_OPEN_FOLDER: char = '\u{E8B7}';
pub const ICON_CANCEL: char = '\u{E711}';
pub const ICON_DONE: char = '\u{E73E}';

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tone {
    Quiet,
    Good,
    Bad,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub title: String,
    pub note: String,
    pub tone: Tone,
    pub incoming: bool,
    pub unread: bool,
    pub progress: Option<f32>,
    pub action: Option<char>,
    /// A person's first letter, in place of an arrow.
    pub letter: Option<String>,
    /// A button with words, in place of the small icon.
    pub button: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit {
    Nothing,
    Bubble,
    Card,
    Row(usize),
    Action(usize),
    Choice(usize),
}

pub struct Scene {
    /// 0 is the thin handle on the screen edge, 1 is the whole circle.
    pub out: f32,
    pub scale: f32,
    pub initial: String,
    pub online: bool,
    pub ring: Option<f32>,
    pub tick: f32,
    pub badge: usize,
    pub label: String,
    pub label_in: f32,
    pub heading: String,
    pub rows: Vec<Row>,
    /// Two buttons under the rows, the second one in colour.
    pub choices: Option<[String; 2]>,
    pub card_in: f32,
    pub hint: String,
    pub hover: Hit,
    pub dark: bool,
    /// The part of the window that is on the screen, top and bottom.
    pub visible: (f32, f32),
}

impl Scene {
    fn card(&self) -> (f32, f32) {
        let choices = if self.choices.is_some() { CHOICES } else { 0.0 };
        let height = self.heading() + self.rows.len() as f32 * ROW + choices + HINT + PAD * 2.0;
        let top = (MIDDLE - height / 2.0).min(self.visible.1 - height - 8.0).max(self.visible.0 + 8.0);
        (top, height)
    }

    fn heading(&self) -> f32 {
        if self.heading.is_empty() { 0.0 } else { HEADING }
    }

    /// Where the two buttons are: left, right, and how high.
    fn choice(&self, n: usize, left: f32, right: f32) -> (f32, f32) {
        let (from, to) = (left + PAD + 9.0, right - PAD - 9.0);
        let wide = (to - from - 8.0) / 2.0;
        if n == 0 { (from, from + wide) } else { (to - wide, to) }
    }

    fn bubble_x(&self) -> f32 {
        W + 26.0 - 62.0 * self.out
    }

    pub fn hit(&self, x: f32, y: f32) -> Hit {
        let (dx, dy) = (x - self.bubble_x(), y - MIDDLE);
        if dx * dx + dy * dy < 26.0 * 26.0 || (x > W - 12.0 && dy.abs() < 30.0) {
            return Hit::Bubble;
        }
        let (top, height) = self.card();
        if self.card_in < 0.5 || x < CARD_RIGHT - CARD_W || x > CARD_RIGHT || y < top || y > top + height {
            return Hit::Nothing;
        }
        let row = (y - top - PAD - self.heading()) / ROW;
        let under = (row - self.rows.len() as f32) * ROW;
        if self.choices.is_some() && (0.0..CHOICES).contains(&under) {
            let inside = |n: &usize| {
                let (from, to) = self.choice(*n, CARD_RIGHT - CARD_W, CARD_RIGHT);
                (from..to).contains(&x)
            };
            return [0, 1].iter().find(|n| inside(n)).map_or(Hit::Card, |n| Hit::Choice(*n));
        }
        if row < 0.0 || row as usize >= self.rows.len() {
            return Hit::Card;
        }
        let wide = if self.rows[row as usize].button.is_some() { BUTTON + 18.0 } else { 44.0 };
        if x > CARD_RIGHT - wide && (self.rows[row as usize].action.is_some() || wide > 44.0) {
            Hit::Action(row as usize)
        } else {
            Hit::Row(row as usize)
        }
    }
}

struct Ink {
    card: u32,
    text: u32,
    soft: u32,
    hover: u32,
    line: u32,
}

const ACCENT: u32 = 0x3E7BFA;
const ACCENT_HOT: u32 = 0x5A8FFF;
const GREEN: u32 = 0x2FB36D;
const RED: u32 = 0xE5534B;
const GREY: u32 = 0x8A8F98;

fn color(rgb: u32, a: f32) -> D2D1_COLOR_F {
    let part = |shift: u32| (rgb >> shift & 255) as f32 / 255.0;
    D2D1_COLOR_F { r: part(16), g: part(8), b: part(0), a }
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right, bottom }
}

pub struct Painter {
    factory: ID2D1Factory,
    target: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    write: IDWriteFactory,
    title: IDWriteTextFormat,
    note: IDWriteTextFormat,
    letter: IDWriteTextFormat,
    small: IDWriteTextFormat,
    initial: IDWriteTextFormat,
    words: IDWriteTextFormat,
    icon: IDWriteTextFormat,
    big_icon: IDWriteTextFormat,
}

impl Painter {
    pub fn new() -> Result<Self> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let target = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                // The picture is small: the processor paints it faster than
                // waking the graphics card, and it needs far less memory.
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                ..Default::default()
            })?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = target.CreateSolidColorBrush(&color(0, 1.0), None)?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = |icons: bool, size: f32, weight, centre: bool| -> Result<IDWriteTextFormat> {
                let family = if icons { w!("Segoe MDL2 Assets") } else { w!("Segoe UI") };
                let f = write.CreateTextFormat(family, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!(""))?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                if centre {
                    f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                } else {
                    let dots = write.CreateEllipsisTrimmingSign(&f)?;
                    f.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, &dots)?;
                }
                Ok(f)
            };
            Ok(Painter {
                title: format(false, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)?,
                note: format(false, 12.0, DWRITE_FONT_WEIGHT_NORMAL, false)?,
                letter: format(false, 18.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, true)?,
                small: format(false, 10.5, DWRITE_FONT_WEIGHT_BOLD, true)?,
                initial: format(false, 13.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, true)?,
                words: format(false, 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, true)?,
                icon: format(true, 14.0, DWRITE_FONT_WEIGHT_NORMAL, true)?,
                big_icon: format(true, 18.0, DWRITE_FONT_WEIGHT_NORMAL, true)?,
                factory,
                target,
                brush,
                write,
            })
        }
    }

    /// Paints into `dc`, which holds a picture of `W` by `H` times `zoom`.
    pub fn paint(&self, scene: &Scene, dc: HDC, zoom: f32) -> Result<()> {
        unsafe {
            let size = RECT { left: 0, top: 0, right: (W * zoom).ceil() as i32, bottom: (H * zoom).ceil() as i32 };
            self.target.BindDC(dc, &size)?;
            self.target.SetDpi(96.0 * zoom, 96.0 * zoom);
            self.target.BeginDraw();
            self.target.Clear(Some(&color(0, 0.0)));
            let ink = if scene.dark {
                Ink { card: 0x232529, text: 0xF1F2F4, soft: 0xA3A8B0, hover: 0xFFFFFF, line: 0xFFFFFF }
            } else {
                Ink { card: 0xFFFFFF, text: 0x1B1D21, soft: 0x686E78, hover: 0x000000, line: 0x000000 }
            };
            self.card(scene, &ink);
            self.label(scene, &ink)?;
            self.bubble(scene, &ink)?;
            self.target.SetTransform(&Matrix3x2::identity());
            self.target.EndDraw(None, None)
        }
    }

    fn fill(&self, r: D2D_RECT_F, radius: f32, rgb: u32, a: f32) {
        unsafe {
            self.brush.SetColor(&color(rgb, a));
            self.target.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, &self.brush);
        }
    }

    fn circle(&self, x: f32, y: f32, r: f32, rgb: u32, a: f32) {
        unsafe {
            self.brush.SetColor(&color(rgb, a));
            self.target.FillEllipse(&D2D1_ELLIPSE { point: Vector2 { X: x, Y: y }, radiusX: r, radiusY: r }, &self.brush);
        }
    }

    /// The folder in Windows' icon font is unclear this small.
    fn folder(&self, x: f32, y: f32, rgb: u32, inside: f32, a: f32) {
        let corners = [(-7.0, 5.5), (-7.0, -5.5), (-2.2, -5.5), (-0.4, -3.4), (7.0, -3.4), (7.0, 5.5)];
        let at = |(dx, dy): (f32, f32)| Vector2 { X: x + dx, Y: y + dy };
        let draw = || -> Result<()> {
            unsafe {
                let path = self.factory.CreatePathGeometry()?;
                let sink = path.Open()?;
                sink.BeginFigure(at(corners[0]), D2D1_FIGURE_BEGIN_FILLED);
                sink.AddLines(&corners[1..].iter().map(|c| at(*c)).collect::<Vec<_>>());
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                sink.Close()?;
                let round = D2D1_STROKE_STYLE_PROPERTIES { lineJoin: D2D1_LINE_JOIN_ROUND, ..Default::default() };
                let round = self.factory.CreateStrokeStyle(&round, None)?;
                self.brush.SetColor(&color(rgb, inside * a));
                self.target.FillGeometry(&path, &self.brush, None);
                self.brush.SetColor(&color(rgb, a));
                self.target.DrawGeometry(&path, &self.brush, 1.3, &round);
            }
            Ok(())
        };
        let _ = draw();
    }

    fn text(&self, text: &str, format: &IDWriteTextFormat, r: D2D_RECT_F, rgb: u32, a: f32) {
        let text: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            self.brush.SetColor(&color(rgb, a));
            self.target.DrawText(&text, format, &r, &self.brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    fn panel(&self, r: D2D_RECT_F, radius: f32, ink: &Ink, a: f32) {
        for n in 1..=7 {
            let n = n as f32;
            let shadow = rect(r.left - n, r.top - n + 2.0, r.right + n, r.bottom + n + 2.0);
            self.fill(shadow, radius + n, 0, 0.026 * a);
        }
        self.fill(rect(r.left - 0.7, r.top - 0.7, r.right + 0.7, r.bottom + 0.7), radius + 0.7, ink.line, 0.10 * a);
        self.fill(r, radius, ink.card, a);
    }

    fn card(&self, scene: &Scene, ink: &Ink) {
        let a = scene.card_in.clamp(0.0, 1.0);
        if a < 0.01 {
            return;
        }
        let (top, height) = scene.card();
        let slide = (1.0 - scene.card_in) * 14.0;
        let (left, right) = (CARD_RIGHT - CARD_W + slide, CARD_RIGHT + slide);
        self.panel(rect(left, top, right, top + height), 14.0, ink, a);
        let rows = top + PAD + scene.heading();
        if !scene.heading.is_empty() {
            self.text(&scene.heading, &self.title, rect(left + 18.0, top + PAD + 2.0, right - 14.0, rows), ink.text, a);
        }
        for (n, row) in scene.rows.iter().enumerate() {
            let y = rows + n as f32 * ROW;
            if scene.hover == Hit::Row(n) || scene.hover == Hit::Action(n) {
                self.fill(rect(left + PAD, y, right - PAD, y + ROW), 9.0, ink.hover, 0.06 * a);
            }
            let (x, mid) = (left + 28.0, y + ROW / 2.0);
            let (glyph, tint) = match (row.tone, row.incoming) {
                (Tone::Bad, _) => ("\u{E7BA}", RED),
                (_, true) => ("\u{E896}", ACCENT),
                (Tone::Good, _) => ("\u{E73E}", GREEN),
                _ => ("\u{E898}", GREY),
            };
            self.circle(x, mid, 15.0, tint, 0.15 * a);
            let spot = rect(x - 15.0, mid - 15.0, x + 15.0, mid + 15.0);
            match &row.letter {
                Some(letter) => self.text(letter, &self.initial, spot, if scene.dark { 0x8FB2FF } else { tint }, a),
                None => self.text(glyph, &self.icon, spot, tint, a),
            }
            if row.unread {
                self.circle(x + 11.5, mid - 10.5, 4.5, ACCENT, a);
            }
            let end = match (&row.button, row.action) {
                (Some(_), _) => right - BUTTON - 22.0,
                (None, Some(_)) => right - 46.0,
                _ => right - 16.0,
            };
            self.text(&row.title, &self.title, rect(left + 52.0, y + 7.0, end, y + 27.0), ink.text, a);
            let note_ink = if row.tone == Tone::Bad { RED } else { ink.soft };
            self.text(&row.note, &self.note, rect(left + 52.0, y + 25.0, end, y + 44.0), note_ink, a);
            if let Some(progress) = row.progress {
                let y = y + ROW - 7.0;
                self.fill(rect(left + 52.0, y, end, y + 3.0), 1.5, ink.hover, 0.10 * a);
                let to = left + 52.0 + (end - left - 52.0) * progress.clamp(0.0, 1.0);
                self.fill(rect(left + 52.0, y, to.max(left + 55.0), y + 3.0), 1.5, ACCENT, a);
            }
            if let Some(words) = &row.button {
                let at = rect(right - PAD - 8.0 - BUTTON, mid - 15.0, right - PAD - 8.0, mid + 15.0);
                self.button(words, at, true, scene.hover == Hit::Action(n), ink, a);
            } else if let Some(action) = row.action {
                let x = right - 27.0;
                let hot = scene.hover == Hit::Action(n) && action != ICON_DONE;
                if hot {
                    self.circle(x, mid, 15.0, ink.hover, 0.09 * a);
                }
                let strong = if action == ICON_DONE { GREEN } else if hot { ink.text } else { ink.soft };
                if action == ICON_OPEN_FOLDER {
                    self.folder(x, mid, strong, if hot { 0.10 } else { 0.0 }, a);
                } else {
                    self.text(&action.to_string(), &self.icon, rect(x - 15.0, mid - 15.0, x + 15.0, mid + 15.0), strong, a);
                }
            }
        }
        let mut y = rows + scene.rows.len() as f32 * ROW;
        if let Some(choices) = &scene.choices {
            for (n, words) in choices.iter().enumerate() {
                let (from, to) = scene.choice(n, left, right);
                self.button(words, rect(from, y + 5.0, to, y + 37.0), n == 1, scene.hover == Hit::Choice(n), ink, a);
            }
            y += CHOICES;
        }
        self.text(&scene.hint, &self.note, rect(left + 18.0, y, right - 14.0, y + HINT), ink.soft, a);
    }

    fn button(&self, words: &str, at: D2D_RECT_F, strong: bool, hot: bool, ink: &Ink, a: f32) {
        if strong {
            self.fill(at, 7.0, if hot { ACCENT_HOT } else { ACCENT }, a);
        } else {
            self.fill(at, 7.0, ink.hover, if hot { 0.15 } else { 0.09 } * a);
        }
        self.text(words, &self.words, at, if strong { 0xFFFFFF } else { ink.text }, a);
    }

    fn label(&self, scene: &Scene, ink: &Ink) -> Result<()> {
        let a = scene.label_in.clamp(0.0, 1.0);
        if a < 0.01 || scene.label.is_empty() {
            return Ok(());
        }
        let text: Vec<u16> = scene.label.encode_utf16().collect();
        let mut size = DWRITE_TEXT_METRICS::default();
        unsafe { self.write.CreateTextLayout(&text, &self.title, CARD_W - 28.0, 32.0)?.GetMetrics(&mut size)? };
        let right = CARD_RIGHT + (1.0 - scene.label_in) * 10.0;
        let left = right - size.width.ceil() - 27.0;
        self.panel(rect(left, MIDDLE - 16.0, right, MIDDLE + 16.0), 16.0, ink, a);
        self.text(&scene.label, &self.title, rect(left + 13.0, MIDDLE - 16.0, right - 13.0, MIDDLE + 15.0), ink.text, a);
        Ok(())
    }

    fn bubble(&self, scene: &Scene, ink: &Ink) -> Result<()> {
        // Almost invisible, but it makes the edge easy to hit.
        self.fill(rect(W - 12.0, MIDDLE - 30.0, W, MIDDLE + 30.0), 0.0, 0, 0.008);
        let handle = (1.0 - scene.out * 2.0).clamp(0.0, 1.0);
        if handle > 0.0 {
            let tint = if scene.badge > 0 || scene.ring.is_some() { ACCENT } else if scene.online { GREEN } else { GREY };
            self.fill(rect(W - 5.5, MIDDLE - 22.0, W + 6.0, MIDDLE + 22.0), 5.0, 0, 0.18 * handle);
            self.fill(rect(W - 4.5, MIDDLE - 21.0, W + 6.0, MIDDLE + 21.0), 4.5, tint, 0.95 * handle);
        }
        if scene.out < 0.02 {
            return Ok(());
        }
        let (x, y) = (scene.bubble_x(), MIDDLE);
        let tilt = (1.0 - scene.out) * 50.0;
        unsafe {
            let at = Vector2 { X: x, Y: y };
            let turn = Matrix3x2::rotation_around(tilt, at);
            let s = scene.scale;
            let grow = Matrix3x2 { M11: s, M12: 0.0, M21: 0.0, M22: s, M31: x - x * s, M32: y - y * s };
            self.target.SetTransform(&(turn * grow));
        }
        for n in 1..=6 {
            self.circle(x, y + 2.0, 22.0 + n as f32, 0, 0.03);
        }
        self.circle(x, y, 23.5, ink.card, 1.0);
        let done = scene.tick.clamp(0.0, 1.0);
        let face = if scene.ring.is_some() { 17.5 } else { 19.0 };
        self.circle(x, y, face, if scene.online { ACCENT } else { GREY }, 1.0);
        self.circle(x, y, face, GREEN, done);
        let whole = rect(x - 19.0, y - 19.0, x + 19.0, y + 19.0);
        self.text(&scene.initial, &self.letter, rect(whole.left, whole.top - 1.0, whole.right, whole.bottom - 1.0), 0xFFFFFF, 1.0 - done);
        self.text("\u{E73E}", &self.big_icon, whole, 0xFFFFFF, done);
        if let Some(part) = scene.ring {
            self.ring(x, y, 21.6, part)?;
        }
        if scene.badge > 0 {
            self.circle(x + 15.0, y - 15.0, 9.5, ink.card, 1.0);
            self.circle(x + 15.0, y - 15.0, 8.0, RED, 1.0);
            let count = scene.badge.min(9).to_string();
            self.text(&count, &self.small, rect(x + 7.0, y - 23.5, x + 23.0, y - 7.5), 0xFFFFFF, 1.0);
        } else {
            self.circle(x + 15.0, y + 15.0, 6.5, ink.card, 1.0);
            self.circle(x + 15.0, y + 15.0, 4.6, if scene.online { GREEN } else { GREY }, 1.0);
        }
        Ok(())
    }

    fn ring(&self, x: f32, y: f32, r: f32, part: f32) -> Result<()> {
        unsafe {
            self.brush.SetColor(&color(ACCENT, 0.22));
            let whole = D2D1_ELLIPSE { point: Vector2 { X: x, Y: y }, radiusX: r, radiusY: r };
            self.target.DrawEllipse(&whole, &self.brush, 3.0, None);
            let angle = part.clamp(0.015, 0.9999) * std::f32::consts::TAU;
            let path = self.factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            sink.BeginFigure(Vector2 { X: x, Y: y - r }, D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: Vector2 { X: x + r * angle.sin(), Y: y - r * angle.cos() },
                size: D2D_SIZE_F { width: r, height: r },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if angle > std::f32::consts::PI { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
            self.brush.SetColor(&color(ACCENT, 1.0));
            self.target.DrawGeometry(&path, &self.brush, 3.0, None);
        }
        Ok(())
    }
}

/// A picture in memory that Windows can put on screen with transparency.
pub struct Canvas {
    pub dc: HDC,
    bitmap: HBITMAP,
    bits: *mut u8,
    pub width: i32,
    pub height: i32,
}

impl Canvas {
    pub fn new(zoom: f32) -> Result<Self> {
        let (width, height) = ((W * zoom).ceil() as i32, (H * zoom).ceil() as i32);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(None);
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            SelectObject(dc, bitmap.into());
            Ok(Canvas { dc, bitmap, bits: bits.cast(), width, height })
        }
    }

    pub fn pixels(&self) -> &[u8] {
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts(self.bits, (self.width * self.height * 4) as usize)
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}
