// SPDX-License-Identifier: MIT OR Apache-2.0
//! Front-end core shared by the TUI (ratatui) and the GUI (gpui).
//!
//! A front end owns a [`Session`]. Each frame it turns input into [`Action`]s, calls
//! [`Session::advance`] to run the emulation up to wall-clock time, then draws [`Session::glass`]
//! and [`Session::status`]. Everything that isn't drawing or input decoding lives here, so both
//! front ends behave the same: key holds/taps, pause and speed, power cycle, the signal
//! generator, battery level, UART log and screenshots.
//!
//! Host keyboard bindings are shared too: [`KEYBINDINGS`] is the one table both front ends use
//! (and show in their help).

pub mod keys;

pub use keys::{command_for, radio_key_for, Command, HostKey, RadioKey, COMMAND_BINDINGS, KEYBINDINGS};

use crate::board::{Machine, FSYS};
use crate::chip::bk4819::Signal;
use crate::png;
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How long a [`Action::Tap`] holds a key (front ends without key-release events).
pub const TAP_HOLD: Duration = Duration::from_millis(250);

/// A sub-tone carried by the signal generator.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tone {
    None,
    Ctcss(f64),
    /// DCS code as its octal value (D023 → 0o23), inverted flag.
    Dcs(u16, bool),
}

/// Standard EIA CTCSS tones (Hz), ascending.
pub const CTCSS_TONES: [f64; 50] = [
    67.0, 69.3, 71.9, 74.4, 77.0, 79.7, 82.5, 85.4, 88.5, 91.5, 94.8, 97.4, 100.0, 103.5, 107.2, 110.9,
    114.8, 118.8, 123.0, 127.3, 131.8, 136.5, 141.3, 146.2, 151.4, 156.7, 159.8, 162.2, 165.5, 167.9,
    171.3, 173.8, 177.3, 179.9, 183.5, 186.2, 189.9, 192.8, 196.6, 199.5, 203.5, 206.5, 210.7, 218.1,
    225.7, 229.1, 233.6, 241.8, 250.3, 254.1,
];

/// Standard DCS codes as octal values (D023 = 0o23), ascending.
pub const DCS_CODES: [u16; 104] = [
    0o023, 0o025, 0o026, 0o031, 0o032, 0o036, 0o043, 0o047, 0o051, 0o053, 0o054, 0o065, 0o071, 0o072,
    0o073, 0o074, 0o114, 0o115, 0o116, 0o122, 0o125, 0o131, 0o132, 0o134, 0o143, 0o145, 0o152, 0o155,
    0o156, 0o162, 0o165, 0o172, 0o174, 0o205, 0o212, 0o223, 0o225, 0o226, 0o243, 0o244, 0o245, 0o246,
    0o251, 0o252, 0o255, 0o261, 0o263, 0o265, 0o266, 0o271, 0o274, 0o306, 0o311, 0o315, 0o325, 0o331,
    0o332, 0o343, 0o346, 0o351, 0o356, 0o364, 0o365, 0o371, 0o411, 0o412, 0o413, 0o423, 0o431, 0o432,
    0o445, 0o446, 0o452, 0o454, 0o455, 0o462, 0o464, 0o465, 0o466, 0o503, 0o506, 0o516, 0o523, 0o526,
    0o532, 0o546, 0o565, 0o606, 0o612, 0o624, 0o627, 0o631, 0o632, 0o654, 0o662, 0o664, 0o703, 0o712,
    0o723, 0o731, 0o732, 0o734, 0o743, 0o754,
];

impl Tone {
    /// Position in the shared cycle: None, CTCSS tones, DCS normal, DCS inverted.
    fn index(self) -> usize {
        let n = CTCSS_TONES.len();
        match self {
            Tone::None => 0,
            Tone::Ctcss(f) => 1 + CTCSS_TONES.iter().position(|&t| t >= f - 0.05).unwrap_or(n - 1),
            Tone::Dcs(c, inv) => {
                let i = DCS_CODES.iter().position(|&d| d >= c).unwrap_or(DCS_CODES.len() - 1);
                1 + n + i + if inv { DCS_CODES.len() } else { 0 }
            }
        }
    }

    fn from_index(i: usize) -> Tone {
        let (n, d) = (CTCSS_TONES.len(), DCS_CODES.len());
        match i {
            0 => Tone::None,
            i if i <= n => Tone::Ctcss(CTCSS_TONES[i - 1]),
            i if i <= n + d => Tone::Dcs(DCS_CODES[i - 1 - n], false),
            i => Tone::Dcs(DCS_CODES[(i - 1 - n - d) % d], true),
        }
    }

    /// Step through the shared cycle None -> CTCSS 67.0..254.1 -> D023N..D754N -> D023I..D754I, wrapping.
    pub fn step(self, dir: i32) -> Tone {
        let len = (1 + CTCSS_TONES.len() + 2 * DCS_CODES.len()) as i64;
        Tone::from_index((self.index() as i64 + dir as i64).rem_euclid(len) as usize)
    }

    /// "off", "88.5 Hz", "D023N" / "D023I".
    pub fn label(self) -> String {
        match self {
            Tone::None => "off".into(),
            Tone::Ctcss(f) => format!("{f:.1} Hz"),
            Tone::Dcs(c, inv) => format!("D{c:03o}{}", if inv { 'I' } else { 'N' }),
        }
    }
}

impl SigGen {
    /// Frequency step for +/- (12.5 kHz).
    pub const FREQ_STEP_HZ: u64 = 12_500;
    /// Allowed level range (dBm).
    pub const DBM_RANGE: std::ops::RangeInclusive<f64> = -140.0..=0.0;
}

/// The interactive signal generator: one carrier the user controls live.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SigGen {
    pub on: bool,
    /// Track the receiver's tuned frequency instead of `freq_hz`.
    pub follow_tuned: bool,
    pub freq_hz: u64,
    pub dbm: f64,
    pub tone: Tone,
}

impl Default for SigGen {
    fn default() -> Self {
        SigGen { on: false, follow_tuned: true, freq_hz: 145_000_000, dbm: -70.0, tone: Tone::None }
    }
}

/// Everything a front end can ask the session to do.
#[derive(Clone, Debug)]
pub enum Action {
    Press(RadioKey),
    Release(RadioKey),
    /// Press and auto-release after [`TAP_HOLD`] (repeats extend the hold).
    Tap(RadioKey),
    TogglePause,
    /// Emulated seconds per wall-clock second (clamped to 0.1..=16).
    SetSpeed(f64),
    /// Power-cycle the radio (EEPROM contents survive).
    PowerCycle,
    /// Save a PNG of the glass (default path under $TIDEMU_OUT or /tmp/tidemu-out).
    Screenshot(Option<PathBuf>),
    SetSignal(SigGen),
    /// Battery ADC raw value (12-bit).
    SetBattery(u16),
    /// Queue bytes to the cable UART (UART1) RX.
    SendUart1(Vec<u8>),
    /// Replace the app image in code memory (0xFF beyond the file) and power-cycle; EEPROM kept.
    LoadFirmware(PathBuf),
    /// Flash an app image through the real bootloader: power on with PTT-A held, run the
    /// A0/A1/A2 protocol over UART1 with [`crate::host::FlashHost`], let the bootloader reset
    /// into the new app. Progress in [`Status::deploy`].
    DeployFirmware(PathBuf),
}

/// Largest app image (the bootloader owns 0xF800..).
pub const MAX_APP: usize = 0xF800;

/// Default bootloader image when the session has none (`--boot`): `$TIDEMU_IMAGES/td-h3/bootloader/h3bootloader.bin`,
/// `None` when `TIDEMU_IMAGES` isn't set. The dump lacks its first byte (0x02), which is prepended.
pub fn default_bootloader_path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("TIDEMU_IMAGES")?).join("td-h3/bootloader/h3bootloader.bin"))
}

struct Deploy {
    host: crate::host::FlashHost,
    name: String,
    release_at: f64,
    released: bool,
    give_up_at: f64,
}

fn file_name(p: &std::path::Path) -> String {
    p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

/// A snapshot for drawing status panels.
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub secs: f64,
    pub speed: f64,
    pub paused: bool,
    /// Wall-clock ratio actually achieved (emulated / real) over the last second.
    pub achieved_speed: f64,
    pub freq_hz: u64,
    pub rx: bool,
    pub tx: bool,
    pub rssi_dbm: f64,
    /// The BK4819 model's squelch state (REG_0C bit 1).
    pub squelch_open: bool,
    /// REG_0C sub-tone match bits (15:14 CDCSS, 11:10 CTC).
    pub subtone_bits: u16,
    /// Watched outputs by name, in board `cfg.watched` order (TD-H3: [`crate::board::WATCHED`]): RX/TX LEDs, AMP, RF enables, TORCH, KEY-LIGHT.
    /// The value is the raw line level (high = true), as in scenarios and `--log-pins`.
    pub outputs: Vec<(&'static str, bool)>,
    /// The same outputs as (display label, function active), with active-low lines inverted:
    /// the RF path enables (`*-EN`) are active-low [inferred], so "VHF-TX" is active when P4.5 is low. Front ends show this, not `outputs`.
    pub functions: Vec<(&'static str, bool)>,
    pub backlight_pct: u32,
    pub display_on: bool,
    pub held: Vec<RadioKey>,
    pub signal: SigGen,
    pub battery_raw: u16,
    pub resets: usize,
    pub fault: Option<String>,
    /// File name of the running app image.
    pub firmware: String,
    /// Board config name (boards.rs), e.g. "td-h3".
    pub board: &'static str,
    /// Model label, e.g. "TD-H3", "TD-H8 rev B", "TID-700".
    pub model: &'static str,
    /// The board has a PTT-B side key (the TD-H3 does, the H8 doesn't).
    pub has_pttb: bool,
    /// Side controls to draw for this board (`RadioKey::SIDE` or `SIDE_H8`).
    pub side_keys: Vec<RadioKey>,
    /// While deploying: (blocks acked, total blocks).
    pub deploy: Option<(usize, usize)>,
    /// Speaker audible: amp (P4.3) on and at least one source feeding the AUDIO net (src/audio.rs).
    pub speaker_audible: bool,
    /// Active audio sources: "bk4819" (REG_30 AF DAC + REG_47 AF type), "rda5807" (unmuted), "beep" (P4.6).
    pub audio_sources: Vec<&'static str>,
}

impl Status {
    /// Is the named function active (see `functions`)? Accepts the display label.
    pub fn function(&self, label: &str) -> bool {
        self.functions.iter().any(|(n, v)| *n == label && *v)
    }

    pub fn output(&self, name: &str) -> bool {
        self.outputs.iter().any(|(n, v)| *n == name && *v)
    }
}

/// Recent UART traffic for a log panel.
#[derive(Default, Clone)]
pub struct UartLog {
    /// (emulated time, direction: true = radio→host, byte)
    pub bytes: VecDeque<(f64, bool, u8)>,
    seen_tx: usize,
}

const UART_LOG_MAX: usize = 4096;

pub struct Session {
    pub m: Machine,
    paused: bool,
    speed: f64,
    /// Wall-clock anchor: emulated time `sim0` corresponds to `wall0`.
    wall0: Instant,
    sim0: f64,
    taps: BTreeMap<RadioKey, Instant>,
    signal: SigGen,
    /// Index of the signal generator's entry in `bk.signals`.
    sig_index: Option<usize>,
    battery_raw: u16,
    pub uart1: UartLog,
    /// Called after every 1 ms emulated slice (TCP bridges, scripted hosts).
    hooks: Vec<Box<dyn FnMut(&mut Machine)>>,
    /// Stop advancing at this emulated time.
    pub max_secs: f64,
    rate_mark: (Instant, f64),
    achieved: f64,
    fault: Option<String>,
    /// Short user-facing messages (e.g. "saved /tmp/…png"); front ends drain and display them.
    pub messages: VecDeque<String>,
    /// File name of the running app image (front ends may set it from `--app`).
    pub firmware: String,
    deploy: Option<Deploy>,
}

impl Session {
    pub fn new(m: Machine) -> Self {
        let battery_raw = *m.board.adc_values.get(&8).unwrap_or(&0xD00);
        let now = Instant::now();
        let sim0 = m.board.secs();
        Session {
            m,
            paused: false,
            speed: 1.0,
            wall0: now,
            sim0,
            taps: BTreeMap::new(),
            signal: SigGen::default(),
            sig_index: None,
            battery_raw,
            uart1: UartLog::default(),
            hooks: Vec::new(),
            max_secs: f64::MAX,
            rate_mark: (now, sim0),
            achieved: 0.0,
            fault: None,
            messages: VecDeque::new(),
            firmware: "app".into(),
            deploy: None,
        }
    }

    /// Run `f` after every emulated millisecond.
    pub fn add_hook(&mut self, f: impl FnMut(&mut Machine) + 'static) {
        self.hooks.push(Box::new(f));
    }

    fn reanchor(&mut self) {
        self.wall0 = Instant::now();
        self.sim0 = self.m.board.secs();
    }

    pub fn apply(&mut self, a: Action) {
        match a {
            Action::Press(k) => {
                self.taps.remove(&k);
                self.set_key(k, true);
            }
            Action::Release(k) => {
                self.taps.remove(&k);
                self.set_key(k, false);
            }
            Action::Tap(k) => {
                self.set_key(k, true);
                self.taps.insert(k, Instant::now() + TAP_HOLD);
            }
            Action::TogglePause => {
                self.paused = !self.paused;
                self.reanchor();
            }
            Action::SetSpeed(s) => {
                self.speed = s.clamp(0.1, 16.0);
                self.reanchor();
            }
            Action::PowerCycle => {
                self.m.power_on();
                self.messages.push_back("power cycled".into());
            }
            Action::Screenshot(p) => {
                let path = p.unwrap_or_else(|| {
                    let dir = PathBuf::from(std::env::var("TIDEMU_OUT").unwrap_or("/tmp/tidemu-out".into()));
                    dir.join(format!("shot-{:.2}s.png", self.m.board.secs()))
                });
                let msg = match self.save_png(&path) {
                    Ok(()) => format!("saved {}", path.display()),
                    Err(e) => format!("screenshot failed: {e}"),
                };
                self.messages.push_back(msg);
            }
            Action::SetSignal(g) => {
                self.signal = g;
                self.sync_signal();
            }
            Action::SetBattery(v) => {
                self.battery_raw = v.min(0xFFF);
                self.m.board.adc_values.insert(8, self.battery_raw);
            }
            Action::SendUart1(bytes) => {
                for &b in &bytes {
                    self.uart1.bytes.push_back((self.m.board.secs(), false, b));
                }
                self.m.board.uart1.rx.extend(bytes);
            }
            Action::LoadFirmware(p) => match read_app(&p) {
                Ok(img) => {
                    self.load_app(&img);
                    self.firmware = file_name(&p);
                    self.messages.push_back(format!("loaded {} ({} bytes)", self.firmware, img.len()));
                }
                Err(e) => self.messages.push_back(e),
            },
            Action::DeployFirmware(p) => {
                if let Err(e) = self.start_deploy(&p) {
                    self.messages.push_back(format!("deploy failed: {e}"));
                }
            }
        }
    }

    fn load_app(&mut self, img: &[u8]) {
        let code = &mut self.m.board.cpu_code;
        code[..MAX_APP].fill(0xFF);
        code[..img.len()].copy_from_slice(img);
        self.deploy = None;
        self.fault = None;
        self.m.power_on();
    }

    fn start_deploy(&mut self, p: &std::path::Path) -> Result<(), String> {
        let img = read_app(p)?;
        if self.m.board.boot_image.is_none() {
            let bp = default_bootloader_path().ok_or("no bootloader image: pass --boot or set TIDEMU_IMAGES")?;
            let mut b = std::fs::read(&bp).map_err(|e| format!("bootloader {}: {e} (pass --boot or set TIDEMU_IMAGES)", bp.display()))?;
            b.insert(0, 0x02);
            self.m.board.boot_image = Some(b);
        }
        let mut host = crate::host::FlashHost::new(&img);
        host.skip_tx(self.m.board.uart1.tx.len());
        self.fault = None;
        self.set_key(RadioKey::PttA, true);
        self.m.power_on();
        let t = self.m.board.secs();
        let total = host.blocks();
        self.deploy = Some(Deploy { host, name: file_name(p), release_at: t + 0.3, released: false, give_up_at: t + 3.0 });
        self.messages.push_back(format!("deploying {} via the bootloader ({total} blocks)", file_name(p)));
        Ok(())
    }

    fn poll_deploy(&mut self) {
        let Some(d) = self.deploy.as_mut() else { return };
        let t = self.m.board.secs();
        d.host.poll(&mut self.m.board);
        let release = !d.released && t >= d.release_at;
        d.released |= release;
        if release {
            self.set_key(RadioKey::PttA, false);
        }
        let d = self.deploy.as_mut().unwrap();
        let timed_out = d.host.acks == 0 && !d.host.done && t >= d.give_up_at;
        if d.host.done || timed_out {
            let d = self.deploy.take().unwrap();
            if !d.released {
                self.set_key(RadioKey::PttA, false);
            }
            if d.host.acks == d.host.blocks() {
                self.firmware = d.name.clone();
                self.messages.push_back(format!("deployed {} ({} blocks acked)", d.name, d.host.acks));
            } else if timed_out {
                self.messages.push_back("deploy failed: the bootloader didn't answer (no A5 / A3 within 3 s)".into());
            } else {
                let why = d.host.log.last().cloned().unwrap_or_default();
                self.messages.push_back(format!("deploy failed after {} of {} blocks: {why}", d.host.acks, d.host.blocks()));
            }
        }
    }

    fn set_key(&mut self, k: RadioKey, down: bool) {
        let b = &mut self.m.board;
        match k.matrix() {
            Some(pos) => {
                if down {
                    b.keys.insert(pos);
                } else {
                    b.keys.remove(&pos);
                }
            }
            None => b.ptt = down, // jack PTT (P1.1)
        }
        b.update_pins();
    }

    fn sync_signal(&mut self) {
        let g = self.signal;
        let freq = if g.follow_tuned { self.m.board.tuned_hz() } else { g.freq_hz };
        let (ctcss, dcs, inv) = match g.tone {
            Tone::None => (None, None, false),
            Tone::Ctcss(f) => (Some(f), None, false),
            Tone::Dcs(c, i) => (None, Some(c), i),
        };
        let sig = Signal {
            t_on: if g.on { 0.0 } else { f64::MAX },
            t_off: f64::MAX,
            freq,
            dbm: g.dbm,
            ctcss,
            dcs,
            dcs_inv: inv,
            width: 5000,
        };
        let sigs = &mut self.m.board.bk.signals;
        match self.sig_index {
            Some(i) if i < sigs.len() => sigs[i] = sig,
            _ => {
                sigs.push(sig);
                self.sig_index = Some(sigs.len() - 1);
            }
        }
    }

    /// Run the emulation up to the wall clock (× speed), in 1 ms slices, and expire taps.
    /// Call once per frame. Returns false once the machine has faulted or reached `max_secs`.
    pub fn advance(&mut self) -> bool {
        let now = Instant::now();
        let due: Vec<RadioKey> = self.taps.iter().filter(|(_, t)| **t <= now).map(|(k, _)| *k).collect();
        for k in due {
            self.taps.remove(&k);
            self.set_key(k, false);
        }
        if self.fault.is_some() {
            return false;
        }
        if !self.paused {
            let target = (self.sim0 + self.wall0.elapsed().as_secs_f64() * self.speed).min(self.max_secs);
            // Don't try to catch up more than 100 ms per frame (a stalled frame shouldn't freeze the UI).
            let target = target.min(self.m.board.secs() + 0.1 * self.speed.max(1.0));
            while self.m.board.secs() < target {
                let t = self.m.board.secs() + 0.001;
                if let Err(f) = self.m.run_until(t) {
                    self.messages.push_back(format!("CPU fault: {f}"));
                    self.fault = Some(f);
                    return false;
                }
                if self.signal.on && self.signal.follow_tuned && self.m.board.tuned_hz() != self.current_sig_freq() {
                    self.sync_signal();
                }
                self.poll_deploy();
                for h in self.hooks.iter_mut() {
                    h(&mut self.m);
                }
            }
            // If we fell behind (slow host), drop the backlog instead of spiralling.
            if self.sim0 + self.wall0.elapsed().as_secs_f64() * self.speed - self.m.board.secs() > 0.2 {
                self.reanchor();
            }
        }
        self.collect_uart();
        let (t0, s0) = self.rate_mark;
        let dt = t0.elapsed().as_secs_f64();
        if dt >= 1.0 {
            self.achieved = (self.m.board.secs() - s0) / dt;
            self.rate_mark = (Instant::now(), self.m.board.secs());
        }
        self.m.board.secs() < self.max_secs
    }

    fn current_sig_freq(&self) -> u64 {
        self.sig_index.and_then(|i| self.m.board.bk.signals.get(i)).map(|s| s.freq).unwrap_or(0)
    }

    fn collect_uart(&mut self) {
        let t = self.m.board.secs();
        let tx = &self.m.board.uart1.tx;
        for &b in &tx[self.uart1.seen_tx..] {
            self.uart1.bytes.push_back((t, true, b));
        }
        self.uart1.seen_tx = tx.len();
        while self.uart1.bytes.len() > UART_LOG_MAX {
            self.uart1.bytes.pop_front();
        }
    }

    /// The glass as RGB565, row-major, `glass_size()` pixels (128 × 128 on the TD-H3, 160 × 128 on the H8);
    /// black while the display is off or asleep.
    pub fn glass(&self) -> Vec<u16> {
        let lcd = &self.m.board.lcd;
        if lcd.display_on && !lcd.sleeping {
            lcd.glass_565()
        } else {
            let (w, h) = lcd.glass_size();
            vec![0; w * h]
        }
    }

    /// Glass size (width, height) in pixels, from the board (`boards.rs` glass mode).
    pub fn glass_size(&self) -> (u16, u16) {
        let (w, h) = self.m.board.lcd.glass_size();
        (w as u16, h as u16)
    }

    pub fn glass_generation(&self) -> u64 {
        self.m.board.lcd.gen ^ ((self.m.board.lcd.display_on as u64) << 63)
    }

    pub fn status(&self) -> Status {
        let b = &self.m.board;
        let outputs: Vec<(&'static str, bool)> = b.cfg.watched
            .iter()
            .map(|&(p, bit, name)| (name, b.tris[p] >> bit & 1 == 1 && b.latch[p] >> bit & 1 == 1))
            .collect();
        let functions = outputs
            .iter()
            .map(|&(name, high)| match function_label(name) {
                (label, true) => (label, b.tris_of(name) && !high),
                (label, false) => (label, high),
            })
            .collect();
        let mut held: Vec<RadioKey> = RadioKey::ALL.iter().copied().filter(|k| match k.matrix() {
            Some(pos) => b.keys.contains(&pos),
            None => b.ptt,
        }).collect();
        held.dedup();
        Status {
            secs: b.secs(),
            speed: self.speed,
            paused: self.paused,
            achieved_speed: self.achieved,
            freq_hz: b.tuned_hz(),
            rx: b.rf_rx_on(),
            tx: b.rf_tx_on(),
            rssi_dbm: b.rf_dbm(),
            squelch_open: if b.cfg.rf == crate::boards::Rf::At1846s { b.at.squelch_open() } else { b.bk.regs[0x0C] & 2 != 0 },
            subtone_bits: b.bk.regs[0x0C] & 0xCC00,
            outputs,
            functions,
            backlight_pct: b.backlight_pct(),
            display_on: b.lcd.display_on && !b.lcd.sleeping,
            held,
            signal: self.signal,
            battery_raw: self.battery_raw,
            resets: self.m.resets.len(),
            fault: self.fault.clone(),
            firmware: self.firmware.clone(),
            board: b.cfg.name,
            model: b.cfg.model,
            has_pttb: (b.cfg.key_map)((crate::board::ROW_GND, 1)).is_some(),
            side_keys: if (b.cfg.key_map)((crate::board::ROW_GND, 3)).is_some_and(|p| p != (crate::board::ROW_GND, 3)) { RadioKey::SIDE_H8.to_vec() } else { RadioKey::SIDE.to_vec() },
            deploy: self.deploy.as_ref().map(|d| (d.host.acks, d.host.blocks())),
            speaker_audible: b.audio.audible(b.secs()),
            audio_sources: b.audio.sources(b.secs()),
        }
    }

    pub fn save_png(&self, path: &std::path::Path) -> Result<(), String> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let rgb: Vec<u8> = self.glass().iter().flat_map(|&c| rgb888(c)).collect();
        let (w, h) = self.m.board.lcd.glass_size();
        std::fs::write(path, png::encode_rgb(w, h, &rgb, 3)).map_err(|e| e.to_string())
    }

    pub fn paused(&self) -> bool {
        self.paused
    }
    pub fn speed(&self) -> f64 {
        self.speed
    }
    pub fn signal(&self) -> SigGen {
        self.signal
    }
}

/// Display label for a watched output and whether it is active-low.
pub fn function_label(name: &'static str) -> (&'static str, bool) {
    match name {
        "VHF-RX-EN" => ("VHF-RX", true),
        "VHF-TX-EN" => ("VHF-TX", true),
        "UHF-TX-EN" => ("UHF-TX", true),
        "UHF-RX-EN" => ("UHF-RX", true),
        "RX-LED-UHF" => ("RX-LED-U", false),
        "TX-LED-UHF" => ("TX-LED-U", false),
        "RX-LED-VHF" => ("RX-LED-V", false),
        "TX-LED-VHF" => ("TX-LED-V", false),
        other => (other, false),
    }
}

/// RGB565 → [r, g, b].
pub fn rgb888(c: u16) -> [u8; 3] {
    let (r, g, b) = ((c >> 11) & 31, (c >> 5) & 63, c & 31);
    [(r * 255 / 31) as u8, (g * 255 / 63) as u8, (b * 255 / 31) as u8]
}

fn read_app(p: &std::path::Path) -> Result<Vec<u8>, String> {
    let img = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    if img.len() > MAX_APP {
        return Err(format!("{}: {} bytes is larger than the app area ({MAX_APP:#x} bytes)", p.display(), img.len()));
    }
    if img.is_empty() {
        return Err(format!("{}: empty file", p.display()));
    }
    Ok(img)
}

#[allow(dead_code)]
const _FSYS: u64 = FSYS;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Board;

    fn session() -> Session {
        // SJMP $ at 0: an idle CPU is enough to exercise the session plumbing.
        let mut app = vec![0u8; 16];
        app[0] = 0x80;
        app[1] = 0xFE;
        Session::new(Machine::new(Board::new(&app, Vec::new(), Vec::new())))
    }

    #[test]
    fn status_model_backlight_and_side_keys_follow_the_board() {
        let app = [0x80u8, 0xFE];
        let s = Session::new(Machine::new(Board::new(&app, Vec::new(), Vec::new())));
        assert_eq!((s.status().model, s.status().has_pttb), ("TD-H3", true));
        // Rev B: PG3 duty / period (PWMD3 0xF146, PWMP3 0xF136).
        let mut s = Session::new(Machine::new(Board::with_config(&app, Vec::new(), Vec::new(), &crate::boards::TD_H8B)));
        s.m.board.xsfr[0x146] = 100;
        s.m.board.xsfr[0x136] = 200;
        let st = s.status();
        assert_eq!((st.model, st.has_pttb, st.backlight_pct), ("TD-H8 rev B", false, 50));
        // Rev A: P4.3 GPIO.
        let mut s = Session::new(Machine::new(Board::with_config(&app, Vec::new(), Vec::new(), &crate::boards::TD_H8A)));
        assert_eq!(s.status().backlight_pct, 0);
        s.m.board.tris[4] |= 0x08;
        s.m.board.latch[4] |= 0x08;
        assert_eq!((s.status().model, s.status().backlight_pct), ("TD-H8 rev A", 100));
        let s = Session::new(Machine::new(Board::with_config(&app, Vec::new(), Vec::new(), &crate::boards::TID_700)));
        assert_eq!(s.status().model, "TID-700");
    }

    #[test]
    fn glass_size_follows_the_board() {
        let app = [0x80u8, 0xFE];
        let s = Session::new(Machine::new(Board::new(&app, Vec::new(), Vec::new())));
        assert_eq!((s.glass_size(), s.glass().len()), ((128, 128), 128 * 128));
        let s = Session::new(Machine::new(Board::with_config(&app, Vec::new(), Vec::new(), &crate::boards::TD_H8B)));
        assert_eq!((s.glass_size(), s.glass().len()), ((160, 128), 160 * 128));
    }

    #[test]
    fn keys_press_release_and_jack() {
        let mut s = session();
        s.apply(Action::Press(RadioKey::Menu));
        assert_eq!(s.status().held, vec![RadioKey::Menu]);
        s.apply(Action::Release(RadioKey::Menu));
        assert!(s.status().held.is_empty());
        s.apply(Action::Press(RadioKey::Jack));
        assert!(s.m.board.ptt);
    }

    #[test]
    fn tap_expires() {
        let mut s = session();
        s.apply(Action::Tap(RadioKey::D5));
        assert_eq!(s.status().held, vec![RadioKey::D5]);
        std::thread::sleep(TAP_HOLD + Duration::from_millis(20));
        s.advance();
        assert!(s.status().held.is_empty());
    }

    #[test]
    fn signal_generator_follows_tuned_frequency() {
        let mut s = session();
        s.m.board.bk.regs[0x30] = 0xBFF1;
        s.m.board.bk.regs[0x38] = (14_400_000u32 & 0xFFFF) as u16;
        s.m.board.bk.regs[0x39] = (14_400_000u32 >> 16) as u16;
        s.apply(Action::SetSignal(SigGen { on: true, dbm: -60.0, ..SigGen::default() }));
        assert_eq!(s.m.board.bk.signals.len(), 1);
        assert_eq!(s.m.board.bk.signals[0].freq, 144_000_000);
        s.m.board.bk.now = 1.0;
        assert!((s.status().rssi_dbm + 60.0).abs() < 0.01);
        s.apply(Action::SetSignal(SigGen { on: false, ..s.signal() }));
        assert_eq!(s.m.board.bk.signals.len(), 1, "the generator reuses its entry");
        assert!((s.status().rssi_dbm + 125.0).abs() < 0.01);
    }

    #[test]
    fn tone_cycle_wraps_and_labels() {
        assert_eq!(Tone::None.step(1), Tone::Ctcss(67.0));
        assert_eq!(Tone::None.step(-1), Tone::Dcs(0o754, true));
        assert_eq!(Tone::Ctcss(254.1).step(1), Tone::Dcs(0o23, false));
        assert_eq!(Tone::Dcs(0o754, false).step(1), Tone::Dcs(0o23, true));
        assert_eq!(Tone::Dcs(0o754, true).step(1), Tone::None);
        assert_eq!(Tone::Dcs(0o23, true).label(), "D023I");
        assert_eq!(Tone::Ctcss(88.5).label(), "88.5 Hz");
        let mut t = Tone::None;
        for _ in 0..(1 + 50 + 208) {
            t = t.step(1);
        }
        assert_eq!(t, Tone::None);
    }

    #[test]
    fn load_firmware_replaces_app_and_runs_it() {
        let mut s = session();
        let dir = std::env::temp_dir().join(format!("tidemu-load-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // MOV A,#0x5A; MOV 0x30,A; SJMP $
        let p = dir.join("tiny.bin");
        std::fs::write(&p, [0x74, 0x5A, 0xF5, 0x30, 0x80, 0xFE]).unwrap();
        s.m.board.cpu_code[0x100] = 0x12;
        s.apply(Action::LoadFirmware(p.clone()));
        assert_eq!(s.status().firmware, "tiny.bin");
        assert_eq!(s.m.board.cpu_code[0x100], 0xFF, "beyond the file is erased");
        s.m.run_until(0.001).unwrap();
        assert_eq!(s.m.cpu.iram[0x30], 0x5A);
        let big = dir.join("big.bin");
        std::fs::write(&big, vec![0u8; MAX_APP + 1]).unwrap();
        s.apply(Action::LoadFirmware(big));
        assert!(s.messages.back().unwrap().contains("larger"));
        assert_eq!(s.status().firmware, "tiny.bin");
    }

    /// Deploy stock 240625 through the real bootloader (skipped when the images aren't present).
    #[test]
    fn deploy_through_bootloader() {
        let boot = default_bootloader_path().filter(|p| p.exists());
        let app = std::env::var_os("TIDEMU_IMAGES").map(|d| PathBuf::from(d).join("td-h3/stock/240625.bin")).filter(|p| p.exists());
        let (Some(_), Some(app)) = (boot, app) else {
            eprintln!("skipping: no images");
            return;
        };
        let mut s = session();
        s.apply(Action::DeployFirmware(app.clone()));
        let total = s.status().deploy.expect("deploying").1;
        let mut t = 0.0;
        while s.status().deploy.is_some() && t < 120.0 {
            t += 0.001;
            s.m.run_until(t).unwrap();
            s.poll_deploy();
        }
        let msgs: Vec<_> = s.messages.iter().cloned().collect();
        assert_eq!(s.status().firmware, "240625.bin", "{msgs:?}");
        assert!(msgs.last().unwrap().contains(&format!("{total} blocks acked")), "{msgs:?}");
        assert_eq!(&s.m.board.cpu_code[..0x100], &std::fs::read(&app).unwrap()[..0x100]);
    }

    #[test]
    fn pause_stops_time() {
        let mut s = session();
        s.apply(Action::TogglePause);
        std::thread::sleep(Duration::from_millis(30));
        s.advance();
        assert_eq!(s.status().secs, 0.0);
    }
}
