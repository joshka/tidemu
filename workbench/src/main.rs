// SPDX-License-Identifier: MIT OR Apache-2.0
//! tidemu workbench: run a TD-H3 firmware, change what the radio hears, and see what it did about it.
mod live;
mod theme;
mod trace;

use tidemu::board::{Board, Machine};
use tidemu::chip::bk4819::Settle;
use tidemu::ui::{Action, HostKey, RadioKey, Session, SigGen, radio_key_for};
use rune::{AppSpec, Color, Cx, El, FileDialogOptions, Key, KeyEvent, Pixels, Titlebar, Tx, col, el, row};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use theme::*;
use trace::Trace;

pub const LEFT: f32 = 296.0;
pub const RIGHT: f32 = 268.0;
const TOOLBAR: f32 = 52.0;
/// Shortest press a firmware's debounce reliably sees, in emulated seconds.
const MIN_HOLD: f64 = 0.12;

/// Battery ADC reading at start: about 7.6 V, a part-used pack.
const BATTERY: u16 = 3700;

pub struct App {
    /// Font chip contents, for firmware that draws its text from there.
    font: Vec<u8>,
    /// Settings memory each radio starts with. Changes stay in the running radio.
    eeprom: Vec<u8>,
    /// Images loaded so far, for the picker.
    recent: Vec<PathBuf>,
    pub session: Option<Session>,
    pub trace: Rc<RefCell<Trace>>,
    pub settle: Rc<Cell<Settle>>,
    /// Whether the shared FM/U4 data line rises when released.
    pub fm_pull_up: Rc<Cell<bool>>,
    /// The lower table shows assumptions instead of register changes.
    pub assuming: bool,
    /// The assumption picked in that table.
    pub picked: Option<&'static str>,
    injected: Rc<Cell<Option<f64>>>,
    pub lcd: Pixels,
    drawn: Option<u64>,
    firmware: String,
    loaded: PathBuf,
    picking: bool,
    message: Option<(String, Instant)>,
    pub scope: live::Scope,
    /// Keys held, with the emulated time each went down.
    pub pressed: BTreeMap<RadioKey, f64>,
    releases: Vec<(RadioKey, f64)>,
    focused: Cell<bool>,
}

impl App {
    fn new(font: Vec<u8>, eeprom: Vec<u8>) -> Self {
        App {
            font,
            eeprom,
            recent: Vec::new(),
            session: None,
            trace: Default::default(),
            settle: Rc::new(Cell::new(Settle::Measured)),
            fm_pull_up: Rc::new(Cell::new(true)),
            assuming: false,
            picked: None,
            injected: Default::default(),
            lcd: Pixels::new(),
            drawn: None,
            firmware: String::new(),
            loaded: PathBuf::new(),
            picking: false,
            message: None,
            scope: Default::default(),
            pressed: BTreeMap::new(),
            releases: Vec::new(),
            focused: Cell::new(true),
        }
    }

    fn say(&mut self, text: impl Into<String>) {
        self.message = Some((text.into(), Instant::now()));
    }

    /// Start a fresh radio on `path`. The current one keeps running if the file can't be used.
    fn load(&mut self, path: &Path) {
        let name = file_name(path);
        let read = || -> Result<Session, String> {
            let app = std::fs::read(path).map_err(|e| e.to_string())?;
            if app.is_empty() || app.len() > tidemu::ui::MAX_APP {
                return Err(format!("{} bytes isn't a TD-H3 firmware image", app.len()));
            }
            let mut board = Board::new(&app, self.font.clone(), self.eeprom.clone());
            board.bk.log_times = true;
            board.fm_sda_low = !self.fm_pull_up.get();
            Ok(Session::new(Machine::new(board)))
        };
        match read() {
            Ok(mut session) => {
                let trace = Rc::new(RefCell::new(Trace::default()));
                let (record, settle, fm_pull_up, injected) = (trace.clone(), self.settle.clone(), self.fm_pull_up.clone(), self.injected.clone());
                session.add_hook(move |m| {
                    m.board.bk.log_times = true;
                    m.board.bk.settle = settle.get();
                    m.board.fm_sda_low = !fm_pull_up.get();
                    record.borrow_mut().sample(m, injected.get());
                });
                // The signal generator and battery belong to the bench, so they survive a new firmware.
                session.apply(Action::SetBattery(self.session.as_ref().map_or(BATTERY, |old| old.status().battery_raw)));
                if let Some(old) = &self.session {
                    session.apply(Action::SetSignal(old.signal()));
                    session.apply(Action::SetSpeed(old.speed()));
                }
                self.trace = trace;
                self.session = Some(session);
                if !self.recent.iter().any(|p| p == path) {
                    self.recent.push(path.into());
                }
                self.firmware = name;
                self.loaded = path.into();
                self.drawn = None;
                self.pressed.clear();
                self.releases.clear();
                self.scope.held = None;
                self.picking = false;
                self.message = None;
            }
            Err(error) => self.say(format!("Couldn't load {name}: {error}")),
        }
    }

    pub fn act(&mut self, action: Action) {
        if let Some(session) = &mut self.session {
            session.apply(action);
        }
    }

    pub fn signal(&mut self, change: impl FnOnce(&mut SigGen)) {
        if let Some(session) = &mut self.session {
            let mut signal = session.signal();
            change(&mut signal);
            session.apply(Action::SetSignal(signal));
            self.injected.set(signal.on.then_some(signal.dbm));
        }
    }

    pub fn press(&mut self, key: RadioKey) {
        self.releases.retain(|r| r.0 != key);
        if self.pressed.contains_key(&key) || self.session.is_none() {
            return;
        }
        let now = self.trace.borrow().now;
        self.pressed.insert(key, now);
        self.trace.borrow_mut().key_down(key.label());
        self.act(Action::Press(key));
    }

    pub fn release(&mut self, key: RadioKey) {
        if let Some(&down) = self.pressed.get(&key) {
            self.releases.push((key, down + MIN_HOLD));
        }
    }

    /// Lift keys whose release is due. A paused radio's clock is stopped, so it lets go at once.
    fn settle_keys(&mut self) {
        let now = self.trace.borrow().now;
        let paused = self.session.as_ref().is_none_or(|s| s.paused());
        let due: Vec<_> = self.releases.iter().filter(|r| paused || r.1 <= now).map(|r| r.0).collect();
        self.releases.retain(|r| !due.contains(&r.0));
        for key in due {
            self.pressed.remove(&key);
            self.trace.borrow_mut().key_up(key.label());
            self.act(Action::Release(key));
        }
    }

    pub fn view_end(&self) -> f64 {
        self.scope.held.unwrap_or(self.trace.borrow().now)
    }

    pub fn pan(&mut self, seconds: f64) {
        let now = self.trace.borrow().now;
        let end = self.view_end() + seconds;
        self.scope.held = (end < now).then_some(end.max((now - trace::KEEP).max(0.0) + self.scope.span));
    }

    fn draw_lcd(&mut self) -> bool {
        let Some(session) = &self.session else { return false };
        let generation = session.glass_generation();
        if self.drawn == Some(generation) {
            return false;
        }
        let rgba = session
            .glass()
            .into_iter()
            .flat_map(|value| {
                let [r, g, b] = tidemu::ui::rgb888(value);
                [r, g, b, 255]
            })
            .collect::<Vec<_>>();
        self.lcd.set(128, 128, rgba);
        self.drawn = Some(generation);
        true
    }

    /// Run without the wall clock, for repeatable pictures and tests.
    fn run_to(&mut self, seconds: f64) {
        while self.trace.borrow().now < seconds {
            self.settle_keys();
            let Some(session) = &mut self.session else { return };
            let next = session.m.board.secs() + 0.001;
            if session.m.run_until(next).is_err() {
                return;
            }
            // Follow the receiver as Session::advance does.
            let signal = session.signal();
            if signal.on && signal.follow_tuned {
                session.apply(Action::SetSignal(signal));
            }
            session.m.board.bk.settle = self.settle.get();
            session.m.board.fm_sda_low = !self.fm_pull_up.get();
            self.trace.borrow_mut().sample(&mut session.m, self.injected.get());
        }
        self.draw_lcd();
    }
}

fn poll(app: &mut App, _: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    if app.message.as_ref().is_some_and(|m| m.1.elapsed() > Duration::from_secs(5)) {
        app.message = None;
        changed = true;
    }
    if !app.focused.get() {
        for key in app.pressed.keys().copied().collect::<Vec<_>>() {
            app.release(key);
        }
    }
    app.settle_keys();
    let before = app.trace.borrow().now;
    if let Some(session) = &mut app.session {
        session.advance();
        while let Some(message) = session.messages.pop_front() {
            app.message = Some((message, Instant::now()));
            changed = true;
        }
    }
    changed |= app.draw_lcd();
    // A paused radio with nothing pending needs no frames at all.
    let running = app.session.as_ref().is_some_and(|s| !s.paused());
    if running || !app.releases.is_empty() {
        tx.wake_after(Duration::from_millis(33));
    } else if app.message.is_some() {
        tx.wake_after(Duration::from_millis(250));
    }
    changed || app.trace.borrow().now != before
}

/// Host keys drive the radio, using the bindings every tidemu front end shares.
fn host_key(event: &KeyEvent) -> Option<RadioKey> {
    if event.mods.cmd || event.mods.ctrl || event.mods.alt {
        return None;
    }
    radio_key_for(match &event.key {
        Key::Text(s) if s == " " => HostKey::Space,
        Key::Text(s) => HostKey::Char(s.chars().next()?),
        Key::Enter => HostKey::Enter,
        Key::Backspace => HostKey::Backspace,
        Key::Escape => HostKey::Escape,
        Key::Up => HostKey::Up,
        Key::Down => HostKey::Down,
        _ => return None,
    })
}

fn open_dialog(tx: &mut Tx) {
    let options = FileDialogOptions { title: "Load Firmware".into(), filters: vec![("Firmware".into(), vec!["bin".into()])], ..Default::default() };
    tx.open_file(options, |s: &mut App, answer, _| {
        if let Ok(Some(path)) = answer {
            s.load(&path);
        }
    });
}

fn key_down(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.is_command('o') {
        open_dialog(tx);
        return true;
    }
    if event.is_command('p') {
        app.act(Action::TogglePause);
        return true;
    }
    match host_key(event) {
        Some(key) if !app.picking => {
            if !tx.key_repeat() {
                app.press(key);
            }
            true
        }
        _ => false,
    }
}

fn key_up(app: &mut App, event: &KeyEvent, _: &mut Tx) -> bool {
    if let Some(key) = host_key(event) {
        app.release(key);
    }
    false
}

fn toolbar(app: &App, ui: Ui, cx: &Cx<App>) -> El {
    let status = app.session.as_ref().map(|s| s.status());
    let paused = status.as_ref().is_some_and(|s| s.paused);
    let detail = match &status {
        Some(s) if s.fault.is_some() => "Stopped on a fault".into(),
        Some(s) if s.paused => format!("Paused at {:.1} s", s.secs),
        Some(s) => format!("Running, {:.1} s", s.secs),
        None => "No firmware loaded".into(),
    };
    let title = row()
        .key("firmware")
        .role("button")
        .label("Load firmware")
        .help("Load firmware")
        .focusable(true)
        .h(40.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(7.0)
        .fill(if app.picking { ui.key } else { Color::TRANSPARENT })
        .hover_fill(ui.key)
        .on_press(|s: &mut App| s.picking = !s.picking)
        .child(col().child(t(if app.firmware.is_empty() { "Load Firmware" } else { &app.firmware }, STRONG, ui.ink)).child(t(detail, SMALL, ui.dim)))
        .child(Glyph::Chevron.draw(ui.dim));
    let actions = if app.session.is_none() { el() } else {
        row()
        .gap(4.0)
        .center_y()
        .child(icon_button(ui, if paused { "Resume" } else { "Pause" }, if paused { Glyph::Play } else { Glyph::Pause }, paused, |s: &mut App, _| s.act(Action::TogglePause)))
        .child(icon_button(ui, "Power cycle", Glyph::Power, false, |s: &mut App, _| s.act(Action::PowerCycle)))
        .child(icon_button(ui, "Save display as PNG", Glyph::Camera, false, |s: &mut App, _| s.act(Action::Screenshot(None))))
    };
    let leading = cx.chrome_insets().leading.max(80.0);
    row()
        .key("toolbar")
        .w_full()
        .h(TOOLBAR)
        .center_y()
        .pl(leading)
        .pr(14.0)
        .fill(ui.chrome)
        .window_drag()
        .child(row().flex_basis(0.0).grow(1.0).child(title))
        .child(row().flex_basis(0.0).grow(1.0).pr(0.0).justify_end().child(actions).ml(-leading + 14.0).pl(leading - 14.0))
}

fn picker(app: &App, ui: Ui, cx: &Cx<App>) -> El {
    let mut list = col()
        .key("picker")
        .role("menu")
        .label("Load firmware")
        .absolute(cx.chrome_insets().leading.max(80.0), TOOLBAR - 4.0)
        .w(280.0)
        .padding(6.0)
        .radius(10.0)
        .fill(if ui.dark { ui.key } else { ui.well })
        .border(1.0, if ui.dark { ui.raised } else { ui.rule })
        .shadow(10.0, 30.0, Color::BLACK.alpha(if ui.dark { 0.5 } else { 0.2 }))
        .modal(true, |s: &mut App| s.picking = false);
    for path in &app.recent {
        let name = file_name(path);
        let current = app.loaded == *path;
        let load = path.clone();
        list = list.child(
            row()
                .key(format!("recent/{}", path.display()))
                .role("menuitem")
                .label(name.clone())
                .focusable(true)
                .w_full()
                .h(30.0)
                .px(10.0)
                .center_y()
                .radius(6.0)
                .hover_fill(ui.you_soft)
                .on_press(move |s: &mut App| s.load(&load))
                .child(el().grow(1.0).child(t(name, BODY, ui.ink)))
                .child(if current { t("Loaded", SMALL, ui.dim) } else { el() }),
        );
    }
    if !app.recent.is_empty() {
        list = list.child(el().h(11.0).w_full().py(5.0).px(10.0).child(hrule(ui).fill(if ui.dark { ui.raised } else { ui.rule })));
    }
    list.child(
        row()
            .key("open")
            .role("menuitem")
            .label("Open file")
            .focusable(true)
            .w_full()
            .h(30.0)
            .px(10.0)
            .center_y()
            .justify_between()
            .radius(6.0)
            .hover_fill(ui.you_soft)
            .on_press(|s: &mut App, tx: &mut Tx| {
                s.picking = false;
                open_dialog(tx);
            })
            .child(t("Open File…", BODY, ui.ink))
            .child(t("⌘O", BODY, ui.dim)),
    )
}

/// Before any firmware is loaded.
fn empty(ui: Ui, height: f32) -> El {
    col()
        .w_full()
        .h(height)
        .center()
        .gap(14.0)
        .child(t("Open a TD-H3 firmware image, or drop one here.", BODY, ui.dim))
        .child(button(ui, "Open File…", |_: &mut App, tx| open_dialog(tx)))
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

fn view(app: &App, cx: &mut Cx<App>) -> El {
    app.focused.set(cx.window_focused());
    let dark = match std::env::var("TIDEMU_APPEARANCE").as_deref() {
        Ok("dark") => true,
        Ok("light") => false,
        _ => cx.system_dark(),
    };
    let ui = Ui::new(dark);
    let height = cx.window_height() - TOOLBAR - 1.0;
    let body = if app.session.is_some() { live::view(app, ui, cx, height) } else { empty(ui, height) };
    let mut window = col()
        .w_full()
        .h_full()
        .fill(ui.well)
        .on_drop_files(|s: &mut App, files, _| match files {
            [path] => s.load(path),
            _ => s.say("Drop one firmware file at a time."),
        })
        .child(toolbar(app, ui, cx))
        .child(hrule(ui))
        .child(body);
    let fault = app.session.as_ref().and_then(|s| s.status().fault);
    if let Some(message) = fault.or_else(|| app.message.as_ref().map(|m| m.0.clone())) {
        window = window.child(
            row().absolute(0.0, cx.window_height() - 56.0).w_full().justify_center().child(
                row().h(34.0).px(16.0).center_y().radius(8.0).fill(ui.ink).shadow(6.0, 20.0, Color::BLACK.alpha(0.35)).role("status").child(t(message, BODY, ui.well)),
            ),
        );
    }
    if app.picking {
        window = window.child(picker(app, ui, cx));
    }
    window
}

/// Boot, press Menu, back out, then put a carrier on the air: something for every lane to show.
fn demo(app: &mut App) {
    app.run_to(5.0);
    app.press(RadioKey::Menu);
    app.run_to(5.2);
    app.release(RadioKey::Menu);
    app.run_to(6.3);
    app.press(RadioKey::Exit);
    app.run_to(6.5);
    app.release(RadioKey::Exit);
    app.run_to(7.6);
    app.signal(|g| (g.on, g.dbm) = (true, -72.0));
    app.run_to(9.2);
    app.signal(|g| g.dbm = -58.0);
    app.run_to(10.4);
    app.signal(|g| g.on = false);
    app.run_to(11.0);
    app.press(RadioKey::Up);
    app.run_to(11.15);
    app.release(RadioKey::Up);
    app.run_to(11.6);
    app.signal(|g| g.on = true);
    app.run_to(12.4);
}

type Scene = (&'static str, fn(&mut App));

/// Pictures to render with `--snap FILE --scene NAME`. They use the image given on the command line.
const SCENES: &[Scene] = &[
    ("live", |s| {
        demo(s);
        s.act(Action::TogglePause);
    }),
    ("cursor", |s| {
        demo(s);
        s.act(Action::TogglePause);
        s.scope.hover = Some(0.4375);
    }),
    ("assumptions", |s| {
        demo(s);
        s.act(Action::TogglePause);
        s.assuming = true;
    }),
    ("picker", |s| {
        demo(s);
        s.act(Action::TogglePause);
        s.picking = true;
    }),
];

const USAGE: &str = "usage: tidemu-workbench [IMAGE.bin] [--eeprom FILE] [--font FILE]";
const EEPROM: usize = 8192;

#[derive(Debug, Default, PartialEq)]
struct Arguments {
    image: Option<PathBuf>,
    eeprom: Option<PathBuf>,
    font: Option<PathBuf>,
}

/// Rune reads its own options (`--snap`, `--scene`, ...) from the same line, so those are passed over.
fn arguments(args: impl Iterator<Item = String>) -> Arguments {
    let (mut found, mut option) = (Arguments::default(), None);
    for arg in args {
        match option.take().as_deref() {
            Some("--eeprom") => found.eeprom = Some(arg.into()),
            Some("--font") => found.font = Some(arg.into()),
            Some(_) if !arg.starts_with("--") => {}
            _ if arg.starts_with("--") => option = Some(arg),
            _ => found.image = Some(arg.into()),
        }
    }
    found
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn read_eeprom(path: &Path) -> Result<Vec<u8>, String> {
    let eeprom = read(path)?;
    if eeprom.len() != EEPROM {
        return Err(format!("{}: {} bytes, but a TD-H3's settings memory is {EEPROM}", path.display(), eeprom.len()));
    }
    Ok(eeprom)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let arguments = arguments(std::env::args().skip(1));
    let eeprom = arguments.eeprom.as_deref().map(read_eeprom).transpose()?.unwrap_or_else(|| vec![0xff; EEPROM]);
    let mut font = arguments.font.as_deref().map(read).transpose()?.unwrap_or_default();
    if font.len() == 0x1FFE00 {
        font = tidemu::chip::font_rom::FontRom::from_nicsure_dump(&font);
    }
    let mut app = App::new(font, eeprom);
    if let Some(image) = arguments.image {
        app.load(&image);
    }
    AppSpec {
        min_size: Some((1080.0, 780.0)),
        poll: Some(poll),
        on_key: Some(key_down),
        scenes: SCENES,
        ..AppSpec::without_init("tidemu workbench", (1280.0, 820.0), view)
    }
    .with_state(app)
    .titlebar(Titlebar::new(TOOLBAR))
    .on_key_up_capture(key_up)
    .run();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The CI firmware: `make fetch-limehawk`.
    fn app() -> App {
        let image = Path::new(env!("CARGO_MANIFEST_DIR")).join("../downloads/td-h3-fw-0.71.1.bin");
        assert!(image.exists(), "run `make fetch-limehawk` first");
        let mut app = App::new(Vec::new(), vec![0xff; EEPROM]);
        app.load(&image);
        assert_eq!(app.firmware, "td-h3-fw-0.71.1.bin", "{:?}", app.message);
        app
    }

    #[test]
    fn the_fm_pull_up_setting_applies_before_the_first_instruction() {
        let mut app = app();
        let image = app.loaded.clone();
        assert!(!app.session.as_ref().unwrap().m.board.fm_sda_low);
        app.fm_pull_up.set(false);
        app.load(&image);
        assert!(app.session.as_ref().unwrap().m.board.fm_sda_low);
    }

    #[test]
    fn firmware_boots_and_answers_menu() {
        let mut app = app();
        app.run_to(5.0);
        let home = app.session.as_ref().unwrap().glass();
        app.press(RadioKey::Menu);
        app.run_to(5.3);
        app.release(RadioKey::Menu);
        app.run_to(6.0);
        assert_ne!(home, app.session.as_ref().unwrap().glass());
        assert!(app.pressed.is_empty());
    }

    #[test]
    fn arguments_leave_runes_options_alone() {
        let parse = |line: &str| arguments(line.split(' ').map(String::from));
        let image = Some("a.bin".into());
        assert_eq!(parse("a.bin --snap x.png --scene live"), Arguments { image: image.clone(), ..Default::default() });
        let all = Arguments { image, eeprom: Some("e.bin".into()), font: Some("f.bin".into()) };
        assert_eq!(parse("--font f.bin --scale 2 a.bin --eeprom e.bin"), all);
    }

    #[test]
    fn the_radio_starts_with_the_settings_it_was_given() {
        let mut app = app();
        app.eeprom[0x123] = 0x45;
        let image = app.loaded.clone();
        app.load(&image);
        assert_eq!(app.session.as_ref().unwrap().m.board.eeprom.dev.mem[0x123], 0x45);
    }

    #[test]
    fn a_quick_tap_is_held_long_enough_to_be_seen() {
        let mut app = app();
        app.run_to(1.0);
        app.press(RadioKey::Menu);
        app.release(RadioKey::Menu);
        app.run_to(1.05);
        assert!(app.pressed.contains_key(&RadioKey::Menu));
        app.run_to(1.2);
        assert!(app.pressed.is_empty());
        let trace = app.trace.borrow();
        let key = trace.keys.back().unwrap();
        assert!((key.up.unwrap() - key.down - MIN_HOLD).abs() < 0.003);
    }

    #[test]
    fn a_file_that_is_not_firmware_leaves_the_radio_running() {
        let mut app = app();
        app.load(Path::new("/dev/null"));
        assert_eq!(app.firmware, "td-h3-fw-0.71.1.bin");
        assert_eq!(app.recent.len(), 1);
        assert!(app.message.is_some());
    }

    #[test]
    fn the_carrier_reaches_the_firmware() {
        let mut app = app();
        app.run_to(4.0);
        app.signal(|g| (g.on, g.dbm) = (true, -60.0));
        app.run_to(5.0);
        let trace = app.trace.borrow();
        assert_eq!(trace::rssi_dbm(trace.last_read(0x67, 5.0).unwrap().value), -60.0);
        assert!(trace.levels.back().unwrap().squelch);
    }

    #[test]
    fn the_run_lists_known_assumptions_and_no_missed_retune() {
        let mut app = app();
        demo(&mut app);
        let relied = app.session.as_ref().unwrap().m.board.assumptions_relied();
        assert!(!relied.is_empty());
        assert!(relied.iter().all(|a| tidemu::assumptions::assumption(a.0).is_some()));
        assert!(app.trace.borrow().levels.iter().all(|l| l.stuck_hz.is_none()));
    }

    #[test]
    fn repeated_reads_become_one_change() {
        let mut app = app();
        app.run_to(4.0);
        let trace = app.trace.borrow();
        for pair in trace.changes.iter().filter(|c| c.reg == 0x67).collect::<Vec<_>>().windows(2) {
            assert_ne!(pair[0].value, pair[1].value);
        }
    }
}
