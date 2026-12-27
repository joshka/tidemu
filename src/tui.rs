// SPDX-License-Identifier: MIT OR Apache-2.0
//! Interactive terminal front end (ratatui) over [`crate::ui::Session`].
//!
//! The 128 × 128 glass is drawn as a real image with a terminal graphics protocol (kitty, iTerm2 or
//! Sixel via ratatui-image), nearest-neighbour scaled by an integer factor when it fits. Without a
//! graphics protocol it falls back to upper-half-block characters (fg = top pixel, bg = bottom
//! pixel), box-filtered when smaller than 1:1, then to a "terminal too small" message. Panels to the right: a clickable keypad and side
//! keys, indicators, receiver, signal generator, run controls with battery, and the UART1 log.
//! `?` shows the help overlay. See docs/interface.md.

use crate::ui::{command_for, radio_key_for, rgb888, Action, Command, HostKey, RadioKey, Session, SigGen, Status, Tone, COMMAND_BINDINGS, KEYBINDINGS};
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, KeyboardEnhancementFlags,
    MouseButton, MouseEvent, MouseEventKind, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::{execute, terminal};
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph, Widget, Wrap};
use ratatui::Frame;
use ratatui_image::picker::{cap_parser::QueryStdioOptions, Picker, ProtocolType};
use ratatui_image::protocol::{iterm2::Iterm2, kitty::Kitty, sixel::Sixel, Protocol};
use std::io::{stderr, stdout, IsTerminal};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Width of the panel column.
const PANEL_W: u16 = 36;
/// Smallest glass worth drawing (pixels per side).
const MIN_SIDE: u16 = 48;

/// The glass as a widget: `side` pixels wide and `side × src.1 / src.0` pixels high (128 × 128 on the TD-H3,
/// 160 × 128 on the H8), drawn with upper-half blocks (fg = top pixel, bg = bottom pixel), so one column and
/// half a row per pixel. At side = src width it's 1:1. Smaller sides are box-filtered: each output pixel is
/// the average of the source pixels it covers, so thin strokes fade instead of vanishing (point sampling
/// drops every other column of small text).
pub struct Glass<'a> {
    pub px: &'a [u16],
    pub side: u16,
    /// Source glass size (width, height) in pixels; `px` is row-major with that width.
    pub src: (u16, u16),
}

fn rgb(c: u16) -> Color {
    let [r, g, b] = rgb888(c);
    Color::Rgb(r, g, b)
}

/// Output height for an output width `side` and a source of `src` pixels.
pub fn glass_height(side: u16, src: (u16, u16)) -> u16 {
    (side as u32 * src.1 as u32 / src.0.max(1) as u32) as u16
}

impl Glass<'_> {
    /// Output pixel (x, y) of a `side`-pixel-wide rendering, as RGB.
    fn sample(&self, x: usize, y: usize) -> Color {
        let (w, h) = (self.src.0 as usize, self.src.1 as usize);
        let side = (self.side as usize).clamp(1, w);
        let sh = glass_height(side as u16, self.src).max(1) as usize;
        if side == w {
            return rgb(self.px[y.min(h - 1) * w + x.min(w - 1)]);
        }
        let (x0, x1) = (x * w / side, ((x + 1) * w / side).max(x * w / side + 1));
        let (y0, y1) = (y * h / sh, ((y + 1) * h / sh).max(y * h / sh + 1));
        let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
        for sy in y0..y1.min(h) {
            for sx in x0..x1.min(w) {
                let [pr, pg, pb] = rgb888(self.px[sy * w + sx]);
                r += pr as u32;
                g += pg as u32;
                b += pb as u32;
                n += 1;
            }
        }
        let n = n.max(1);
        Color::Rgb((r / n) as u8, (g / n) as u8, (b / n) as u8)
    }
}

impl Widget for Glass<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let side = self.side.clamp(2, self.src.0);
        let height = glass_height(side, self.src) & !1;
        for cy in 0..(height / 2).min(area.height) {
            for cx in 0..side.min(area.width) {
                let top = self.sample(cx as usize, cy as usize * 2);
                let bot = self.sample(cx as usize, cy as usize * 2 + 1);
                if let Some(cell) = buf.cell_mut(Position::new(area.x + cx, area.y + cy)) {
                    cell.set_char('▀').set_fg(top).set_bg(bot);
                }
            }
        }
    }
}

/// `--tui-graphics`: how to draw the glass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphicsMode {
    /// Query the terminal; half blocks when it reports no graphics protocol.
    Auto,
    Kitty,
    Iterm,
    Sixel,
    Halfblocks,
}

impl std::str::FromStr for GraphicsMode {
    type Err = String;
    fn from_str(v: &str) -> Result<Self, String> {
        Ok(match v {
            "auto" => GraphicsMode::Auto,
            "kitty" => GraphicsMode::Kitty,
            "iterm" | "iterm2" => GraphicsMode::Iterm,
            "sixel" => GraphicsMode::Sixel,
            "halfblocks" | "half" => GraphicsMode::Halfblocks,
            _ => return Err(format!("--tui-graphics {v}: expected auto|kitty|iterm|sixel|halfblocks")),
        })
    }
}

/// The protocol to use, given the mode and what detection found (`None`: query failed or found
/// nothing). `None` means the half-block `Glass` widget.
pub fn choose_protocol(mode: GraphicsMode, detected: Option<ProtocolType>) -> Option<ProtocolType> {
    match mode {
        GraphicsMode::Auto => detected.filter(|p| *p != ProtocolType::Halfblocks),
        GraphicsMode::Kitty => Some(ProtocolType::Kitty),
        GraphicsMode::Iterm => Some(ProtocolType::Iterm2),
        GraphicsMode::Sixel => Some(ProtocolType::Sixel),
        GraphicsMode::Halfblocks => None,
    }
}

/// Image glass geometry for an area of `cols` × `rows` cells with `font` = (w, h) pixels per cell, for a
/// 128 × 128 glass: `(side_px, cols, rows)`. See `image_fit_src`.
pub fn image_fit(cols: u16, rows: u16, font: (u16, u16)) -> Option<(u16, u16, u16)> {
    image_fit_src(cols, rows, font, (128, 128))
}

/// Image glass geometry for a `src`-pixel glass: `(width_px, cols, rows)`. The width is the largest multiple
/// of the source width that fits (crisp integer nearest-neighbour), else the largest width that fits
/// (box-filtered down). `None` if under MIN_SIDE.
pub fn image_fit_src(cols: u16, rows: u16, font: (u16, u16), src: (u16, u16)) -> Option<(u16, u16, u16)> {
    let (fw, fh) = (font.0.max(1) as u32, font.1.max(1) as u32);
    let (sw, sh) = (src.0.max(1) as u32, src.1.max(1) as u32);
    let max = (cols as u32 * fw).min(rows as u32 * fh * sw / sh);
    let side = if max >= sw { max / sw * sw } else { max };
    if side < MIN_SIDE as u32 {
        return None;
    }
    let side = side.min(u16::MAX as u32);
    let height = side * sh / sw;
    Some((side as u16, side.div_ceil(fw) as u16, height.div_ceil(fh) as u16))
}

/// Scale a 128 × 128 glass to `side` px on a transparent `w` × `h` canvas. See `glass_image_src`.
pub fn glass_image(px: &[u16], side: u16, w: u32, h: u32) -> image::DynamicImage {
    glass_image_src(px, (128, 128), side, w, h)
}

/// Scale a `src`-pixel glass to `side` px wide (nearest-neighbour up, box filter down) on a transparent
/// `w` × `h` canvas (the cell area in pixels), top-left aligned.
pub fn glass_image_src(px: &[u16], src: (u16, u16), side: u16, w: u32, h: u32) -> image::DynamicImage {
    let mut img = image::RgbaImage::new(w, h);
    let g = Glass { px, side: side.min(src.0), src };
    let (sw, sh) = (src.0 as u32, src.1 as u32);
    let side = side as u32;
    let height = side * sh / sw.max(1);
    for y in 0..height.min(h) {
        for x in 0..side.min(w) {
            let [r, gg, b] = if side >= sw {
                rgb888(px[(y * sh / height.max(1)) as usize * sw as usize + (x * sw / side) as usize])
            } else {
                match g.sample(x as usize, y as usize) {
                    Color::Rgb(r, gg, b) => [r, gg, b],
                    _ => [0, 0, 0],
                }
            };
            img.put_pixel(x, y, image::Rgba([r, gg, b, 255]));
        }
    }
    img.into()
}

/// Kitty image ids for the glass, used alternately (double buffering). Re-transmitting under the
/// id that's on screen makes the terminal drop the old pixels before the new upload lands, which
/// flickers (seen in Ghostty). Each frame goes up under the id that isn't showing, and the
/// placeholder cells switch to it in the same write. Only two images ever exist.
const KITTY_IDS: [u32; 2] = [0x4833_0001, 0x4833_0002];
/// Kitty id for the n-th encoded frame (alternates between the two buffers).
pub fn kitty_id(frame: u64) -> u32 {
    KITTY_IDS[(frame % 2) as usize]
}

/// Minimum time between image re-encodes when only the glass contents changed (≤ 20 fps).
const GFX_MIN_FRAME: Duration = Duration::from_millis(50);

/// Graphics-protocol glass state.
pub struct Gfx {
    pub proto_type: ProtocolType,
    pub font: (u16, u16),
    tmux: bool,
    compress: bool,
    proto: Option<Protocol>,
    /// (glass generation, side, cols, rows, source width) of `proto`.
    key: Option<(u64, u16, u16, u16, u16)>,
    last: Option<Instant>,
    /// Frames encoded so far (selects the kitty id).
    frames: u64,
}

impl Gfx {
    pub fn new(proto_type: ProtocolType, font: (u16, u16), tmux: bool, compress: bool) -> Self {
        Gfx { proto_type, font, tmux, compress, proto: None, key: None, last: None, frames: 0 }
    }

    /// Detect at startup (after entering raw mode and the alternate screen, before reading events).
    /// Any query failure quietly yields half blocks (`None`) in auto mode.
    pub fn detect(mode: GraphicsMode) -> Option<Gfx> {
        if mode == GraphicsMode::Halfblocks {
            return None;
        }
        let opts = QueryStdioOptions { timeout: Duration::from_millis(500), kitty_compression: true, ..Default::default() };
        let picker = Picker::from_query_stdio_with_options(opts).ok();
        let kind = choose_protocol(mode, picker.as_ref().map(|p| p.protocol_type()))?;
        let picker = picker.unwrap_or_else(Picker::halfblocks);
        let f = picker.font_size();
        // zlib for kitty even if the terminal didn't report it: kitty and Ghostty both decode o=z,
        // and an LCD frame shrinks from ~4 MB of base64 to a few tens of KB, which keeps uploads
        // short (long uploads are the other flicker source). TIDEMU_KITTY_NOCOMPRESS=1 turns it off.
        let compress = std::env::var_os("TIDEMU_KITTY_NOCOMPRESS").is_none()
            || picker.capabilities().contains(&ratatui_image::picker::Capability::KittyCompression);
        Some(Gfx::new(kind, (f.width, f.height), picker.tmux_detected(), compress))
    }

    /// Make sure the encoded image matches the glass and geometry; re-encodes at most every
    /// GFX_MIN_FRAME unless the geometry changed. Returns true if it (re-)encoded.
    fn update(&mut self, px: &[u16], src: (u16, u16), generation: u64, side: u16, cols: u16, rows: u16) -> bool {
        let key = (generation, side, cols, rows, src.0);
        if self.key == Some(key) {
            return false;
        }
        let geometry_same = self.key.is_some_and(|k| (k.1, k.2, k.3, k.4) == (side, cols, rows, src.0));
        if geometry_same && self.last.is_some_and(|t| t.elapsed() < GFX_MIN_FRAME) {
            return false;
        }
        let (w, h) = (cols as u32 * self.font.0 as u32, rows as u32 * self.font.1 as u32);
        let img = glass_image_src(px, src, side, w, h);
        let size = ratatui::layout::Size::new(cols, rows);
        let proto = match self.proto_type {
            ProtocolType::Kitty => {
                let id = kitty_id(self.frames);
                Kitty::new(img, size, id, self.tmux, self.compress).map(Protocol::Kitty)
            }
            ProtocolType::Iterm2 => Iterm2::new(img, size, self.tmux).map(Protocol::ITerm2),
            _ => Sixel::new(img, size, self.tmux).map(Protocol::Sixel),
        };
        self.proto = proto.ok();
        self.key = Some(key);
        self.last = Some(Instant::now());
        self.frames += 1;
        true
    }
}

fn proto_name(p: ProtocolType) -> &'static str {
    match p {
        ProtocolType::Kitty => "kitty",
        ProtocolType::Iterm2 => "iTerm2",
        ProtocolType::Sixel => "sixel",
        ProtocolType::Halfblocks => "half blocks",
    }
}

/// Glass side (pixels) that fits in `main` for a 128 × 128 glass. See `glass_side_src`.
pub fn glass_side(main: Rect) -> u16 {
    glass_side_src(main, (128, 128))
}

/// Half-block glass width (pixels) that fits in `main` for a `src`-pixel glass, leaving room for the panel
/// column when possible.
pub fn glass_side_src(main: Rect, src: (u16, u16)) -> u16 {
    let by_height = (main.height.saturating_sub(2).saturating_mul(2) as u32 * src.0 as u32 / src.1.max(1) as u32) as u16;
    let width = if main.width >= MIN_SIDE + 2 + PANEL_W { main.width - 2 - PANEL_W } else { main.width.saturating_sub(2) };
    by_height.min(width).min(src.0) & !1
}

/// Signal-generator / battery fields that take focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    On,
    Follow,
    Freq,
    Dbm,
    Tone,
    Battery,
}

impl Field {
    const ALL: [Field; 6] = [Field::On, Field::Follow, Field::Freq, Field::Dbm, Field::Tone, Field::Battery];
    fn idx(self) -> usize {
        Field::ALL.iter().position(|f| *f == self).unwrap()
    }
    fn editable(self) -> bool {
        matches!(self, Field::Freq | Field::Dbm | Field::Battery)
    }
}

/// Something clickable, recorded while drawing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Key(RadioKey),
    Field(Field),
    Cmd(Command),
    Help,
}

pub struct App {
    pub releases: bool,
    pub quit: bool,
    pub help: bool,
    pub focus: Option<Field>,
    pub edit: String,
    pub hits: Vec<(Rect, Hit)>,
    mouse_key: Option<RadioKey>,
    toast: Option<(String, Instant)>,
    glass: Vec<u16>,
    /// Size of `glass` in pixels (Session::glass_size).
    glass_src: (u16, u16),
    glass_gen: u64,
    /// Graphics-protocol glass, or `None` for half blocks.
    pub gfx: Option<Gfx>,
    /// The firmware prompt (`o`), when open.
    pub fw: Option<FwPrompt>,
}

/// Directory the firmware prompt starts in: `$TIDEMU_IMAGES/td-h3/` if that's set, else the current directory.
pub fn images_dir() -> std::path::PathBuf {
    std::env::var_os("TIDEMU_IMAGES").map_or_else(|| ".".into(), |d| std::path::PathBuf::from(d).join("td-h3"))
}

/// Firmware load/deploy prompt: a path field with Tab completion and a pick list of `*.bin` files.
#[derive(Debug)]
pub struct FwPrompt {
    pub path: String,
    /// Candidates shown under the field (bin files at first, completions after Tab).
    pub list: Vec<String>,
    pub sel: Option<usize>,
    /// Enter deploys through the bootloader instead of loading directly.
    pub deploy: bool,
}

impl FwPrompt {
    pub fn new(dir: &std::path::Path) -> Self {
        let mut list = Vec::new();
        // *.bin in the directory and one level down (stock/, nicfw/, …), skipping the bootloader/EEPROM/font dumps.
        let mut walk = |d: &std::path::Path| {
            let mut v: Vec<String> = std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "bin")).map(|p| p.display().to_string()).collect();
            v.sort();
            list.extend(v);
        };
        walk(dir);
        let mut subs: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        subs.sort();
        for d in subs {
            let n = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if !matches!(n.as_str(), "bootloader" | "eeprom" | "font-rom") {
                walk(&d);
            }
        }
        let mut path = dir.display().to_string();
        if !path.ends_with('/') {
            path.push('/');
        }
        FwPrompt { path, sel: None, list, deploy: false }
    }

    /// Complete the last path component: the unique match (dirs get a `/`), else the common
    /// prefix, and list the matches.
    pub fn complete(&mut self) {
        let (dir, stem) = match self.path.rfind('/') {
            Some(i) => (self.path[..=i].to_string(), self.path[i + 1..].to_string()),
            None => ("./".to_string(), self.path.clone()),
        };
        let shown = if self.path.contains('/') { dir.clone() } else { String::new() };
        let mut m: Vec<(String, bool)> = std::fs::read_dir(&dir).into_iter().flatten().flatten()
            .filter_map(|e| { let n = e.file_name().to_string_lossy().into_owned(); n.starts_with(&stem).then(|| (n, e.path().is_dir())) })
            .filter(|(n, _)| !n.starts_with('.') || stem.starts_with('.'))
            .collect();
        m.sort();
        match m.as_slice() {
            [] => {}
            [(n, d)] => {
                self.path = format!("{shown}{n}{}", if *d { "/" } else { "" });
                self.list.clear();
            }
            _ => {
                let first = &m[0].0;
                let common = (stem.len()..=first.len()).rev().find(|&l| m.iter().all(|(n, _)| n.as_bytes().get(..l) == first.as_bytes().get(..l))).unwrap_or(stem.len());
                self.path = format!("{shown}{}", &first[..common]);
                self.list = m.iter().map(|(n, d)| format!("{shown}{n}{}", if *d { "/" } else { "" })).collect();
            }
        }
        self.sel = None;
    }
}

impl App {
    pub fn new(releases: bool) -> Self {
        App { releases, quit: false, help: false, focus: None, edit: String::new(), hits: Vec::new(), mouse_key: None, toast: None, glass: vec![0; 128 * 128], glass_src: (128, 128), glass_gen: u64::MAX, gfx: None, fw: None }
    }

    fn say(&mut self, m: impl Into<String>) {
        self.toast = Some((m.into(), Instant::now()));
    }

    fn command(&mut self, c: Command, s: &mut Session) {
        match c {
            Command::Quit => self.quit = true,
            Command::Pause => s.apply(Action::TogglePause),
            Command::Slower => s.apply(Action::SetSpeed(s.speed() / 2.0)),
            Command::Faster => s.apply(Action::SetSpeed(s.speed() * 2.0)),
            Command::PowerCycle => s.apply(Action::PowerCycle),
            Command::Screenshot => s.apply(Action::Screenshot(None)),
            Command::ToggleSignal => {
                let g = s.signal();
                s.apply(Action::SetSignal(SigGen { on: !g.on, ..g }));
            }
        }
    }

    /// Step a field by `dir` (big = PgUp/PgDn).
    pub fn step(&mut self, f: Field, dir: i32, big: bool, s: &mut Session) {
        let mut g = s.signal();
        match f {
            Field::On => g.on = !g.on,
            Field::Follow => {
                if g.follow_tuned {
                    g.freq_hz = s.status().freq_hz.max(1);
                }
                g.follow_tuned = !g.follow_tuned;
            }
            Field::Freq => {
                if g.follow_tuned {
                    g.freq_hz = s.status().freq_hz;
                    g.follow_tuned = false;
                }
                let st = if big { 1_000_000 } else { SigGen::FREQ_STEP_HZ } as i64;
                g.freq_hz = (g.freq_hz as i64 + dir as i64 * st).clamp(1_000_000, 1_300_000_000) as u64;
            }
            Field::Dbm => {
                let st = if big { 10.0 } else { 1.0 };
                g.dbm = (g.dbm + dir as f64 * st).clamp(*SigGen::DBM_RANGE.start(), *SigGen::DBM_RANGE.end());
            }
            Field::Tone => g.tone = g.tone.step(dir * if big { 10 } else { 1 }),
            Field::Battery => {
                let st = if big { 0x100 } else { 0x10 };
                let v = (s.status().battery_raw as i32 + dir * st).clamp(0, 0xFFF) as u16;
                s.apply(Action::SetBattery(v));
                return;
            }
        }
        s.apply(Action::SetSignal(g));
    }

    /// Commit the typed value for an editable field.
    fn commit(&mut self, f: Field, s: &mut Session) {
        let txt = std::mem::take(&mut self.edit);
        let mut g = s.signal();
        let ok = match f {
            Field::Freq => txt.parse::<f64>().ok().filter(|v| (1.0..=1300.0).contains(v)).map(|v| {
                g.freq_hz = (v * 1e6).round() as u64;
                g.follow_tuned = false;
            }),
            Field::Dbm => txt.parse::<f64>().ok().filter(|v| SigGen::DBM_RANGE.contains(v)).map(|v| g.dbm = v),
            Field::Battery => {
                let v = match txt.strip_prefix("0x") {
                    Some(h) => u16::from_str_radix(h, 16).ok(),
                    None => txt.parse::<u16>().ok(),
                };
                if let Some(v) = v.filter(|v| *v <= 0xFFF) {
                    s.apply(Action::SetBattery(v));
                    return;
                }
                None
            }
            _ => None,
        };
        match ok {
            Some(()) => s.apply(Action::SetSignal(g)),
            None => self.say(format!("bad value {txt:?}")),
        }
    }

    pub fn on_key(&mut self, k: KeyEvent, s: &mut Session) {
        let down = k.kind != KeyEventKind::Release;
        if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
            self.quit = true;
            return;
        }
        if self.fw.is_some() {
            if down {
                self.fw_key(k, s);
            }
            return;
        }
        if let Some(f) = self.focus {
            if !down {
                return;
            }
            let fi = f.idx() as i32;
            match k.code {
                KeyCode::Esc => {
                    self.focus = None;
                    self.edit.clear();
                }
                KeyCode::Tab | KeyCode::Down => {
                    self.edit.clear();
                    self.focus = Field::ALL.get(fi as usize + 1).copied();
                }
                KeyCode::BackTab | KeyCode::Up => {
                    self.edit.clear();
                    self.focus = if fi == 0 { None } else { Some(Field::ALL[fi as usize - 1]) };
                }
                KeyCode::Left | KeyCode::Char('-') if self.edit.is_empty() => self.step(f, -1, false, s),
                KeyCode::Right | KeyCode::Char('+') | KeyCode::Char('=') => self.step(f, 1, false, s),
                KeyCode::PageDown => self.step(f, -1, true, s),
                KeyCode::PageUp => self.step(f, 1, true, s),
                KeyCode::Enter | KeyCode::Char(' ') => {
                    if f.editable() && !self.edit.is_empty() {
                        self.commit(f, s);
                    } else if matches!(f, Field::On | Field::Follow) {
                        self.step(f, 1, false, s);
                    }
                }
                KeyCode::Backspace => {
                    self.edit.pop();
                }
                KeyCode::Char(c) if f.editable() && (c.is_ascii_hexdigit() || c == '.' || c == '-' || c == 'x') => self.edit.push(c),
                // Anything a field doesn't use leaves the field and acts as usual (q quits, m = Menu…).
                _ => {
                    self.focus = None;
                    self.edit.clear();
                    return self.on_key(k, s);
                }
            }
            return;
        }
        let host = match k.code {
            KeyCode::Char(' ') => HostKey::Space,
            KeyCode::Char(c) => HostKey::Char(c),
            KeyCode::Enter => HostKey::Enter,
            KeyCode::Esc => HostKey::Escape,
            KeyCode::Backspace => HostKey::Backspace,
            KeyCode::Up => HostKey::Up,
            KeyCode::Down => HostKey::Down,
            KeyCode::Tab if down => {
                self.focus = Some(Field::On);
                return;
            }
            KeyCode::BackTab if down => {
                self.focus = Some(Field::Battery);
                return;
            }
            KeyCode::F(1) if down => {
                self.help = !self.help;
                return;
            }
            _ => return,
        };
        if let Some(r) = radio_key_for(host) {
            match (self.releases, k.kind) {
                (false, _) => s.apply(Action::Tap(r)),
                (true, KeyEventKind::Press) => s.apply(Action::Press(r)),
                (true, KeyEventKind::Release) => s.apply(Action::Release(r)),
                (true, KeyEventKind::Repeat) => {}
            }
        } else if k.kind == KeyEventKind::Press {
            if host == HostKey::Char('?') {
                self.help = !self.help;
            } else if host == HostKey::Char('o') {
                self.open_firmware();
            } else if let Some(c) = command_for(host) {
                self.command(c, s);
            }
        }
    }

    /// Open the firmware prompt (`o`).
    pub fn open_firmware(&mut self) {
        self.help = false;
        self.focus = None;
        self.fw = Some(FwPrompt::new(&images_dir()));
    }

    fn fw_key(&mut self, k: KeyEvent, s: &mut Session) {
        let Some(p) = self.fw.as_mut() else { return };
        match k.code {
            KeyCode::Esc => self.fw = None,
            KeyCode::Char('t') if k.modifiers.contains(KeyModifiers::CONTROL) => p.deploy = !p.deploy,
            KeyCode::Tab => p.complete(),
            KeyCode::Down | KeyCode::Up if !p.list.is_empty() => {
                let n = p.list.len();
                let i = match (p.sel, k.code) {
                    (None, KeyCode::Down) => 0,
                    (None, _) => n - 1,
                    (Some(i), KeyCode::Down) => (i + 1) % n,
                    (Some(i), _) => (i + n - 1) % n,
                };
                p.sel = Some(i);
                p.path = p.list[i].clone();
            }
            KeyCode::Backspace => {
                p.path.pop();
                p.sel = None;
            }
            KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                p.path.push(c);
                p.sel = None;
            }
            KeyCode::Enter => {
                let path = std::path::PathBuf::from(&p.path);
                if path.is_dir() {
                    if !p.path.ends_with('/') {
                        p.path.push('/');
                    }
                    p.complete();
                    return;
                }
                let deploy = p.deploy;
                self.fw = None;
                s.apply(if deploy { Action::DeployFirmware(path) } else { Action::LoadFirmware(path) });
            }
            _ => {}
        }
    }

    fn fw_overlay(&self, area: Rect, buf: &mut Buffer) {
        let Some(p) = &self.fw else { return };
        let w = area.width.saturating_sub(4).min(100);
        let h = area.height.saturating_sub(2).min(p.list.len() as u16 + 6).max(6);
        let r = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height.saturating_sub(h)) / 2, w, h);
        let mode = if p.deploy { "deploy via bootloader (PTT-A + A0/A1/A2)" } else { "load (replace app, power-cycle, keep EEPROM)" };
        let mut lines: Vec<Line> = vec![
            Line::from(vec!["mode: ".into(), mode.bold(), "   Ctrl-T toggles".dark_gray()]),
            Line::from(vec!["path: ".into(), Span::raw(p.path.clone()).reversed()]),
            "Tab completes · ↑/↓ pick · Enter go · Esc cancel".dark_gray().into(),
        ];
        let room = h.saturating_sub(5) as usize;
        let start = p.sel.map_or(0, |i| i.saturating_sub(room.saturating_sub(1)));
        for (i, f) in p.list.iter().enumerate().skip(start).take(room) {
            let l = Line::from(format!("  {f}"));
            lines.push(if p.sel == Some(i) { l.black().on_yellow() } else { l });
        }
        Clear.render(r, buf);
        let title = if p.deploy { " deploy firmware " } else { " load firmware " };
        Paragraph::new(lines).block(Block::bordered().title(title)).render(r, buf);
    }

    pub fn hit(&self, x: u16, y: u16) -> Option<Hit> {
        self.hits.iter().find(|(r, _)| r.contains(Position::new(x, y))).map(|(_, h)| *h)
    }

    pub fn on_mouse(&mut self, m: MouseEvent, s: &mut Session) {
        let h = self.hit(m.column, m.row);
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) => match h {
                Some(Hit::Key(k)) => {
                    s.apply(Action::Press(k));
                    self.mouse_key = Some(k);
                }
                Some(Hit::Field(f)) => {
                    self.edit.clear();
                    self.focus = Some(f);
                    if matches!(f, Field::On | Field::Follow) {
                        self.step(f, 1, false, s);
                    }
                }
                Some(Hit::Cmd(c)) => self.command(c, s),
                Some(Hit::Help) => self.help = !self.help,
                None => {
                    self.focus = None;
                    self.help = false;
                }
            },
            MouseEventKind::Up(_) => {
                if let Some(k) = self.mouse_key.take() {
                    s.apply(Action::Release(k));
                }
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                if let Some(Hit::Field(f)) = h {
                    let dir = if m.kind == MouseEventKind::ScrollUp { 1 } else { -1 };
                    if !matches!(f, Field::On | Field::Follow) {
                        self.step(f, dir, false, s);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn on_event(&mut self, e: Event, s: &mut Session) {
        match e {
            Event::Key(k) => self.on_key(k, s),
            Event::Mouse(m) => self.on_mouse(m, s),
            _ => {}
        }
    }

    pub fn draw(&mut self, f: &mut Frame, s: &mut Session) {
        while let Some(m) = s.messages.pop_front() {
            self.say(m);
        }
        if s.glass_generation() != self.glass_gen {
            self.glass_gen = s.glass_generation();
            self.glass = s.glass();
            self.glass_src = s.glass_size();
        }
        let src = self.glass_src;
        let st = s.status();
        self.hits.clear();
        let area = f.area();
        let buf = f.buffer_mut();
        let [main, status_row] = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(area);
        // Graphics protocol: the largest square image beside the panel column.
        let fit = self.gfx.as_ref().and_then(|g| {
            let cols = if main.width >= 24 + 2 + PANEL_W { main.width - 2 - PANEL_W } else { main.width.saturating_sub(2) };
            image_fit_src(cols, main.height.saturating_sub(2), g.font, src)
        });
        let side = glass_side_src(main, src);
        if fit.is_none() && side < MIN_SIDE {
            let msg = format!("terminal too small: {}×{} (need about {}×{}; 1:1 glass needs {}×{})  q quits",
                area.width, area.height, MIN_SIDE + 2, MIN_SIDE / 2 + 3, 130 + PANEL_W, 67);
            Paragraph::new(msg).wrap(Wrap { trim: true }).render(area, buf);
            return;
        }
        let (gw, gh) = match fit {
            Some((_, c, r)) => (c + 2, r + 2),
            None => (side + 2, glass_height(side, src) / 2 + 2),
        };
        let glass_area = Rect::new(main.x, main.y, gw, gh);
        let title = match (fit, &self.gfx) {
            (Some((px, ..)), Some(g)) => {
                let how = if px % src.0 == 0 { format!("×{}", px / src.0) } else { format!("{px}px") };
                format!(" glass {how} {} ", proto_name(g.proto_type))
            }
            _ if side == src.0 => " glass 1:1 ".to_string(),
            _ => format!(" glass {side}px (scaled; enlarge for 1:1) "),
        };
        let gblock = Block::bordered().title(format!(" {} ·{title}", st.model));
        let inner = gblock.inner(glass_area);
        gblock.render(glass_area, buf);
        match (fit, self.gfx.as_mut()) {
            (Some((px, c, r)), Some(g)) => {
                g.update(&self.glass, src, self.glass_gen, px, c, r);
                // Sixel/iTerm2 paint over cells, so hide them while an overlay is up.
                let hide = (self.help || self.fw.is_some()) && g.proto_type != ProtocolType::Kitty;
                if let Some(p) = g.proto.as_ref().filter(|_| !hide) {
                    ratatui_image::Image::new(p).render(inner, buf);
                }
            }
            _ => Glass { px: &self.glass, side, src }.render(inner, buf),
        }
        let right = Rect::new(main.x + gw, main.y, main.width.saturating_sub(gw), main.height);
        if right.width >= PANEL_W {
            self.panels(Rect { width: right.width.min(PANEL_W + 24), ..right }, buf, s, &st);
        } else if main.height > gh + 2 {
            // Narrow: the keypad goes under the glass if there is room.
            let below = Rect::new(main.x, main.y + gh, gw.min(main.width), main.height - gh);
            self.keypad(below, buf, &st);
        }
        self.status_line(status_row, buf, &st);
        if self.help {
            self.help_overlay(area, buf);
        }
        self.fw_overlay(area, buf);
    }

    fn button(&mut self, buf: &mut Buffer, r: Rect, label: &str, on: bool, hit: Hit) {
        let style = if on { Style::new().black().on_yellow().bold() } else { Style::new().white().on_dark_gray() };
        let w = r.width as usize;
        Span::styled(format!("{label:^w$}"), style).render(r, buf);
        self.hits.push((r, hit));
    }

    fn keypad(&mut self, area: Rect, buf: &mut Buffer, st: &Status) {
        let b = Block::bordered().title(" keypad (click / hold) ");
        let inner = b.inner(area);
        b.render(area, buf);
        // Buttons are one row tall with a blank row between key rows, laid out like the radio.
        let (bw, gap) = (8u16, 2u16);
        for (row, keys) in RadioKey::KEYPAD.iter().enumerate() {
            let y = inner.y + row as u16 * 2;
            if y >= inner.bottom() {
                return;
            }
            for (col, k) in keys.iter().enumerate() {
                let Some(k) = k else { continue };
                let x = inner.x + 1 + col as u16 * (bw + gap);
                if x + bw <= inner.right() {
                    self.button(buf, Rect::new(x, y, bw, 1), k.label(), st.held.contains(k), Hit::Key(*k));
                }
            }
        }
        let y = inner.y + RadioKey::KEYPAD.len() as u16 * 2;
        if y < inner.bottom() {
            let sw = 7u16;
            for (i, k) in st.side_keys.iter().enumerate() {
                let x = inner.x + i as u16 * (sw + 1);
                if x + sw <= inner.right() {
                    self.button(buf, Rect::new(x, y, sw, 1), k.label(), st.held.contains(k), Hit::Key(*k));
                }
            }
        }
    }

    fn panels(&mut self, area: Rect, buf: &mut Buffer, s: &Session, st: &Status) {
        let [kp, ind, rx, sg, run, log] = Layout::vertical([
            Constraint::Length(2 * 6 + 1 + 2),
            Constraint::Length(5),
            Constraint::Length(5),
            Constraint::Length(8),
            Constraint::Length(5),
            Constraint::Min(3),
        ])
        .areas(area);
        self.keypad(kp, buf, st);

        // Indicators.
        let lamp = |name: &str, label: &str| {
            let on = st.function(name);
            Span::styled(format!(" {label} "), if on { Style::new().black().on_light_green().bold() } else { Style::new().dark_gray() })
        };
        let names: Vec<&str> = st.functions.iter().map(|(n, _)| *n).collect();
        let mut spans: Vec<Span> = names.iter().map(|n| lamp(n, n)).collect();
        spans.push(Span::raw(format!(" BL {:3}%", st.backlight_pct)));
        Paragraph::new(Line::from(spans)).wrap(Wrap { trim: false }).block(Block::bordered().title(" indicators ")).render(ind, buf);

        // Receiver.
        let state = if st.tx { "TX".red().bold() } else if st.rx { "RX".green().bold() } else { "idle".dark_gray() };
        let sub = st.subtone_bits;
        let lines = vec![
            Line::from(vec![Span::raw(format!("{:10.5} MHz  ", st.freq_hz as f64 / 1e6)), state]),
            Line::from(format!("RSSI {:6.1} dBm  squelch {}", st.rssi_dbm, if st.squelch_open { "open" } else { "closed" })),
            Line::from(format!("sub-tone CDCSS {}{} CTC {}{}", sub >> 15 & 1, sub >> 14 & 1, sub >> 11 & 1, sub >> 10 & 1)),
        ];
        Paragraph::new(lines).block(Block::bordered().title(" receiver ")).render(rx, buf);

        // Signal generator.
        let g = st.signal;
        let b = Block::bordered().title(" signal generator (Tab) ");
        let inner = b.inner(sg);
        b.render(sg, buf);
        let freq = if g.follow_tuned { format!("{:.5} (tuned)", st.freq_hz as f64 / 1e6) } else { format!("{:.5}", g.freq_hz as f64 / 1e6) };
        let rows: [(Field, &str, String); 5] = [
            (Field::On, "carrier", if g.on { "ON".into() } else { "off".into() }),
            (Field::Follow, "mode", if g.follow_tuned { "follow tuned".into() } else { "fixed".into() }),
            (Field::Freq, "MHz", freq),
            (Field::Dbm, "dBm", format!("{:.0}", g.dbm)),
            (Field::Tone, "tone", tone_label(g.tone)),
        ];
        for (i, (f, name, val)) in rows.into_iter().enumerate() {
            let r = Rect::new(inner.x, inner.y + i as u16, inner.width, 1);
            if r.y < inner.bottom() {
                self.field_row(buf, r, f, name, val);
            }
        }
        if inner.height > 5 {
            Line::from("←→ +/- step  PgUp/Dn ×10  type+Enter").dark_gray().render(Rect::new(inner.x, inner.y + 5, inner.width, 1), buf);
        }

        // Run controls + battery.
        let b = Block::bordered().title(" run ");
        let inner = b.inner(run);
        b.render(run, buf);
        Line::from(format!(
            "t {:8.2}s  ×{:<5} {}  real ×{:.2}",
            st.secs,
            st.speed,
            if st.paused { "PAUSED" } else { "" },
            st.achieved_speed
        ))
        .render(Rect::new(inner.x, inner.y, inner.width, 1), buf);
        let btns = [("pause", Hit::Cmd(Command::Pause)), ("slow", Hit::Cmd(Command::Slower)), ("fast", Hit::Cmd(Command::Faster)), ("power", Hit::Cmd(Command::PowerCycle)), ("shot", Hit::Cmd(Command::Screenshot)), ("?", Hit::Help)];
        let mut x = inner.x;
        for (label, h) in btns {
            let w = label.len() as u16 + 2;
            if x + w > inner.right() {
                break;
            }
            self.button(buf, Rect::new(x, inner.y + 1, w, 1), label, h == Hit::Cmd(Command::Pause) && st.paused, h);
            x += w + 1;
        }
        let batt = format!("{:#05X} ≈{:.0}%", st.battery_raw, st.battery_raw as f64 * 100.0 / 4095.0);
        self.field_row(buf, Rect::new(inner.x, inner.y + 2, inner.width, 1), Field::Battery, "battery", batt);

        // UART1 log.
        let b = Block::bordered().title(" UART1 (> radio→host, < host→radio) ");
        let inner = b.inner(log);
        b.render(log, buf);
        let lines = uart_lines(s, inner.height as usize);
        Paragraph::new(lines.into_iter().map(Line::from).collect::<Vec<_>>()).render(inner, buf);
    }

    fn field_row(&mut self, buf: &mut Buffer, r: Rect, f: Field, name: &str, val: String) {
        let focused = self.focus == Some(f);
        let val = if focused && !self.edit.is_empty() { format!("{}▏", self.edit) } else { val };
        let style = if focused { Style::new().black().on_cyan() } else { Style::new() };
        Line::from(vec![Span::styled(format!("{name:>8} "), Style::new().dark_gray()), Span::styled(format!(" {val} "), style)]).render(r, buf);
        self.hits.push((r, Hit::Field(f)));
    }

    fn status_line(&self, r: Rect, buf: &mut Buffer, st: &Status) {
        let held: Vec<&str> = st.held.iter().map(|k| k.label()).collect();
        let mut text = format!("{} [{}]  t={:.2}s ×{} {:.4} MHz {:.0} dBm", st.firmware, st.board, st.secs, st.speed, st.freq_hz as f64 / 1e6, st.rssi_dbm);
        if let Some((done, total)) = st.deploy {
            text += &format!("  deploying {done}/{total} ({}%)", done * 100 / total.max(1));
        }
        if !held.is_empty() {
            text += &format!("  held {}", held.join(" "));
        }
        if let Some(e) = &st.fault {
            text += &format!("  FAULT {e}");
        }
        if let Some(f) = self.focus {
            text += &format!("  [editing {f:?}: Esc leaves]");
        }
        if let Some((m, t)) = &self.toast {
            if t.elapsed() < Duration::from_secs(4) {
                text += &format!("  {m}");
            }
        }
        text += if self.releases { "  o firmware  ? help" } else { "  o firmware  ? help (taps: no key-release events)" };
        Line::from(text).style(Style::new().add_modifier(Modifier::REVERSED)).render(r, buf);
    }

    fn help_overlay(&self, area: Rect, buf: &mut Buffer) {
        let mut lines: Vec<Line> = vec!["Radio keys".bold().into()];
        lines.extend(KEYBINDINGS.iter().filter(|b| !b.2.is_empty()).map(|b| Line::from(format!("  {}", b.2))));
        lines.push("Emulator".bold().into());
        lines.extend(COMMAND_BINDINGS.iter().filter(|b| !b.2.is_empty()).map(|b| Line::from(format!("  {}", b.2))));
        lines.push("  ? / F1 = this help   o = load/deploy firmware   Ctrl-C = quit".into());
        lines.push("Signal generator / battery".bold().into());
        lines.push("  Tab / Shift-Tab = focus fields; ↑↓ move; Esc or any other key leaves".into());
        lines.push("  ←→ or -/+ step (12.5 kHz, 1 dB, next tone, 0x10)".into());
        lines.push("  PgUp/PgDn ×10 (1 MHz, 10 dB); type a value + Enter".into());
        lines.push("  Enter/Space toggles carrier and mode".into());
        lines.push("Mouse".bold().into());
        lines.push("  click keypad = press, release = release".into());
        lines.push("  click fields to focus/toggle; wheel steps".into());
        let h = (lines.len() as u16 + 2).min(area.height);
        let w = 60.min(area.width);
        let r = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
        Clear.render(r, buf);
        Paragraph::new(lines).block(Block::bordered().title(" help (? closes) ")).render(r, buf);
    }
}

fn tone_label(t: Tone) -> String {
    t.label()
}

/// UART1 log lines (newest last): runs of one direction, up to 8 bytes, hex + ASCII.
fn uart_lines(s: &Session, max: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur: Vec<u8> = Vec::new();
    let mut head: Option<(f64, bool)> = None;
    let flush = |out: &mut Vec<String>, head: Option<(f64, bool)>, cur: &mut Vec<u8>| {
        if let Some((t, dir)) = head {
            if !cur.is_empty() {
                let hex: Vec<String> = cur.iter().map(|b| format!("{b:02X}")).collect();
                let asc: String = cur.iter().map(|&b| if (0x20..0x7F).contains(&b) { b as char } else { '.' }).collect();
                out.push(format!("{t:7.2} {} {:<23} {asc}", if dir { '>' } else { '<' }, hex.join(" ")));
            }
        }
        cur.clear();
    };
    let start = s.uart1.bytes.len().saturating_sub(max * 8 + 8);
    for &(t, dir, b) in s.uart1.bytes.iter().skip(start) {
        let new = match head {
            Some((t0, d0)) => d0 != dir || cur.len() >= 8 || t - t0 > 0.05,
            None => true,
        };
        if new {
            flush(&mut out, head, &mut cur);
            head = Some((t, dir));
        }
        cur.push(b);
    }
    flush(&mut out, head, &mut cur);
    let n = out.len();
    out.split_off(n.saturating_sub(max))
}

static ENHANCED: AtomicBool = AtomicBool::new(false);

fn restore_extras() {
    let mut out = stdout();
    if ENHANCED.swap(false, Ordering::SeqCst) {
        let _ = execute!(out, PopKeyboardEnhancementFlags);
    }
    let _ = execute!(out, DisableMouseCapture);
}

/// Run the TUI until `q`, Ctrl-C, a CPU fault being dismissed with q, or `s.max_secs`.
///
/// Trace and note lines would be drawn over the interface, so they are held back and printed after it
/// closes. When stderr goes to a file they are written as they happen.
pub fn run(s: &mut Session, graphics: GraphicsMode) -> std::io::Result<()> {
    if !stderr().is_terminal() {
        return run_screen(s, graphics);
    }
    let (res, lines) = crate::diag::capture(|| run_screen(s, graphics));
    eprint!("{lines}");
    res
}

fn run_screen(s: &mut Session, graphics: GraphicsMode) -> std::io::Result<()> {
    let mut term = ratatui::try_init()?;
    // Query graphics support before enabling mouse/kitty keys and before reading any events.
    let gfx = Gfx::detect(graphics);
    // ratatui's hook restores raw mode and the alternate screen; also undo mouse/kitty first.
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_extras();
        prev(info);
    }));
    execute!(stdout(), EnableMouseCapture)?;
    let releases = terminal::supports_keyboard_enhancement().unwrap_or(false)
        && execute!(stdout(), PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::REPORT_EVENT_TYPES)).is_ok();
    ENHANCED.store(releases, Ordering::SeqCst);
    let mut app = App::new(releases);
    app.gfx = gfx;
    let frame = Duration::from_millis(33);
    let mut last = Instant::now() - frame;
    let res = (|| -> std::io::Result<()> {
        loop {
            let help = (app.help, app.fw.is_some());
            while event::poll(Duration::ZERO)? {
                let e = event::read()?;
                if matches!(e, Event::Resize(..)) && app.gfx.is_some() {
                    term.clear()?; // drop stale image pixels (sixel/iTerm2 aren't cells)
                }
                app.on_event(e, s);
            }
            if (app.help, app.fw.is_some()) != help && app.gfx.is_some() {
                term.clear()?; // repaint everything so the image comes back cleanly under/after the overlay
            }
            if app.quit {
                return Ok(());
            }
            if !s.advance() && s.status().fault.is_none() {
                return Ok(()); // reached --seconds
            }
            if last.elapsed() >= frame {
                last = Instant::now();
                term.draw(|f| app.draw(f, s))?;
            }
            event::poll(Duration::from_millis(3))?;
        }
    })();
    restore_extras();
    ratatui::restore();
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Board, Machine};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn session() -> Session {
        let mut app = vec![0u8; 16];
        app[0] = 0x80;
        app[1] = 0xFE;
        Session::new(Machine::new(Board::new(&app, Vec::new(), Vec::new())))
    }

    fn render(w: u16, h: u16, app: &mut App, s: &mut Session) -> Buffer {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| app.draw(f, s)).unwrap();
        t.backend().buffer().clone()
    }

    #[test]
    fn glass_widget_uses_half_blocks() {
        let mut px = vec![0u16; 128 * 128];
        px[0] = 0xF800; // (0,0) red: top half of cell (0,0)
        px[128 * 3 + 5] = 0x001F; // (5,3) blue: bottom half of cell (5,1)
        let mut buf = Buffer::empty(Rect::new(0, 0, 128, 64));
        Glass { px: &px, side: 128, src: (128, 128) }.render(buf.area, &mut buf);
        let c = &buf[(0, 0)];
        assert_eq!(c.symbol(), "▀");
        assert_eq!(c.fg, Color::Rgb(255, 0, 0));
        assert_eq!(c.bg, Color::Rgb(0, 0, 0));
        assert_eq!(buf[(5, 1)].bg, Color::Rgb(0, 0, 255));
        assert_eq!(buf[(127, 63)].symbol(), "▀");
    }

    #[test]
    fn scaled_glass_averages_instead_of_dropping() {
        // A 1-px white vertical line at x = 1 (odd column): point sampling at half scale drops it.
        let mut px = vec![0u16; 128 * 128];
        for y in 0..128 {
            px[y * 128 + 1] = 0xFFFF;
        }
        let mut buf = Buffer::empty(Rect::new(0, 0, 64, 32));
        Glass { px: &px, side: 64, src: (128, 128) }.render(buf.area, &mut buf);
        match buf[(0, 5)].fg {
            Color::Rgb(r, g, b) => assert!(r > 100 && g > 100 && b > 100, "line kept at half intensity, got {r},{g},{b}"),
            c => panic!("{c:?}"),
        }
    }

    #[test]
    fn layout_full_half_and_too_small() {
        let mut s = session();
        let mut app = App::new(false);
        let b = render(170, 70, &mut app, &mut s);
        assert_eq!(b[(1, 1)].symbol(), "▀");
        assert!(app.hits.iter().any(|h| h.1 == Hit::Key(RadioKey::Menu)));
        assert!(app.hits.iter().any(|h| h.1 == Hit::Field(Field::Freq)));
        // 80 × 40: the glass fits the height (side 74 → 74 × 37 cells) and averages pixels.
        let b = render(80, 40, &mut app, &mut s);
        assert_eq!(glass_side(Rect::new(0, 0, 80, 39)), 74);
        assert_eq!(b[(74, 37)].symbol(), "▀");
        assert_ne!(b[(75, 37)].symbol(), "▀");
        let b = render(40, 20, &mut app, &mut s);
        let text: String = (0..40).map(|x| b[(x, 0)].symbol().to_string()).collect();
        assert!(text.contains("terminal too small"), "{text}");
    }

    #[test]
    fn h8_glass_is_160_by_128() {
        // Half blocks: 160 px wide, 64 cell rows; a pixel at (159, 127) lands in the last cell.
        let mut px = vec![0u16; 160 * 128];
        px[127 * 160 + 159] = 0x001F;
        let mut buf = Buffer::empty(Rect::new(0, 0, 160, 64));
        Glass { px: &px, side: 160, src: (160, 128) }.render(buf.area, &mut buf);
        assert_eq!(buf[(159, 63)].bg, Color::Rgb(0, 0, 255));
        // Fits: 1:1 needs 160 + 2 columns beside the panel and 64 + 2 rows.
        assert_eq!(glass_side_src(Rect::new(0, 0, 200, 70), (160, 128)), 160);
        // Height-limited: 42 rows → 80 px high → 100 px wide.
        assert_eq!(glass_side_src(Rect::new(0, 0, 200, 42), (160, 128)), 100);
        // Images, 8 × 16 px cells: 60 × 30 cells = 480 × 480 px → ×3 = 480 × 384 px = 60 × 24 cells.
        assert_eq!(image_fit_src(60, 30, (8, 16), (160, 128)), Some((480, 60, 24)));
        let img = glass_image_src(&px, (160, 128), 320, 320, 256).to_rgba8();
        assert_eq!(img.get_pixel(319, 255).0, [0, 0, 255, 255]);
    }

    #[test]
    fn h8_session_draws_160_wide_glass() {
        let app_img = [0x80u8, 0xFE];
        let mut s = Session::new(Machine::new(Board::with_config(&app_img, Vec::new(), Vec::new(), &crate::boards::TD_H8B)));
        let mut app = App::new(false);
        let b = render(210, 70, &mut app, &mut s);
        let title: String = (0..40).map(|x| b[(x, 0)].symbol().to_string()).collect();
        assert!(title.contains("glass 1:1"), "{title}");
        assert_eq!(b[(160, 64)].symbol(), "▀", "last glass cell (border at x 0, y 0)");
        assert_ne!(b[(160, 65)].symbol(), "▀", "64 rows for 128 px");
    }

    #[test]
    fn image_fit_prefers_integer_scales() {
        // 8 × 16 px cells: 60 × 30 cells = 480 × 480 px → ×3 = 384 px = 48 × 24 cells.
        assert_eq!(image_fit(60, 30, (8, 16)), Some((384, 48, 24)));
        // Exactly 128 px fits → 1:1.
        assert_eq!(image_fit(16, 8, (8, 16)), Some((128, 16, 8)));
        // Less than 128 px: largest side (box-filtered), not rounded to 128.
        assert_eq!(image_fit(12, 30, (8, 16)), Some((96, 12, 6)));
        // Too small.
        assert_eq!(image_fit(4, 2, (8, 16)), None);
        // Non-square cells round the cell count up so the whole image is covered.
        assert_eq!(image_fit(100, 20, (7, 15)), Some((256, 37, 18)));
    }

    #[test]
    fn protocol_choice_and_fallback() {
        use GraphicsMode::*;
        assert_eq!(choose_protocol(Auto, Some(ProtocolType::Kitty)), Some(ProtocolType::Kitty));
        assert_eq!(choose_protocol(Auto, Some(ProtocolType::Halfblocks)), None);
        assert_eq!(choose_protocol(Auto, None), None);
        assert_eq!(choose_protocol(Kitty, None), Some(ProtocolType::Kitty));
        assert_eq!(choose_protocol(Sixel, Some(ProtocolType::Kitty)), Some(ProtocolType::Sixel));
        assert_eq!(choose_protocol(Halfblocks, Some(ProtocolType::Kitty)), None);
        assert_eq!("iterm".parse::<GraphicsMode>(), Ok(Iterm));
        assert!("png".parse::<GraphicsMode>().is_err());
        assert!(Gfx::detect(Halfblocks).is_none());
    }

    #[test]
    fn glass_image_nearest_neighbour_and_transparent_pad() {
        let mut px = vec![0u16; 128 * 128];
        px[0] = 0xF800;
        let img = glass_image(&px, 256, 260, 270).to_rgba8();
        assert_eq!(img.get_pixel(1, 1).0, [255, 0, 0, 255]); // ×2 block
        assert_eq!(img.get_pixel(2, 0).0, [0, 0, 0, 255]);
        assert_eq!(img.get_pixel(258, 0).0[3], 0); // padding is transparent
    }

    #[test]
    fn kitty_frames_alternate_ids() {
        assert_ne!(kitty_id(0), kitty_id(1));
        assert_eq!(kitty_id(0), kitty_id(2));
        let mut g = Gfx::new(ProtocolType::Kitty, (8, 16), false, true);
        let px = vec![0u16; 128 * 128];
        assert!(g.update(&px, (128, 128), 1, 128, 16, 8));
        assert_eq!(g.frames, 1);
        std::thread::sleep(GFX_MIN_FRAME + Duration::from_millis(5));
        assert!(g.update(&px, (128, 128), 2, 128, 16, 8));
        assert_eq!(g.frames, 2, "second frame uses the other id");
    }

    #[test]
    fn kitty_glass_emits_graphics_and_throttles() {
        let mut s = session();
        let mut app = App::new(false);
        app.gfx = Some(Gfx::new(ProtocolType::Kitty, (8, 16), false, false));
        let mut t = Terminal::new(TestBackend::new(170, 50)).unwrap();
        t.draw(|f| app.draw(f, &mut s)).unwrap();
        let b = t.backend().buffer().clone();
        assert!(b[(1, 1)].symbol().starts_with("\x1b_G"), "transmit in the first image cell");
        let (_, c, r) = image_fit(170 - 2 - PANEL_W, 47, (8, 16)).unwrap();
        assert_eq!((c, r), (80, 40)); // 1056 × 752 px available ⇒ ×5 = 640 px
        assert!(app.hits.iter().any(|h| h.1 == Hit::Field(Field::Freq)), "panel column still fits");
        // Same generation and geometry: no re-encode.
        let g = app.gfx.as_mut().unwrap();
        assert!(!g.update(&app.glass, (128, 128), app.glass_gen, 640, 80, 40));
        // New contents within the frame interval: throttled; new geometry: immediate.
        assert!(!g.update(&app.glass, (128, 128), app.glass_gen + 1, 640, 80, 40));
        assert!(g.update(&app.glass, (128, 128), app.glass_gen + 1, 512, 64, 32));
    }

    #[test]
    fn firmware_prompt_lists_completes_and_loads() {
        let d = std::env::temp_dir().join(format!("tidemu-fw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("stock")).unwrap();
        std::fs::create_dir_all(d.join("eeprom")).unwrap();
        std::fs::write(d.join("stock/240625.bin"), [0x80u8, 0xFE]).unwrap();
        std::fs::write(d.join("stock/250317.bin"), [0x80u8, 0xFE]).unwrap();
        std::fs::write(d.join("eeprom/ee.bin"), [0u8]).unwrap();
        let mut p = FwPrompt::new(&d);
        assert_eq!(p.list.len(), 2, "{:?}", p.list); // eeprom/ skipped
        p.path.push_str("st");
        p.complete();
        assert!(p.path.ends_with("/stock/"), "{}", p.path);
        p.path.push('2');
        p.complete();
        assert!(p.path.ends_with("/stock/2"), "{}", p.path); // common prefix of the two
        assert_eq!(p.list.len(), 2);

        let mut s = session();
        let mut app = App::new(false);
        app.fw = Some(FwPrompt::new(&d));
        let key = |c| KeyEvent::new(c, KeyModifiers::NONE);
        app.on_key(key(KeyCode::Down), &mut s);
        assert!(app.fw.as_ref().unwrap().path.ends_with("240625.bin"));
        let b = render(170, 50, &mut app, &mut s);
        let all: String = (0..50).flat_map(|y| (0..170).map(move |x| (x, y))).map(|p| b[p].symbol().to_string()).collect();
        assert!(all.contains("load firmware") && all.contains("240625.bin"));
        app.on_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL), &mut s);
        assert!(app.fw.as_ref().unwrap().deploy);
        app.on_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL), &mut s);
        app.on_key(key(KeyCode::Enter), &mut s);
        assert!(app.fw.is_none());
        assert_eq!(s.status().firmware, "240625.bin");
        // `o` opens it; Esc closes without acting.
        app.on_key(key(KeyCode::Char('o')), &mut s);
        assert!(app.fw.is_some());
        app.on_key(key(KeyCode::Esc), &mut s);
        assert!(app.fw.is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn mouse_press_and_release_keypad() {
        let mut s = session();
        let mut app = App::new(false);
        render(170, 70, &mut app, &mut s);
        let r = app.hits.iter().find(|h| h.1 == Hit::Key(RadioKey::D5)).unwrap().0;
        let ev = |kind| MouseEvent { kind, column: r.x + 1, row: r.y, modifiers: KeyModifiers::NONE };
        app.on_mouse(ev(MouseEventKind::Down(MouseButton::Left)), &mut s);
        assert_eq!(s.status().held, vec![RadioKey::D5]);
        app.on_mouse(ev(MouseEventKind::Up(MouseButton::Left)), &mut s);
        assert!(s.status().held.is_empty());
    }

    #[test]
    fn siggen_fields_step_and_type() {
        let mut s = session();
        let mut app = App::new(false);
        let key = |c| KeyEvent::new(c, KeyModifiers::NONE);
        app.on_key(key(KeyCode::Tab), &mut s);
        assert_eq!(app.focus, Some(Field::On));
        app.on_key(key(KeyCode::Enter), &mut s);
        assert!(s.signal().on);
        app.on_key(key(KeyCode::Down), &mut s);
        app.on_key(key(KeyCode::Down), &mut s);
        assert_eq!(app.focus, Some(Field::Freq));
        for c in "146.52".chars() {
            app.on_key(key(KeyCode::Char(c)), &mut s);
        }
        app.on_key(key(KeyCode::Enter), &mut s);
        assert_eq!(s.signal().freq_hz, 146_520_000);
        assert!(!s.signal().follow_tuned);
        app.on_key(key(KeyCode::Right), &mut s);
        assert_eq!(s.signal().freq_hz, 146_532_500);
        app.on_key(key(KeyCode::Down), &mut s);
        app.on_key(key(KeyCode::PageDown), &mut s);
        assert_eq!(s.signal().dbm, -80.0);
        app.on_key(key(KeyCode::Down), &mut s);
        app.on_key(key(KeyCode::Right), &mut s);
        assert_eq!(s.signal().tone, Tone::Ctcss(67.0));
        app.on_key(key(KeyCode::Char('q')), &mut s);
        assert!(app.quit, "q leaves the field and quits");
        app.quit = false;
        assert_eq!(app.focus, None);
        // Unfocused: m taps Menu (no release events), q quits.
        app.on_key(key(KeyCode::Char('m')), &mut s);
        assert_eq!(s.status().held, vec![RadioKey::Menu]);
        app.on_key(key(KeyCode::Char('q')), &mut s);
        assert!(app.quit);
    }

    #[test]
    fn kitty_release_events() {
        let mut s = session();
        let mut app = App::new(true);
        let mut k = KeyEvent::new(KeyCode::Char('5'), KeyModifiers::NONE);
        app.on_key(k, &mut s);
        assert_eq!(s.status().held, vec![RadioKey::D5]);
        k.kind = KeyEventKind::Release;
        app.on_key(k, &mut s);
        assert!(s.status().held.is_empty());
    }
}
