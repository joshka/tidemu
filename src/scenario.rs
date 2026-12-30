// SPDX-License-Identifier: MIT OR Apache-2.0
//! Scenario files: scripted runs with expectations, for CI-style regression tests.
//!
//! One directive per line, `#` comments. Paths are relative to the scenario file; `${IMAGES}`,
//! `${DOWNLOADS}` and `${BUILD}` expand to $TIDEMU_IMAGES, $TIDEMU_DOWNLOADS and $TIDEMU_BUILD. A scenario
//! that uses either of the first two is skipped when it isn't set; `${BUILD}` must be set.
//!
//! ```text
//! app       ${IMAGES}/td-h3/stock/240625.bin
//! board     td-h8b                          # optional: td-h3 (default) | td-h8b | td-h8a (tid-700)
//! font      ${IMAGES}/td-h3/font-rom/fontchipdump.bin   # optional
//! eeprom    blank | FILE                    # default blank (0xFF)
//! boot      FILE [fix]                      # optional bootloader (fix = prepend 0x02)
//! adc       8=0xD00
//! seconds   8
//! key       4.5 menu 0.2                    # time, key, hold seconds (write # as "hash", * as "star")
//! signal    4-6:136.050:-70                 # as --signal
//! uart1     5.0 30 00                       # hex bytes queued at a time
//! eeprom-set 0000 00 DB BA 00               # patch EEPROM bytes (hex address) before boot
//! expect-no-writes eeprom 1F50-1F7F          # no EEPROM write committed in a range
//! expect-no-writes eeprom-data              # no write data accepted, even without STOP
//! model     cdcss-needs-ctc1                # opt-in model switches (chip/bk4819.rs)
//! expect-wire-screen 4.75 9f3c0d2a11e4b7c8   # same mapping, hash before panel colour conversion
//! expect-screen  4.75 9f3c0d2a11e4b7c8      # FNV-1a 64 of the glass (RGB565; 128×128, H8 160×128)
//! expect-drive    4.0-4.2 AMP 1             # MCU starts driving high (0 low, 1 high, z released)
//! expect-no-drive 0-8 VHF-TX-EN 0          # no transition to driven low
//! expect-pin     4.0-4.2 AMP 1              # legacy transition (0 includes released)
//! expect-no-pin  6.5-8 AMP 1                # no such transition inside the window
//! expect-level   7.5 AMP 0                  # output level at a time
//! expect-uart1   "lcd ok"                   # UART1 output contains this text (\n escapes)
//! expect-uart1-count 1 "tx refused"        # UART1 output contains this text exactly N times (0: never)
//! expect-uart1-count 6-7.5 1 "tx refused"  # the same for the text that is sent between those times
//! expect-uart1-hex 3.0 30 00 FF             # bytes appear in UART1 output by this time
//! uart0     5.0 41 54                       # hex bytes queued on UART0 (BLE module) RX at a time
//! expect-uart0-hex 3.0 4F 4B                # bytes appear in UART0 output by this time
//! expect-no-notes                           # no divergence notes, no unknown SFRs, no resets
//! uart0-overrun                             # UART0 loses a byte due while RI is set (default: it waits)
//! expect-uart0-lost 1 999                   # bytes lost that way, at the end: MIN MAX
//! uart1-overrun, expect-uart1-lost MIN MAX  # the same on UART1: lost when the ISR is held off
//! expect-no-unknown-sfr                     # no unmodelled SFR accesses or notes (resets allowed)
//! expect-no-writes bk|eeprom|apc            # no RF or EEPROM writes, or no nonzero APC duty, over the run
//! expect-tx-safety [FROM] [hold MS]       # TX rules 4-6 (4: no REG_38/39 write in key-down, TX band = TX path) (hold: APC ≤ 1 for MS after the TX path goes low) over the run: one path at a time, APC only with one TX path,
//!                                           # no RX path while transmitting, APC ≤ 1 step/ms (from FROM s, default 0)
//! expect-no-tx [FROM]                       # no TX path enabled, APC 0, RF chip never in TX (TX rule 1)
//! expect-assumption-max KEY N              # unverified model assumption KEY relied on ≤ N times (assumptions::ASSUMPTIONS)
//! tsys-per-cycle 1.5                       # CPU speed: 2 as measured (default), 3 takes half as long again
//! eeprom-nack ADDR T0-T1                    # reads that start at ADDR (hex) are not acknowledged between T0 and T1 s
//! eeprom-twr MS                             # AT24C64 write-cycle time (default 2.5 ms; 0 = instant)
//! expect-pwm    3.0 0 1000                  # PWM channel duty register (16-bit, XSFR 0xF140 + 2·CH) at T; 0 = H3 backlight, 1 = APC
//! delay     6.0 500                         # from T, main code is held for MS ms; interrupts keep running
//! stall     6.0                             # the CPU hangs in place from T (timers and WDT run on; a reset ends it)
//! adc-dead  6.0-7.5                         # battery readings started in the window never finish (the conversion never ends)
//! jack-ptt  6.0-7.5                         # jack PTT pulls P1.1 low in the window (only seen while P1.1 is GPIO)
//! ble-link  2.0-9.0                         # BLE host connected: P4.0 high in the window, low otherwise
//! power-cycle 6.0                          # battery out/in: cold reset, EEPROM array kept, UART1 log continues
//! expect-eeprom 195E 92                     # EEPROM holds these bytes (hex) at the end; `expect-eeprom 6.0 195E 92`: at T (needs the '.')
//! expect-tuned   6.0 145.512                # BK4819 REG_38/39 frequency at a time (MHz)
//! expect-u4      5-6 61                     # U4 voice-chip wire byte (P4.2 rising, MSB first) in a window
//! fsk       8.0 64 48 49 00                # an FSK frame (hex bytes) on the air, sync at T (chip/bk4819.rs)
//! expect-fsk-tx 9-12 66                    # an FSK frame starting with these bytes finished sending in the window (expect-no-fsk-tx: none)
//! dtmf      8.0 123#                        # DTMF digits on the air from T (100 ms on/100 ms off each)
//! noise-floor -120                         # no-signal level, dBm (default -125)
//! jitter    3                               # ±dB RSSI jitter, hashed from frequency and sweep count
//! settle-us 1000                            # simple step in place of the measured climb: REG_67 reads the floor this long after a REG_38/39 write
//! fm-sda-low                               # on TD-H3, released P3.6 stays low on the FM/U4 wire
//! key-high 0.7                             # TD-H3 keypad threshold as a fraction of the supply (default 0.5)
//! sdio-rise-us 1.9                         # how long the BK4819's data line takes to rise (TD-H3 default 0.55; 0 = at once)
//! rssi-climb                                # the measured climb, now the default; overrides settle-us
//! tone-ms   125                             # CTCSS/CDCSS detector response time (datasheet: 75, at most 125)
//! settle-stale                              # while settling, REG_67 reads the previous frequency's level instead
//! fc-any-path                               # the frequency counter also hears a carrier whose antenna path is off
//! skirt                                     # REG_67 off-channel skirt keyed on REG_43 (else the ±width box)
//! log-rssi                                  # print each REG_67 read with the µs since the last retune
//! expect-bk-write-count 2-4 38 >= 80        # at least N (or <= N: at most) writes to REG in a window
//! tone      8.0 1050 2                      # single tone T Hz SECS on the air (SelCall detect, e.g. NOAA 1050 Hz alert)
//! voice     8.0-9.5 0x0300                  # BK4819 REG_64 voice amplitude in a window (stock software VOX)
//! ste       8.0 | 8.0-8.25                  # 55 Hz tail: REG_0C bit 11 (default 0.25 s, stock's TX tail)
//! expect-bk-write 8-9 30 BDF1               # a BK4819 register write (hex) in a window (expect-no-bk-write: none)
//! expect-bk-read  8-9 0B 0100               # a BK4819 register read returning VALUE (or any value: *) in a window
//! expect-no-bk-read 8-9 02                  # no read of REG in a window
//! expect-beep    6-7 1500-1800 20-30        # a P4.6 beep starting in the window, Hz range, ms range
//! expect-audible 9.0 1                      # speaker audible (amp ∧ a source; src/audio.rs) at a time
//! battery   10-70 3300-3000                 # battery ADC ramp (ch 8), raw counts; holds RAW1 after T1
//! tx-sag    60                              # battery counts lost while the BK4819 transmits
//! tx-sag-model default | 150:1750:20        # TX load sag: R mΩ, I mA at full APC duty, τ ms (battery.rs)
//! fm-station     88.0:40                    # RDA5807 broadcast station MHZ:RSSI (REG_0B[15:9], 0-127)
//! expect-rda     7-8 03 2058                # an RDA5807 register write (hex reg, hex value) in a window
//! expect-fm      9.0 88.0 audible           # RDA5807 tuned MHz at a time, and audible|muted|off
//! ```
//! `tidemu --scenario FILE` prints PASS/FAIL per expectation; `--update` rewrites the
//! expect-screen hashes in place. Failed screens are saved as PNGs under $TIDEMU_OUT
//! (default /tmp/tidemu-out). Files run `--jobs N` at a time ($TIDEMU_JOBS, default 4; `--update`: 1);
//! results print in file order.

use crate::board::{drive_label, Board, Machine, FSYS};
use crate::boards::BoardConfig;
use crate::chip::{bk4819::Signal, font_rom::FontRom};
use crate::png;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy)]
enum WriteTarget {
    Rf,
    Eeprom,
    EepromRange(u16, u16),
    EepromData,
    Apc,
}

#[derive(Debug, Clone)]
enum Expect {
    Uart0Lost { min: u32, max: u32 },
    Uart1Lost { min: u32, max: u32 },
    Screen { t: f64, wire: bool, hash: Option<u64>, mask: Option<Mask>, line: usize },
    Pin { t0: f64, t1: f64, pin: String, level: bool, want: bool },
    Drive { t0: f64, t1: f64, pin: String, drive: Option<bool>, want: bool },
    Level { t: f64, pin: String, level: bool },
    Uart1Text(String),
    Uart1Count { span: Option<(f64, f64)>, n: usize, text: String },
    Uart1Hex { t: f64, bytes: Vec<u8> },
    Uart0Hex { t: f64, bytes: Vec<u8> },
    NoNotes,
    NoWrites(WriteTarget),
    /// `expect-assumption-max KEY N`: the run relied on assumption KEY with count ≤ N (assumptions::ASSUMPTIONS;
    /// for wdt-period the count is the longest clear gap in % of the period). Absent = 0.
    AssumptionMax(String, u64),
    /// `expect-tx-safety [FROM]`: the key-up/down rules in docs/hardware.md over the whole run (tx_safety::tx_safety_violations).
    TxSafety(f64, Option<f64>),
    /// `expect-tx-unsafe [FROM] [hold MS] ["TEXT"]`: the inverse self-test, at least one violation (containing TEXT).
    TxUnsafe(f64, Option<f64>, Option<String>),
    /// `expect-no-tx [FROM]`: no TX path, APC or RF TX at all (TX rule 1).
    NoTx(f64),
    Tuned { t: f64, hz: u64 },
    U4 { t0: f64, t1: f64, byte: u8 },
    NoUnknownSfr,
    BkWrite { t0: f64, t1: f64, reg: u8, val: u16, want: bool },
    BkWriteCount { t0: f64, t1: f64, reg: u8, min: usize, at_most: bool },
    BkRead { t0: f64, t1: f64, reg: u8, val: Option<u16>, want: bool },
    Beep { t0: f64, t1: f64, hz: (f64, f64), ms: (f64, f64) },
    Audible { t: f64, level: bool },
    RdaWrite { t0: f64, t1: f64, reg: u8, val: u16 },
    Fm { t: f64, khz: u32, state: String },
    /// `expect-pwm T CH DUTY`: the 16-bit PWM duty register of channel CH (XSFR 0xF140 + 2·CH, low byte first) at T.
    Pwm { t: f64, ch: u8, duty: u16 },
    /// `expect-eeprom [T] ADDR BYTES` reads the array as updated at STOP, even during tWR.
    Eeprom { t: Option<f64>, addr: u16, bytes: Vec<u8> },
    /// `expect-fsk-tx T0-T1 BYTES`: an FSK frame finished sending in the window, starting with BYTES (hex).
    FskTx { t0: f64, t1: f64, prefix: Vec<u8>, want: bool },
}

fn ee_bytes(mem: &[u8], addr: u16, n: usize) -> Vec<u8> {
    (0..n).map(|i| mem[(addr as usize + i) & (mem.len() - 1)]).collect()
}

pub struct Scenario {
    /// `no-font-ok`: the scenario means to run a ROM-font image without a font dump.
    no_font_ok: bool,
    /// `uart0-overrun`: UART0 loses a byte that falls due while RI is set.
    uart0_overrun: bool,
    uart1_overrun: bool,
    path: PathBuf,
    board: &'static BoardConfig,
    app: Option<PathBuf>,
    font: Option<PathBuf>,
    eeprom: Option<PathBuf>,
    boot: Option<(PathBuf, bool)>,
    adc: Vec<(u8, u16)>,
    seconds: f64,
    keys: Vec<(f64, String, f64)>,
    signals: Vec<Signal>,
    fm_stations: Vec<crate::chip::rda5807::FmStation>,
    dtmf: Vec<(f64, String)>,
    tones: Vec<(f64, f64, f64)>,
    fsk: Vec<(f64, Vec<u8>)>,
    battery: crate::battery::BatteryModel,
    voice: Vec<(f64, f64, u16)>,
    ste: Vec<(f64, f64)>,
    uart1: Vec<(f64, Vec<u8>)>,
    uart0: Vec<(f64, Vec<u8>)>,
    ee_set: Vec<(u16, Vec<u8>)>,
    cdcss_needs_ctc1: bool,
    expects: Vec<Expect>,
    /// MOVX @Ri page (`--movx-ri-page` on the command line).
    pub movx_ri: crate::board::RiPage,
    /// EEPROM write-cycle time in seconds (`eeprom-twr MS`; `--eeprom-twr-ms` on the command line wins).
    pub eeprom_twr: Option<f64>,
    /// `eeprom-nack`: address, from, to.
    eeprom_nack: Vec<(u16, f64, f64)>,
    pub tsys_per_cycle: Option<f64>,
    noise_floor: Option<f64>,
    jitter: f64,
    pub settle_us: Option<f64>,
    pub settle_stale: bool,
    pub fm_sda_low: bool,
    pub key_high: Option<f64>,
    pub sdio_rise_us: Option<f64>,
    log_rssi: bool,
    rssi_climb: bool,
    tone_ms: f64,
    /// `--trace-bk` prints register writes and watched drive changes.
    pub trace_bk: bool,
    skirt: bool,
    fc_any_path: bool,
    pub power_cycles: Vec<f64>,
    pub stalls: Vec<f64>,
    pub delays: Vec<(f64, f64)>,
    pub jack_ptt: Vec<(f64, f64)>,
    pub adc_dead: Vec<(f64, f64)>,
    pub ble_link: Vec<(f64, f64)>,
    /// Set when the scenario names `${IMAGES}`/`${DOWNLOADS}` and that private tree doesn't exist
    /// (e.g. public CI): the caller skips it. A missing file inside an existing tree is still an error.
    pub skip: Option<String>,
}

pub struct Outcome {
    pub passed: usize,
    pub failed: usize,
    pub lines: Vec<String>,
}

fn fnv(px: &[u16]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &p in px {
        for b in p.to_be_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    h
}

/// Replace each `${MENU:Label}` with that item's id in this build. Ids move with the gated rows
/// (gen_menu.py), so they are read from the image: menu_items[] records have the label offset at +2.
fn menu_ids(s: &str, app: Option<&Path>) -> Result<String, String> {
    let (mut out, mut rest) = (String::new(), s);
    while let Some(i) = rest.find("${MENU:") {
        let end = rest[i..].find('}').ok_or("${MENU: without }")? + i;
        let label = &rest[i + 7..end];
        let app = app.ok_or("${MENU:...} needs an app line first")?;
        out.push_str(&rest[..i]);
        out.push_str(&menu_id(app, label)?.to_string());
        rest = &rest[end + 1..];
    }
    Ok(out + rest)
}

fn menu_id(app: &Path, label: &str) -> Result<usize, String> {
    let map_path = app.with_file_name("firmware.map");
    let map = std::fs::read_to_string(&map_path).map_err(|e| format!("{}: {e}", map_path.display()))?;
    let sym = |name: &str| map.lines().find_map(|l| {
        let w: Vec<&str> = l.split_whitespace().collect();
        (w.len() >= 3 && w[2] == name).then(|| usize::from_str_radix(w[1], 16).ok()).flatten()
    }).ok_or(format!("{}: no {name}", map_path.display()));
    let (pool, items) = (sym("_menu_pool")?, sym("_menu_items")?);
    let bin = std::fs::read(app).map_err(|e| format!("{}: {e}", app.display()))?;
    let want = [label.as_bytes(), &[0]].concat();
    // Older images ended the seven-byte rows with a separate defaults table.
    let (count, stride) = match sym("_menu_count") {
        Ok(at) => (usize::from(*bin.get(at).ok_or("missing menu count")?), 9),
        Err(_) => ((sym("_menu_def")? - items) / 7, 7),
    };
    (0..count).find(|i| {
        let r = items + i * stride + 2;
        let at = pool + (bin[r] as usize | (bin[r + 1] as usize) << 8);
        bin.get(at..at + want.len()) == Some(&want[..])
    }).ok_or(format!("no menu item {label:?} in this build"))
}

/// Part of a frame to leave out of its hash: rows Y0..=Y1, for a page that prints a build-dependent figure
/// (`mask Y0-Y1`), or all but a rectangle (`area X0-X1 Y0-Y1`).
#[derive(Debug, Clone, Copy)]
enum Mask {
    Rows(usize, usize),
    Area(usize, usize, usize, usize),
}

/// An `expect-screen` line with its hash replaced or filled in. Keeps a `mask` or `area` and the comment.
fn with_hash(line: &str, hash: u64) -> String {
    let (code, comment) = line.split_at(line.find('#').unwrap_or(line.len()));
    let words: Vec<&str> = code.split_whitespace().collect();
    let mut new = format!("{} {} {hash:016x}", words[0], words[1]);
    for word in words.iter().skip(3) {
        new = format!("{new} {word}");
    }
    if comment.is_empty() { new } else { format!("{new}  {comment}") }
}

fn masked(px: &[u16], w: usize, m: Mask) -> Vec<u16> {
    px.iter()
        .enumerate()
        .map(|(i, &c)| {
            let keep = match m {
                Mask::Rows(y0, y1) => !(y0..=y1).contains(&(i / w)),
                Mask::Area(x0, x1, y0, y1) => (x0..=x1).contains(&(i % w)) && (y0..=y1).contains(&(i / w)),
            };
            if keep { c } else { 0 }
        })
        .collect()
}

/// " at 1950-195F 1F00" for a failing expect-no-writes; empty when nothing was written.
fn ee_spans(addrs: impl Iterator<Item = u16>) -> String {
    let mut spans: Vec<(u16, u16)> = Vec::new();
    for a in addrs {
        match spans.last_mut() {
            Some(s) if s.1 + 1 == a => s.1 = a,
            _ => spans.push((a, a)),
        }
    }
    let txt: Vec<String> = spans.iter().map(|(l, h)| if l == h { format!("{l:04X}") } else { format!("{l:04X}-{h:04X}") }).collect();
    if txt.is_empty() { String::new() } else { format!(" at {}", txt.join(" ")) }
}

fn hex_bytes(s: &[&str]) -> Result<Vec<u8>, String> {
    s.iter().map(|b| u8::from_str_radix(b.trim_start_matches("0x"), 16).map_err(|_| format!("bad hex byte {b}"))).collect()
}

fn num(s: &str) -> Result<f64, String> {
    s.parse().map_err(|_| format!("bad number {s}"))
}

/// A time or duration a check depends on. NaN compares false with everything, so it would switch the check off.
fn check_time(s: &str) -> Result<f64, String> {
    num(s).and_then(|v| if v.is_finite() && v >= 0.0 { Ok(v) } else { Err(format!("want a time of 0 or more, got {s}")) })
}

fn span(s: &str) -> Result<(f64, f64), String> {
    let (a, b) = s.split_once('-').ok_or(format!("want T0-T1, got {s}"))?;
    Ok((num(a)?, num(b)?))
}

fn level(s: &str) -> Result<bool, String> {
    match s {
        "1" | "on" | "high" => Ok(true),
        "0" | "off" | "low" => Ok(false),
        _ => Err(format!("bad level {s}")),
    }
}

impl Scenario {
    pub fn load(path: &Path) -> Result<Scenario, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let dir = path.parent().unwrap_or(Path::new("."));
        let downloads = std::env::var("TIDEMU_DOWNLOADS").unwrap_or_default();
        let images = std::env::var("TIDEMU_IMAGES").unwrap_or_default();
        let build = std::env::var("TIDEMU_BUILD").ok();
        let resolve = |p: &str| -> Result<PathBuf, String> {
            let mut s = p.replace("${DOWNLOADS}", &downloads).replace("${IMAGES}", &images);
            if s.contains("${BUILD}") {
                s = s.replace("${BUILD}", build.as_deref().ok_or("${BUILD} used but TIDEMU_BUILD is not set")?);
            }
            let pb = PathBuf::from(s);
            Ok(if pb.is_absolute() { pb } else { dir.join(pb) })
        };
        let mut sc = Scenario { path: path.into(), board: &crate::boards::TD_H3, app: None, font: None, no_font_ok: false, uart0_overrun: false, uart1_overrun: false, uart0: Vec::new(), ble_link: Vec::new(), eeprom: None, boot: None, adc: Vec::new(), seconds: 5.0, keys: Vec::new(), signals: Vec::new(), fm_stations: Vec::new(), dtmf: Vec::new(), fsk: Vec::new(), tones: Vec::new(), battery: Default::default(), voice: Vec::new(), ste: Vec::new(), uart1: Vec::new(), ee_set: Vec::new(), cdcss_needs_ctc1: false, expects: Vec::new(), movx_ri: Default::default(), eeprom_twr: None, eeprom_nack: Vec::new(), tsys_per_cycle: None, noise_floor: None, jitter: 0.0, settle_us: None, settle_stale: false, fm_sda_low: false, key_high: None, sdio_rise_us: None, log_rssi: false, rssi_climb: false, tone_ms: 0.0, trace_bk: false, skirt: false, fc_any_path: false, power_cycles: Vec::new(), stalls: Vec::new(), delays: Vec::new(), jack_ptt: Vec::new(), adc_dead: Vec::new(), skip: None };
        for (var, env, root) in [("${IMAGES}", "TIDEMU_IMAGES", &images), ("${DOWNLOADS}", "TIDEMU_DOWNLOADS", &downloads)] {
            if text.contains(var) && !Path::new(root.as_str()).is_dir() {
                sc.skip = Some(if root.is_empty() { format!("{env} isn't set: needs images you supply") } else { format!("{env} ({root}) isn't a directory: needs images you supply") });
                return Ok(sc);
            }
        }
        for (i, raw) in text.lines().enumerate() {
            let ln = i + 1;
            // Strip comments outside quotes.
            let mut line = String::new();
            let mut q = false;
            for c in raw.chars() {
                if c == '"' { q = !q }
                if c == '#' && !q { break }
                line.push(c);
            }
            let w: Vec<&str> = line.split_whitespace().collect();
            if w.is_empty() {
                continue;
            }
            let err = |e: String| format!("{}:{ln}: {e}", path.display());
            let need = |n: usize| if w.len() >= n { Ok(()) } else { Err(err(format!("{} needs {} arguments", w[0], n - 1))) };
            match w[0] {
                "board" => { need(2)?; sc.board = crate::boards::by_name(w[1]).ok_or_else(|| err(format!("unknown board {}", w[1])))? }
                "app" => { need(2)?; sc.app = Some(resolve(w[1]).map_err(err)?) }
                "font" => { need(2)?; sc.font = Some(resolve(w[1]).map_err(err)?) }
                "no-font-ok" => sc.no_font_ok = true,
                "uart0-overrun" => sc.uart0_overrun = true,
                "uart1-overrun" => sc.uart1_overrun = true,
                "eeprom" => { need(2)?; sc.eeprom = if w[1] == "blank" { None } else { Some(resolve(w[1]).map_err(err)?) } }
                "boot" => { need(2)?; sc.boot = Some((resolve(w[1]).map_err(err)?, w.get(2) == Some(&"fix"))) }
                "adc" => {
                    need(2)?;
                    let (c, v) = w[1].split_once('=').ok_or_else(|| err("adc CH=RAW".into()))?;
                    let p = |s: &str| if let Some(h) = s.strip_prefix("0x") { u16::from_str_radix(h, 16).ok() } else { s.parse().ok() };
                    sc.adc.push((p(c).ok_or_else(|| err("bad adc channel".into()))? as u8, p(v).ok_or_else(|| err("bad adc value".into()))?));
                }
                "seconds" => { need(2)?; sc.seconds = num(w[1]).map_err(err)? }
                "tsys-per-cycle" => { need(2)?; sc.tsys_per_cycle = Some(w[1].parse().ok().filter(|x: &f64| *x > 0.0).ok_or_else(|| err("tsys-per-cycle X (> 0)".into()))?) }
                "noise-floor" => { need(2)?; sc.noise_floor = Some(num(w[1]).map_err(err)?) }
                "jitter" => { need(2)?; sc.jitter = num(w[1]).map_err(err)? }
                "settle-us" => { need(2)?; sc.settle_us = Some(num(w[1]).map_err(err)?) }
                "settle-stale" => sc.settle_stale = true,
                "fm-sda-low" => sc.fm_sda_low = true,
                "key-high" => { need(2)?; sc.key_high = Some(num(w[1]).map_err(err)?) }
                "sdio-rise-us" => { need(2)?; sc.sdio_rise_us = Some(num(w[1]).map_err(err)?) }
                "log-rssi" => sc.log_rssi = true,
                "rssi-climb" => sc.rssi_climb = true,
                "tone-ms" => { need(2)?; sc.tone_ms = num(w[1]).map_err(err)? }
                "skirt" => sc.skirt = true,
                "fc-any-path" => sc.fc_any_path = true,
                "expect-bk-write-count" => {
                    let usage = || err("expect-bk-write-count T0-T1 REG >= N".into());
                    if w.len() != 5 || (w[3] != ">=" && w[3] != "<=") {
                        return Err(usage());
                    }
                    let (t0, t1) = span(w[1]).map_err(err)?;
                    let reg = u8::from_str_radix(w[2], 16).map_err(|_| usage())?;
                    let min = w[4].parse().map_err(|_| usage())?;
                    sc.expects.push(Expect::BkWriteCount { t0, t1, reg, min, at_most: w[3] == "<=" });
                }
                "eeprom-twr" => { need(2)?; sc.eeprom_twr = Some(num(w[1]).map_err(err)? / 1000.0) }
                "key" => { need(3)?; sc.keys.push((num(w[1]).map_err(err)?, w[2].into(), w.get(3).map(|s| num(s)).transpose().map_err(err)?.unwrap_or(0.2))) }
                "signal" => { need(2)?; sc.signals.push(Signal::parse(w[1]).map_err(err)?) }
                "battery" => { need(3)?; sc.battery.ramps.push(crate::battery::Ramp::parse_parts(w[1], w[2]).ok_or_else(|| err("battery T0-T1 RAW0-RAW1".into()))?) }
                "tx-sag-model" => { need(2)?; sc.battery.sag = Some(crate::battery::SagModel::parse(w[1]).map_err(err)?) }
                "tx-sag" => { need(2)?; sc.battery.tx_sag = w[1].parse().map_err(|_| err("tx-sag RAW".into()))? }
                "tone" => { need(4)?; sc.tones.push((num(w[1]).map_err(err)?, num(w[2]).map_err(err)?, num(w[3]).map_err(err)?)) }
                "fsk" => { need(3)?; sc.fsk.push((num(w[1]).map_err(err)?, hex_bytes(&w[2..]).map_err(err)?)) }
                "expect-fsk-tx" | "expect-no-fsk-tx" => {
                    need(2)?;
                    let (t0, t1) = span(w[1]).map_err(err)?;
                    sc.expects.push(Expect::FskTx { t0, t1, prefix: hex_bytes(&w[2..]).map_err(err)?, want: w[0] == "expect-fsk-tx" });
                }
                "dtmf" => { need(3)?; sc.dtmf.push((num(w[1]).map_err(err)?, w[2].into())) }
                "voice" => {
                    need(3)?;
                    let (t0, t1) = span(w[1]).map_err(err)?;
                    let v = if let Some(h) = w[2].strip_prefix("0x") { u16::from_str_radix(h, 16).ok() } else { w[2].parse().ok() };
                    sc.voice.push((t0, t1, v.ok_or_else(|| err("voice T0-T1 LEVEL".into()))?));
                }
                "ste" => {
                    need(2)?;
                    sc.ste.push(if w[1].contains('-') { span(w[1]).map_err(err)? } else { let t = num(w[1]).map_err(err)?; (t, t + 0.25) });
                }
                "expect-bk-write" | "expect-no-bk-write" => {
                    need(4)?;
                    let (t0, t1) = span(w[1]).map_err(err)?;
                    let reg = u8::from_str_radix(w[2], 16).map_err(|_| err("expect-bk-write T0-T1 REG VALUE (hex)".into()))?;
                    let val = u16::from_str_radix(w[3], 16).map_err(|_| err("expect-bk-write T0-T1 REG VALUE (hex)".into()))?;
                    sc.expects.push(Expect::BkWrite { t0, t1, reg, val, want: w[0] == "expect-bk-write" });
                }
                "expect-bk-read" | "expect-no-bk-read" => {
                    let want = w[0] == "expect-bk-read";
                    need(3)?;
                    let (t0, t1) = span(w[1]).map_err(err)?;
                    let reg = u8::from_str_radix(w[2], 16).map_err(|_| err("expect-bk-read T0-T1 REG [VALUE|*] (hex)".into()))?;
                    let val = match w.get(3) { None | Some(&"*") => None, Some(v) => Some(u16::from_str_radix(v, 16).map_err(|_| err("bad value".into()))?) };
                    sc.expects.push(Expect::BkRead { t0, t1, reg, val, want });
                }
                "expect-beep" => {
                    need(4)?;
                    let (t0, t1) = span(w[1]).map_err(err)?;
                    sc.expects.push(Expect::Beep { t0, t1, hz: span(w[2]).map_err(err)?, ms: span(w[3]).map_err(err)? });
                }
                "expect-audible" => { need(3)?; sc.expects.push(Expect::Audible { t: num(w[1]).map_err(err)?, level: level(w[2]).map_err(err)? }) }
                "fm-station" => { need(2)?; sc.fm_stations.push(crate::chip::rda5807::FmStation::parse(w[1]).map_err(err)?) }
                "expect-rda" => {
                    need(4)?;
                    let (t0, t1) = span(w[1]).map_err(err)?;
                    let reg = u8::from_str_radix(w[2], 16).map_err(|_| err("expect-rda T0-T1 REG VALUE (hex)".into()))?;
                    let val = u16::from_str_radix(w[3], 16).map_err(|_| err("expect-rda T0-T1 REG VALUE (hex)".into()))?;
                    sc.expects.push(Expect::RdaWrite { t0, t1, reg, val });
                }
                "expect-fm" => {
                    need(4)?;
                    if !matches!(w[3], "audible" | "muted" | "off") {
                        return Err(err("expect-fm T MHZ audible|muted|off".into()));
                    }
                    sc.expects.push(Expect::Fm { t: num(w[1]).map_err(err)?, khz: (num(w[2]).map_err(err)? * 1000.0).round() as u32, state: w[3].into() });
                }
                "eeprom-nack" => {
                    need(3)?;
                    let a = u16::from_str_radix(w[1].trim_start_matches("0x"), 16).map_err(|_| err("eeprom-nack ADDR(hex) T0-T1".into()))?;
                    let (t0, t1) = w[2].split_once('-').ok_or_else(|| err("eeprom-nack ADDR(hex) T0-T1".into()))?;
                    sc.eeprom_nack.push((a, num(t0).map_err(err)?, num(t1).map_err(err)?));
                }
                "eeprom-set" => {
                    need(3)?;
                    let a = u16::from_str_radix(w[1].trim_start_matches("0x"), 16).map_err(|_| err("eeprom-set ADDR(hex) BYTES".into()))?;
                    sc.ee_set.push((a, hex_bytes(&w[2..]).map_err(err)?));
                }
                "model" => match w.get(1).copied() {
                    Some("cdcss-needs-ctc1") => sc.cdcss_needs_ctc1 = true,
                    _ => return Err(err("model cdcss-needs-ctc1".into())),
                },
                "uart1" => { need(3)?; sc.uart1.push((num(w[1]).map_err(err)?, hex_bytes(&w[2..]).map_err(err)?)) }
                "uart0" => { need(3)?; sc.uart0.push((num(w[1]).map_err(err)?, hex_bytes(&w[2..]).map_err(err)?)) }
                "expect-screen" | "expect-wire-screen" => {
                    need(2)?;
                    let hash = match w.get(2) { Some(h) => Some(u64::from_str_radix(h, 16).map_err(|_| err("bad hash".into()))?), None => None };
                    let mask = match (w.get(3), w.get(4)) {
                        (Some(&"mask"), Some(r)) => { let (a, b) = span(r).map_err(err)?; Some(Mask::Rows(a as usize, b as usize)) }
                        (Some(&"area"), Some(x)) => {
                            need(6)?;
                            let ((a, b), (c, d)) = (span(x).map_err(err)?, span(w[5]).map_err(err)?);
                            Some(Mask::Area(a as usize, b as usize, c as usize, d as usize))
                        }
                        (None, _) => None,
                        _ => return Err(err("expect-screen T [HASH [mask Y0-Y1 | area X0-X1 Y0-Y1]]".into())),
                    };
                    sc.expects.push(Expect::Screen { wire: w[0] == "expect-wire-screen", t: num(w[1]).map_err(err)?, hash, mask, line: ln });
                }
                "expect-pin" | "expect-no-pin" => {
                    need(4)?;
                    let (t0, t1) = span(w[1]).map_err(err)?;
                    sc.expects.push(Expect::Pin { t0, t1, pin: w[2].into(), level: level(w[3]).map_err(err)?, want: w[0] == "expect-pin" });
                }
                "expect-drive" | "expect-no-drive" => {
                    if w.len() != 4 {
                        return Err(err(format!("{} needs FROM-TO NAME 0|1|z", w[0])));
                    }
                    let (t0, t1) = span(w[1]).map_err(err)?;
                    if !t0.is_finite() || !t1.is_finite() || t0 < 0.0 || t0 > t1 {
                        return Err(err(format!("bad drive window {}", w[1])));
                    }
                    let drive = match w[3] {
                        "0" => Some(false),
                        "1" => Some(true),
                        "z" => None,
                        v => return Err(err(format!("expected drive 0, 1 or z, got {v}"))),
                    };
                    sc.expects.push(Expect::Drive { t0, t1, pin: w[2].into(), drive, want: w[0] == "expect-drive" });
                }
                "expect-level" => { need(4)?; sc.expects.push(Expect::Level { t: num(w[1]).map_err(err)?, pin: w[2].into(), level: level(w[3]).map_err(err)? }) }
                "expect-uart1" => {
                    let s = line.trim_start()["expect-uart1".len()..].trim();
                    let s = menu_ids(s.trim_matches('"'), sc.app.as_deref()).map_err(err)?.replace("\\n", "\n");
                    sc.expects.push(Expect::Uart1Text(s));
                }
                "expect-uart1-count" => {
                    let usage = || err("expect-uart1-count [T0-T1] N \"TEXT\"".into());
                    let rest = line.trim_start()["expect-uart1-count".len()..].trim_start();
                    let (first, after) = rest.split_once(char::is_whitespace).ok_or_else(usage)?;
                    let timed = if first.contains('-') { Some(span(first).map_err(err)?) } else { None };
                    let (n, text) = if timed.is_some() { after.trim_start().split_once(char::is_whitespace).ok_or_else(usage)? } else { (first, after) };
                    let n = n.parse().map_err(|_| usage())?;
                    let text = menu_ids(text.trim().trim_matches('"'), sc.app.as_deref()).map_err(err)?.replace("\\n", "\n");
                    sc.expects.push(Expect::Uart1Count { span: timed, n, text });
                }
                "expect-uart1-hex" => { need(3)?; sc.expects.push(Expect::Uart1Hex { t: num(w[1]).map_err(err)?, bytes: hex_bytes(&w[2..]).map_err(err)? }) }
                "expect-uart0-hex" => { need(3)?; sc.expects.push(Expect::Uart0Hex { t: num(w[1]).map_err(err)?, bytes: hex_bytes(&w[2..]).map_err(err)? }) }
                "expect-pwm" => {
                    need(4)?;
                    let ch = num(w[2]).map_err(err)? as u8;
                    if ch > 7 {
                        return Err(err("expect-pwm T CH(0-7) DUTY".into()));
                    }
                    sc.expects.push(Expect::Pwm { t: num(w[1]).map_err(err)?, ch, duty: match w[3].strip_prefix("0x") { Some(h) => u16::from_str_radix(h, 16).map_err(|_| err("expect-pwm DUTY: decimal or 0x hex".into()))?, None => num(w[3]).map_err(err)? as u16 } });
                }
                "delay" => { need(3)?; sc.delays.push((num(w[1]).map_err(err)?, num(w[2]).map_err(err)? / 1000.0)) }
                "stall" => { need(2)?; sc.stalls.push(num(w[1]).map_err(err)?) }
                "adc-dead" => { need(2)?; sc.adc_dead.push(span(w[1]).map_err(err)?) }
                "jack-ptt" => { need(2)?; sc.jack_ptt.push(span(w[1]).map_err(err)?) }
                "ble-link" => { need(2)?; sc.ble_link.push(span(w[1]).map_err(err)?) }
                "power-cycle" => { need(2)?; sc.power_cycles.push(num(w[1]).map_err(err)?) }
                "expect-eeprom" => {
                    // `expect-eeprom [T] ADDR BYTES`: T is written with a decimal point (6.0), so it can't be read as hex.
                    need(3)?;
                    let timed = w[1].contains('.');
                    let (t, rest) = if timed { (Some(num(w[1]).map_err(err)?), &w[2..]) } else { (None, &w[1..]) };
                    let addr = u16::from_str_radix(rest[0].trim_start_matches("0x"), 16).map_err(|_| err("expect-eeprom [T] ADDR(hex) BYTES(hex)".into()))?;
                    let bytes = hex_bytes(&rest[1..]).map_err(err)?;
                    if bytes.is_empty() {
                        return Err(err("expect-eeprom [T] ADDR(hex) BYTES(hex)".into()));
                    }
                    sc.expects.push(Expect::Eeprom { t, addr, bytes });
                }
                "expect-no-notes" => sc.expects.push(Expect::NoNotes),
                "expect-uart0-lost" => {
                    need(3)?;
                    sc.expects.push(Expect::Uart0Lost { min: num(w[1]).map_err(err)? as u32, max: num(w[2]).map_err(err)? as u32 });
                }
                "expect-uart1-lost" => {
                    need(3)?;
                    sc.expects.push(Expect::Uart1Lost { min: num(w[1]).map_err(err)? as u32, max: num(w[2]).map_err(err)? as u32 });
                }
                "expect-no-unknown-sfr" => sc.expects.push(Expect::NoUnknownSfr),
                "expect-u4" => {
                    need(3)?;
                    let (t0, t1) = span(w[1]).map_err(err)?;
                    let byte = u8::from_str_radix(w[2].trim_start_matches("0x"), 16).map_err(|_| err("expect-u4 T0-T1 BYTE(hex)".into()))?;
                    sc.expects.push(Expect::U4 { t0, t1, byte });
                }
                "expect-tuned" => { need(3)?; sc.expects.push(Expect::Tuned { t: num(w[1]).map_err(err)?, hz: (num(w[2]).map_err(err)? * 1e6).round() as u64 }) }
                "expect-no-writes" => {
                    let target = match &w[1..] {
                        ["bk"] => WriteTarget::Rf,
                        ["apc"] => WriteTarget::Apc,
                        ["eeprom"] => WriteTarget::Eeprom,
                        ["eeprom-data"] => WriteTarget::EepromData,
                        ["eeprom", r] => {
                            let (a, b) = r.split_once('-').ok_or_else(|| err("range: LO-HI (hex)".into()))?;
                            let p = |v: &str| u16::from_str_radix(v.trim_start_matches("0x"), 16).map_err(|_| err("range: hex".into()));
                            let (lo, hi) = (p(a)?, p(b)?);
                            if lo > hi {
                                return Err(err("range: LO must not exceed HI".into()));
                            }
                            WriteTarget::EepromRange(lo, hi)
                        }
                        _ => return Err(err("expect-no-writes bk|eeprom|eeprom-data|apc [LO-HI hex range, eeprom only]".into())),
                    };
                    sc.expects.push(Expect::NoWrites(target));
                }
                "expect-tx-safety" | "expect-no-tx" | "expect-tx-unsafe" => {
                    // expect-tx-unsafe takes an optional quoted substring the violation must contain.
                    let (body, want) = match (line.find('"'), line.rfind('"')) {
                        (Some(a), Some(b)) if b > a && w[0] == "expect-tx-unsafe" => (&line[..a], Some(line[a + 1..b].to_string())),
                        _ => (line.as_str(), None),
                    };
                    let w: Vec<&str> = body.split_whitespace().collect();
                    let args: Vec<&str> = w[1..].iter().copied().take_while(|v| !v.starts_with('#')).collect();
                    let mut from = None;
                    let mut hold = None;
                    let mut i = 0;
                    while i < args.len() {
                        if args[i] == "hold" && w[0] != "expect-no-tx" {
                            let ms = args.get(i + 1).ok_or_else(|| err("hold MS".into()))?;
                            if hold.replace(check_time(ms).map_err(err)? / 1000.0).is_some() {
                                return Err(err(format!("{} takes one hold", w[0])));
                            }
                            i += 2;
                        } else {
                            if from.replace(check_time(args[i]).map_err(err)?).is_some() {
                                return Err(err(format!("{} takes one FROM", w[0])));
                            }
                            i += 1;
                        }
                    }
                    let from = from.unwrap_or(0.0);
                    sc.expects.push(match w[0] {
                        "expect-no-tx" => Expect::NoTx(from),
                        "expect-tx-unsafe" => Expect::TxUnsafe(from, hold, want),
                        _ => Expect::TxSafety(from, hold),
                    });
                }
                "expect-assumption-max" => {
                    need(3)?;
                    if !crate::assumptions::ASSUMPTIONS.iter().any(|a| a.key == w[1]) {
                        let keys: Vec<&str> = crate::assumptions::ASSUMPTIONS.iter().map(|a| a.key).collect();
                        return Err(err(format!("expect-assumption-max KEY N; KEY one of {}", keys.join(" "))));
                    }
                    sc.expects.push(Expect::AssumptionMax(w[1].into(), num(w[2]).map_err(err)? as u64));
                }
                d => return Err(err(format!("unknown directive {d}"))),
            }
        }
        if sc.app.is_none() {
            return Err(format!("{}: no app", path.display()));
        }
        for e in &sc.expects {
            if let Expect::Pin { pin, .. } | Expect::Drive { pin, .. } | Expect::Level { pin, .. } = e {
                if !sc.board.watched.iter().any(|w| w.2 == pin) {
                    return Err(format!("{}: unknown pin {pin} on {}; known: {:?}", path.display(), sc.board.name, sc.board.watched.iter().map(|w| w.2).collect::<Vec<_>>()));
                }
            }
        }
        Ok(sc)
    }

    pub fn run(&self, key_pos: impl Fn(&str) -> Option<(usize, usize)>, update: bool) -> Result<Outcome, String> {
        self.run_measured(key_pos, update, None)
    }

    /// Run the same scenario with optional exclusive-PC clock and timing measurements.
    pub fn run_measured(&self, key_pos: impl Fn(&str) -> Option<(usize, usize)>, update: bool,
                        measurement: Option<(u16, &Path)>) -> Result<Outcome, String> {
        let mut profile = measurement.map(|(pc, _)| crate::profile::Profile::new(pc));
        let read = |p: &PathBuf| std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()));
        let app = read(self.app.as_ref().unwrap())?;
        let mut font = self.font.as_ref().map(read).transpose()?.unwrap_or_default();
        if font.len() == 0x1FFE00 {
            font = FontRom::from_nicsure_dump(&font);
        }
        let mut ee = self.eeprom.as_ref().map(read).transpose()?.unwrap_or_else(|| vec![0xFF; 8192]);
        ee.resize(8192, 0xFF);
        for (a, bytes) in &self.ee_set {
            for (i, &v) in bytes.iter().enumerate() {
                ee[(*a as usize + i) & 0x1FFF] = v;
            }
        }
        let build = |ee: Vec<u8>| -> Result<Board, String> {
            let mut b = Board::with_config(&app, font.clone(), ee, self.board);
            b.movx_ri = self.movx_ri;
            if let Some(x) = self.tsys_per_cycle {
                b.tsys_per_cycle = x;
            }
            if let Some(x) = self.noise_floor {
                b.bk.noise_floor_dbm = x;
            }
            b.bk.settle_stale = self.settle_stale;
            b.fm_sda_low = self.fm_sda_low;
            if let Some(x) = self.key_high {
                b.set_key_high(x)?;
            }
            if let Some(x) = self.sdio_rise_us {
                b.rf_sdio_rise_s = x / 1e6;
            }
            if let Some(x) = self.settle_us.filter(|_| !self.rssi_climb) {
                b.bk.settle = crate::chip::bk4819::Settle::Step(x / 1e6);
            }
            b.bk.jitter_db = self.jitter;
            b.bk.log_rssi = self.log_rssi;
            b.bk.tone_s = self.tone_ms / 1000.0;
            b.bk.trace = self.trace_bk;
            b.bk.skirt = self.skirt;
            b.bk.fc_any_path = self.fc_any_path;
            if let Some(t) = self.eeprom_twr {
                b.eeprom.dev.t_wr = t;
            }
            b.eeprom.dev.read_faults = self.eeprom_nack.clone();
            if let Some((p, fix)) = &self.boot {
                let mut img = read(p)?;
                if *fix {
                    img.insert(0, 0x02);
                }
                b.boot_image = Some(img);
            }
            for &(c, v) in &self.adc {
                b.adc_values.insert(c, v);
            }
            b.bk.signals = self.signals.clone();
            b.bk.cdcss_needs_ctc1 = self.cdcss_needs_ctc1;
            b.i2c1.dev.stations = self.fm_stations.clone();
            // The same stations drive the BK1080 on td-h8a (RSSI used as REG10 dBµV).
            b.fm_bk.dev.stations = self.fm_stations.iter().map(|s| (s.khz, s.rssi)).collect();
            for (t, d) in &self.dtmf {
                b.bk.add_dtmf(*t, d)?;
            }
            b.bk.tones = self.tones.clone();
            b.bk.tones.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
            b.bk.fsk_air = self.fsk.clone();
            b.bk.fsk_air.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
            b.bk.voice = self.voice.clone();
            b.battery = self.battery.clone();
            b.adc_dead = self.adc_dead.clone();
            b.bk.ste = self.ste.clone();
            b.bk.log_times = self.expects.iter().any(|e| matches!(e, Expect::BkWrite { .. } | Expect::BkWriteCount { .. } | Expect::BkRead { .. } | Expect::TxSafety(..) | Expect::TxUnsafe(..)));
            b.trace_u4 = self.expects.iter().any(|e| matches!(e, Expect::U4 { .. }));
            Ok(b)
        };
        let mut m = Machine::new(build(ee)?);
        // Preserve evidence across battery removals, without carrying a
        // frequency, key-down or ramp from one physical power-on to the next.
        let mut prior_tx = Vec::new();
        let mut prior_rf_writes = 0;
        let mut prior_assumptions: Vec<(&'static str, u64)> = Vec::new();

        // Timeline: key presses/releases and UART injections.
        let mut events: Vec<(f64, u8, usize)> = Vec::new(); // (t, kind 0=press 1=release 2=uart, index)
        for (i, k) in self.keys.iter().enumerate() {
            key_pos(&k.1).ok_or(format!("unknown key {}", k.1))?;
            events.push((k.0, 0, i));
            events.push((k.0 + k.2, 1, i));
        }
        for (i, u) in self.uart1.iter().enumerate() {
            events.push((u.0, 2, i));
        }
        for (i, &pt) in self.power_cycles.iter().enumerate() {
            events.push((pt, 3, i));
        }
        for (i, &st) in self.stalls.iter().enumerate() {
            events.push((st, 4, i));
        }
        for (i, &(t, _)) in self.delays.iter().enumerate() {
            events.push((t, 7, i));
        }
        for (i, &(a, b)) in self.jack_ptt.iter().enumerate() {
            events.push((a, 5, i));
            events.push((b, 6, i));
        }
        for (i, u) in self.uart0.iter().enumerate() {
            events.push((u.0, 8, i));
        }
        m.board.uart0.overrun = self.uart0_overrun;
        m.board.uart1.overrun = self.uart1_overrun;
        if !self.ble_link.is_empty() {
            m.board.ble_link = Some(false);
        }
        for (i, &(a, b)) in self.ble_link.iter().enumerate() {
            events.push((a, 9, i));
            events.push((b, 10, i));
        }
        events.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        let mut shots: Vec<(usize, f64)> = self.expects.iter().enumerate().filter_map(|(i, e)| if let Expect::Screen { t, .. } = e { Some((i, *t)) } else { None }).collect();
        shots.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
        let mut levels: Vec<(usize, f64)> = self.expects.iter().enumerate().filter_map(|(i, e)| match e { Expect::Level { t, .. } | Expect::Tuned { t, .. } | Expect::Fm { t, .. } | Expect::Audible { t, .. } | Expect::Pwm { t, .. } => Some((i, *t)), _ => None }).collect();
        levels.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
        let mut uart_at: Vec<(usize, f64)> = self.expects.iter().enumerate().filter_map(|(i, e)| match e { Expect::Uart1Hex { t, .. } | Expect::Uart0Hex { t, .. } | Expect::Uart1Count { span: Some((_, t)), .. } => Some((i, *t)), _ => None }).collect();
        uart_at.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
        let mut uart_from: Vec<(usize, f64)> = self.expects.iter().enumerate().filter_map(|(i, e)| if let Expect::Uart1Count { span: Some((t, _)), .. } = e { Some((i, *t)) } else { None }).collect();
        uart_from.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap());

        let mut got_screen: Vec<Option<(u64, Vec<u16>)>> = vec![None; self.expects.len()];
        let mut got_level: Vec<Option<bool>> = vec![None; self.expects.len()];
        let mut got_uart: Vec<Option<usize>> = vec![None; self.expects.len()];
        let mut got_uart_from: Vec<Option<usize>> = vec![None; self.expects.len()];
        let mut ee_at: Vec<(usize, f64)> = self.expects.iter().enumerate().filter_map(|(i, e)| if let Expect::Eeprom { t: Some(t), .. } = e { Some((i, *t)) } else { None }).collect();
        ee_at.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
        let mut got_ee: Vec<Option<Vec<u8>>> = vec![None; self.expects.len()];
        let mut got_tuned: Vec<Option<u64>> = vec![None; self.expects.len()];
        let mut got_fm: Vec<Option<(u32, &'static str)>> = vec![None; self.expects.len()];
        let mut got_pwm: Vec<Option<u16>> = vec![None; self.expects.len()];
        let mut fault = None;
        let mut glass_w = (128, 128);
        let mut ev = 0;
        let mut t = 0.0;
        let slice = 0.001;
        while t < self.seconds {
            while ev < events.len() && events[ev].0 <= t + 1e-9 {
                let (_, kind, i) = events[ev];
                match kind {
                    0 => { m.board.keys.insert(key_pos(&self.keys[i].1).unwrap()); }
                    1 => { m.board.keys.remove(&key_pos(&self.keys[i].1).unwrap()); }
                    2 => m.board.uart1.rx.extend(&self.uart1[i].1),
                    4 => m.stalled = true,
                    5 => m.board.ptt = true,
                    6 => m.board.ptt = false,
                    7 => m.delay_until = Some(m.board.secs() + self.delays[i].1),
                    8 => m.board.uart0.rx.extend(&self.uart0[i].1),
                    9 => m.board.ble_link = Some(true),
                    10 => m.board.ble_link = Some(false),
                    _ => {
                        // The model updates EEPROM memory at STOP. A fresh board keeps that array
                        // and the write history, discarding any uncommitted page and busy interval.
                        // Time, UART output, the BLE link, held keys, a held jack PTT and diagnostics continue.
                        let old = &mut m.board;
                        let mut b = build(old.eeprom.dev.mem.clone())?;
                        prior_rf_writes += old.rf_writes();
                        prior_assumptions.extend(old.assumptions_relied().iter().map(|a| (a.0, a.2)));
                        prior_tx.push((old.secs(), std::mem::take(&mut old.tx_log), std::mem::take(&mut old.bk.timed_writes)));
                        b.tsys = old.tsys;
                        b.inherit_drive_history(old);
                        b.inherit_diagnostics(old);
                        b.uart1.tx = old.uart1.tx.clone();
                        b.eeprom.dev.writes = old.eeprom.dev.writes.clone();
                        b.eeprom.dev.write_data_bytes = old.eeprom.dev.write_data_bytes;
                        b.keys = old.keys.clone();
                        b.ptt = old.ptt;
                        b.uart0.tx = old.uart0.tx.clone();
                        b.uart0.overrun = old.uart0.overrun;
                        b.uart0.lost = old.uart0.lost;
                        b.ble_link = old.ble_link;
                        let resets = std::mem::take(&mut m.resets);
                        m = Machine::new(b);
                        m.resets = resets;
                    }
                }
                m.board.update_pins();
                ev += 1;
            }
            t += slice;
            let result = match profile.as_mut() {
                Some(p) => p.run_until(&mut m, t),
                None => m.run_until(t),
            };
            if let Err(f) = result {
                fault = Some(f);
                break;
            }
            while let Some(&(i, st)) = shots.first() {
                if st > t + 1e-9 { break }
                let Expect::Screen { wire, mask, .. } = self.expects[i] else { unreachable!() };
                let lcd = &m.board.lcd;
                glass_w = lcd.glass_size();
                let mut px = lcd.glass_565();
                let mut raw;
                // Only the digest uses controller order. Always render failures in glass colours.
                let pixels = if !lcd.display_on || lcd.sleeping {
                    px.fill(0);
                    &px
                } else if wire {
                    let width = glass_w.0;
                    raw = Vec::with_capacity(px.len());
                    for j in 0..px.len() {
                        raw.push(lcd.wire_px(j % width, j / width));
                    }
                    &raw
                } else {
                    &px
                };
                let hash = match mask {
                    Some(m) => fnv(&masked(pixels, glass_w.0, m)),
                    None => fnv(pixels),
                };
                got_screen[i] = Some((hash, px));
                shots.remove(0);
            }
            while let Some(&(i, lt)) = levels.first() {
                if lt > t + 1e-9 { break }
                match &self.expects[i] {
                    Expect::Level { pin, .. } => {
                        let (p, bit, _) = *self.board.watched.iter().find(|w| w.2 == pin).unwrap();
                        got_level[i] = Some(m.board.tris[p] >> bit & 1 == 1 && m.board.latch[p] >> bit & 1 == 1);
                    }
                    Expect::Audible { .. } => got_level[i] = Some(m.board.audio.audible(m.board.secs())),
                    Expect::Pwm { ch, .. } => got_pwm[i] = Some(m.board.pwm_duty(*ch)),
                    Expect::Fm { .. } => {
                        let r = &m.board.i2c1.dev;
                        got_fm[i] = Some((r.tuned_khz(), if !r.enabled() { "off" } else if r.audible() { "audible" } else { "muted" }));
                    }
                    _ => got_tuned[i] = Some(m.board.tuned_hz()),
                }
                levels.remove(0);
            }
            while let Some(&(i, et)) = ee_at.first() {
                if et > t + 1e-9 { break }
                if let Expect::Eeprom { addr, bytes, .. } = &self.expects[i] {
                    got_ee[i] = Some(ee_bytes(&m.board.eeprom.dev.mem, *addr, bytes.len()));
                }
                ee_at.remove(0);
            }
            while let Some(&(i, ut)) = uart_at.first() {
                if ut > t + 1e-9 { break }
                got_uart[i] = Some(if matches!(self.expects[i], Expect::Uart0Hex { .. }) { m.board.uart0.tx.len() } else { m.board.uart1.tx.len() });
                uart_at.remove(0);
            }
            while let Some(&(i, ut)) = uart_from.first() {
                if ut > t + 1e-9 { break }
                got_uart_from[i] = Some(m.board.uart1.tx.len());
                uart_from.remove(0);
            }
        }

        if let (Some(p), Some((_, path))) = (&profile, measurement) {
            p.write(&m, path)?;
        }
        m.board.audio.finish();
        let b = &m.board;
        // A finished boot ends just before the battery comes out. The last one includes its end.
        let runs_from = |from: f64| prior_tx.iter()
            .filter(move |(end, _, _)| *end > from)
            .map(|(_, tx, writes)| (tx.as_slice(), writes.as_slice()))
            .chain((b.secs() >= from).then_some((b.tx_log.as_slice(), b.bk.timed_writes.as_slice())));
        let tx_runs = || prior_tx.iter()
            .map(|(end, tx, writes)| (*end, tx.as_slice(), writes.as_slice()))
            .chain([(b.secs(), b.tx_log.as_slice(), b.bk.timed_writes.as_slice())]);
        let violations = |from, hold| {
            let mut issues = Vec::new();
            for (tx, writes) in runs_from(from) {
                issues.extend(crate::tx_safety::tx_safety_violations(tx, from, hold));
                issues.extend(crate::tx_safety::tx_freq_lock_violations(tx, writes, from));
            }
            issues
        };
        let out_dir = PathBuf::from(std::env::var("TIDEMU_OUT").unwrap_or("/tmp/tidemu-out".into()));
        let dir = self.path.parent().and_then(|d| d.file_name()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let stem = format!("{dir}-{}", self.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
        let mut o = Outcome { passed: 0, failed: 0, lines: Vec::new() };
        let mut updates: Vec<(usize, u64)> = Vec::new();
        let res = |o: &mut Outcome, ok: bool, what: String| {
            if ok { o.passed += 1 } else { o.failed += 1 }
            o.lines.push(format!("  {} {what}", if ok { "PASS" } else { "FAIL" }));
        };
        if let Some(f) = &fault {
            res(&mut o, false, format!("CPU fault: {f}"));
        }
        let uart_text = String::from_utf8_lossy(&b.uart1.tx).into_owned();
        for (i, e) in self.expects.iter().enumerate() {
            match e {
                Expect::Screen { t, hash, line, .. } => {
                    let Some((h, px)) = &got_screen[i] else { res(&mut o, false, format!("screen @{t}s: run ended first")); continue };
                    let ok = *hash == Some(*h);
                    if !ok || update {
                        let _ = std::fs::create_dir_all(&out_dir);
                        let rgb: Vec<u8> = px.iter().flat_map(|&c| {
                            let (r, g, bl) = ((c >> 11) & 31, (c >> 5) & 63, c & 31);
                            [(r * 255 / 31) as u8, (g * 255 / 63) as u8, (bl * 255 / 31) as u8]
                        }).collect();
                        let p = out_dir.join(format!("{stem}-{t}s.png"));
                        let _ = std::fs::write(&p, png::encode_rgb(glass_w.0, glass_w.1, &rgb, 3));
                        if update {
                            updates.push((*line, *h));
                            o.lines.push(format!("  UPDATE screen @{t}s = {h:016x} ({})", p.display()));
                            continue;
                        }
                        res(&mut o, false, format!("screen @{t}s: got {h:016x}, want {} (saved {})", hash.map(|h| format!("{h:016x}")).unwrap_or("none".into()), p.display()));
                    } else {
                        res(&mut o, true, format!("screen @{t}s {h:016x}"));
                    }
                }
                Expect::Pin { t0, t1, pin, level, want } => {
                    let hit = b.pin_events.iter().find(|(et, n, v)| n == pin && v == level && *et >= *t0 && *et <= *t1);
                    let ok = hit.is_some() == *want;
                    let near: Vec<String> = b.pin_events.iter().filter(|(_, n, _)| n == pin).map(|(et, _, v)| format!("{et:.3}s→{}", *v as u8)).take(8).collect();
                    res(&mut o, ok, format!("{}pin {pin}→{} in {t0}-{t1}s{}", if *want { "" } else { "no " }, *level as u8,
                        match hit { Some(h) => format!(" (at {:.4}s)", h.0), None => format!(" (events: {})", near.join(" ")) }));
                }
                Expect::Drive { t0, t1, pin, drive, want } => {
                    let changes = b.drive_events.iter().filter(|(t, n, _)| n == pin && t >= t0 && t <= t1);
                    let hit = changes.clone().find(|(_, _, v)| v == drive);
                    let detail = match hit {
                        Some((t, _, _)) => format!(" at {t:.9}s"),
                        None if *want => {
                            let seen: Vec<_> = changes.take(8).map(|(t, _, v)| format!("{t:.9}s→{}", drive_label(*v))).collect();
                            if seen.is_empty() { " (no transitions)".into() } else { format!(" (saw {})", seen.join(" ")) }
                        }
                        None => String::new(),
                    };
                    res(&mut o, hit.is_some() == *want, format!("{}drive {pin}→{} in {t0}-{t1}s{detail}",
                        if *want { "" } else { "no " }, drive_label(*drive)));
                }
                Expect::Level { t, pin, level } => {
                    let got = got_level[i];
                    res(&mut o, got == Some(*level), format!("level {pin} @{t}s = {} (got {:?})", *level as u8, got.map(|v| v as u8)));
                }
                Expect::Uart1Text(s) => {
                    res(&mut o, uart_text.contains(s.as_str()), format!("uart1 contains {s:?}"));
                }
                Expect::Uart1Count { span, n, text } => {
                    let tx = &b.uart1.tx;
                    let (from, upto) = if span.is_some() { (got_uart_from[i].unwrap_or(tx.len()), got_uart[i].unwrap_or(tx.len())) } else { (0, tx.len()) };
                    let got = String::from_utf8_lossy(&tx[from..upto]).matches(text.as_str()).count();
                    let when = span.map(|(a, b)| format!(" in {a}-{b}s")).unwrap_or_default();
                    res(&mut o, got == *n, format!("uart1 contains {text:?} {n} times{when} (got {got})"));
                }
                Expect::Uart1Hex { t, bytes } => {
                    let upto = got_uart[i].unwrap_or(b.uart1.tx.len());
                    let ok = b.uart1.tx[..upto].windows(bytes.len().max(1)).any(|w| w == bytes.as_slice());
                    res(&mut o, ok, format!("uart1 has {:02X?} by {t}s", bytes));
                }
                Expect::Uart0Hex { t, bytes } => {
                    let upto = got_uart[i].unwrap_or(b.uart0.tx.len());
                    let ok = b.uart0.tx[..upto].windows(bytes.len().max(1)).any(|w| w == bytes.as_slice());
                    res(&mut o, ok, format!("uart0 has {:02X?} by {t}s", bytes));
                }
                Expect::Pwm { t, ch, duty } => {
                    let got = got_pwm[i].unwrap_or(0);
                    res(&mut o, got == *duty, format!("pwm{ch} duty {duty} ({duty:#06X}) at {t}s (got {got}, {got:#06X})"));
                }
                Expect::Eeprom { t, addr, bytes } => {
                    let got = got_ee[i].clone().unwrap_or_else(|| ee_bytes(&b.eeprom.dev.mem, *addr, bytes.len()));
                    let when = t.map(|t| format!(" at {t}s")).unwrap_or_default();
                    res(&mut o, &got == bytes, format!("eeprom {addr:04X} = {:02X?}{when} (got {:02X?})", bytes, got));
                }
                Expect::U4 { t0, t1, byte } => {
                    // Frames: the byte is the 8 bits sampled on P4.2 rising edges, MSB first; a frame's
                    // time is its first data edge.
                    let frames: Vec<(f64, u8)> = crate::voice_chip::decode_u4(&b.u4_edges)
                        .into_iter()
                        .filter(|f| f.3.len() >= 8)
                        .map(|f| (f.0 + (f.1 + f.2) / 1e3, f.3.iter().take(8).fold(0u8, |a, &x| a << 1 | x as u8)))
                        .collect();
                    let hit = frames.iter().any(|&(t, v)| v == *byte && t >= *t0 && t <= *t1);
                    let seen: Vec<String> = frames.iter().map(|(t, v)| format!("{t:.3}s={v:02X}")).collect();
                    res(&mut o, hit, format!("U4 byte {byte:02X} in {t0}-{t1}s (frames: {})", seen.join(" ")));
                }
                Expect::Tuned { t, hz } => {
                    let got = got_tuned[i];
                    res(&mut o, got == Some(*hz), format!("BK4819 tuned @{t}s = {:.5} MHz (got {:?})", *hz as f64 / 1e6, got.map(|g| g as f64 / 1e6)));
                }
                Expect::FskTx { t0, t1, prefix, want } => {
                    let hit = b.bk.fsk_sent.iter().find(|(t, f)| *t >= *t0 && *t <= *t1 && f.starts_with(prefix));
                    let seen: Vec<String> = b.bk.fsk_sent.iter().take(4).map(|(t, f)| format!("{t:.2}s:{}", f.iter().take(4).map(|x| format!("{x:02X}")).collect::<String>())).collect();
                    res(&mut o, hit.is_some() == *want, format!("{}FSK frame {} in {t0}-{t1}s (sent: {})", if *want { "" } else { "no " }, prefix.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" "), seen.join(" ")));
                }
                Expect::BkWrite { t0, t1, reg, val, want } => {
                    let log = &b.bk.timed_writes;
                    let hit = log.iter().find(|&&(t, r, v)| r == *reg && v == *val && t >= *t0 && t <= *t1);
                    let near: Vec<String> = log.iter().filter(|&&(t, r, _)| r == *reg && t >= *t0 - 0.5 && t <= *t1 + 0.5).take(6).map(|(t, _, v)| format!("{t:.3}s={v:04X}")).collect();
                    res(&mut o, hit.is_some() == *want, format!("{}BK4819 write {reg:02X}={val:04X} in {t0}-{t1}s{}", if *want { "" } else { "no " }, match hit { Some(h) => format!(" (at {:.4}s)", h.0), None => format!(" (near: {})", near.join(" ")) }));
                }
                Expect::BkWriteCount { t0, t1, reg, min, at_most } => {
                    let n = b.bk.timed_writes.iter().filter(|&&(t, r, _)| r == *reg && t >= *t0 && t <= *t1).count();
                    res(&mut o, if *at_most { n <= *min } else { n >= *min }, format!("BK4819 writes to {reg:02X} in {t0}-{t1}s {} {min} (got {n})", if *at_most { "<=" } else { ">=" }));
                }
                Expect::BkRead { t0, t1, reg, val, want } => {
                    let log = &b.bk.timed_reads;
                    let hit = log.iter().find(|&&(t, r, v)| r == *reg && val.is_none_or(|x| x == v) && t >= *t0 && t <= *t1);
                    let near: Vec<String> = log.iter().filter(|&&(t, r, _)| r == *reg && t >= *t0 - 0.5 && t <= *t1 + 0.5).take(6).map(|(t, _, v)| format!("{t:.3}s={v:04X}")).collect();
                    let vs = val.map_or("*".to_string(), |v| format!("{v:04X}"));
                    res(&mut o, hit.is_some() == *want, format!("{}BK4819 read {reg:02X}={vs} in {t0}-{t1}s{}", if *want { "" } else { "no " }, match hit { Some(h) => format!(" (at {:.4}s)", h.0), None => format!(" (near: {})", near.join(" ")) }));
                }
                Expect::Beep { t0, t1, hz, ms } => {
                    let hit = b.audio.beeps.iter().find(|x| x.t >= *t0 && x.t <= *t1 && x.hz >= hz.0 && x.hz <= hz.1 && x.secs * 1e3 >= ms.0 && x.secs * 1e3 <= ms.1);
                    let seen: Vec<String> = b.audio.beeps.iter().filter(|x| x.t >= *t0 - 1.0 && x.t <= *t1 + 1.0).map(|x| format!("{:.3}s {:.0} Hz {:.1} ms", x.t, x.hz, x.secs * 1e3)).collect();
                    res(&mut o, hit.is_some(), format!("beep in {t0}-{t1}s, {}-{} Hz, {}-{} ms (beeps: {})", hz.0, hz.1, ms.0, ms.1, seen.join(", ")));
                }
                Expect::Audible { t, level } => {
                    let got = got_level[i];
                    res(&mut o, got == Some(*level), format!("speaker audible @{t}s = {} (got {:?})", *level as u8, got.map(|v| v as u8)));
                }
                Expect::RdaWrite { t0, t1, reg, val } => {
                    let log = &b.i2c1.dev.log;
                    let hit = log.iter().find(|&&(t, r, v)| r == *reg && v == *val && t >= *t0 && t <= *t1);
                    let near: Vec<String> = log.iter().filter(|&&(t, r, _)| r == *reg && t >= *t0 - 1.0 && t <= *t1 + 1.0).take(6).map(|(t, _, v)| format!("{t:.3}s={v:04X}")).collect();
                    res(&mut o, hit.is_some(), format!("RDA5807 write {reg:02X}={val:04X} in {t0}-{t1}s{}", match hit { Some(h) => format!(" (at {:.4}s)", h.0), None => format!(" (near: {})", near.join(" ")) }));
                }
                Expect::Fm { t, khz, state } => {
                    let got = got_fm[i];
                    res(&mut o, got == Some((*khz, state.as_str())), format!("RDA5807 @{t}s = {:.3} MHz {state} (got {:?})", *khz as f64 / 1000.0, got.map(|(k, s)| (k as f64 / 1000.0, s))));
                }
                Expect::NoWrites(what) => {
                    let (n, detail) = match *what {
                        WriteTarget::Rf => (prior_rf_writes + b.rf_writes(), "RF chip register writes".to_string()),
                        WriteTarget::Eeprom => (b.eeprom.dev.writes.len() as u64, format!("EEPROM bytes written{}", ee_spans(b.eeprom.dev.writes.keys().copied()))),
                        WriteTarget::EepromData => (b.eeprom.dev.write_data_bytes, "EEPROM write data bytes accepted".to_string()),
                        WriteTarget::EepromRange(lo, hi) => {
                            (b.eeprom.dev.writes.range(lo..=hi).count() as u64, format!("EEPROM bytes written in {lo:04X}-{hi:04X}"))
                        }
                        WriteTarget::Apc => {
                            // Each write to either byte of PWM1 updates the TX timeline,
                            // even when the very next instruction clears the duty.
                            let peak = tx_runs().flat_map(|(_, tx, _)| tx).map(|s| s.apc).max().unwrap_or(0);
                            (u64::from(peak), "peak APC (PWM1) duty".to_string())
                        }
                    };
                    res(&mut o, n == 0, format!("{detail} = {n}"));
                }
                Expect::TxSafety(from, hold) => {
                    let v = violations(*from, *hold);
                    let samples: usize = tx_runs().map(|(_, tx, _)| tx.len()).sum();
                    let keyups = tx_runs().flat_map(|(_, tx, _)| tx).filter(|s| s.rf_tx).count();
                    res(&mut o, v.is_empty(), format!("TX safety from {from}s ({samples} timeline samples, {keyups} with RF TX){}", if v.is_empty() { String::new() } else { format!(": {}", v.join("; ")) }));
                }
                Expect::TxUnsafe(from, hold, want) => {
                    let v = violations(*from, *hold);
                    let hit = v.iter().any(|x| want.as_ref().is_none_or(|w| x.contains(w.as_str())));
                    let what = want.as_ref().map(|w| format!(" containing {w:?}")).unwrap_or_default();
                    res(&mut o, hit, format!("TX safety violation{what} from {from}s (self-test){}", if v.is_empty() { ": none found".into() } else { format!(": {}", v.join("; ")) }));
                }
                Expect::NoTx(from) => {
                    let a = runs_from(*from)
                        .find_map(|(tx, _)| crate::tx_safety::tx_activity(tx, *from));
                    res(&mut o, a.is_none(), format!("no TX activity from {from}s{}", a.map(|a| format!(" (first: {a})")).unwrap_or_default()));
                }
                Expect::AssumptionMax(k, max) => {
                    // Over every power-on. These three aren't counts: two are flags and one is a longest gap.
                    let counts = prior_assumptions.iter().copied().chain(b.assumptions_relied().into_iter().map(|a| (a.0, a.2))).filter(|a| a.0 == k).map(|a| a.1);
                    let n = if matches!(k.as_str(), "keypad-column-pullups" | "cpu-timing" | "wdt-period") { counts.max().unwrap_or(0) } else { counts.sum() };
                    res(&mut o, n <= *max, format!("assumption {k} = {n} (max {max})"));
                }
                Expect::NoUnknownSfr => {
                    let ok = b.unknown_sfr.is_empty() && b.notes.is_empty();
                    res(&mut o, ok, format!("no unknown SFR accesses or notes (sfr {:02X?}, notes {:?})", b.unknown_sfr.keys().collect::<Vec<_>>(), b.notes));
                }
                Expect::Uart0Lost { min, max } => {
                    let n = b.uart0.lost;
                    res(&mut o, n >= *min && n <= *max, format!("uart0 lost {n} bytes, want {min}-{max} (sent {} back)", b.uart0.tx.len()));
                }
                Expect::Uart1Lost { min, max } => {
                    let n = b.uart1.lost;
                    res(&mut o, n >= *min && n <= *max, format!("uart1 lost {n} bytes, want {min}-{max} (sent {} back)", b.uart1.tx.len()));
                }
                Expect::NoNotes => {
                    let ok = b.notes.is_empty() && b.unknown_sfr.is_empty() && m.resets.is_empty() && b.xram_oob.is_empty();
                    res(&mut o, ok, format!("no notes/unknown SFRs/resets (notes {:?}, sfr {:02X?}, resets {:?})", b.notes, b.unknown_sfr.keys().collect::<Vec<_>>(), m.resets));
                }
            }
        }
        // Blank 0xFF glyphs draw ~7x slower, which shows up later as a WDT reset or a screen
        // mismatch far from the cause. Fail at the cause instead.
        if b.font.reads > 0 && b.font.data.is_empty() && !self.no_font_ok {
            res(&mut o, false, "font ROM read without a font dump (add `font`, or `no-font-ok` if meant)".into());
        }
        if update && !updates.is_empty() {
            let text = std::fs::read_to_string(&self.path).map_err(|e| e.to_string())?;
            let mut lines: Vec<String> = text.lines().map(String::from).collect();
            for (ln, h) in updates {
                lines[ln - 1] = with_hash(&lines[ln - 1], h);
            }
            std::fs::write(&self.path, lines.join("\n") + "\n").map_err(|e| e.to_string())?;
        }
        let _ = FSYS;
        Ok(o)
    }
}

#[cfg(test)]
mod tests {
    use super::with_hash;

    #[test]
    fn fm_data_bias_from_scenario_or_command_line_survives_a_power_cycle() {
        use std::fs;

        let dir = std::env::temp_dir().join(format!("tidemu-fm-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("read.scn");
        fs::write(dir.join("read.bin"), [
            0xa2, 0xb6,        // MOV C,P3.6
            0x92, 0xc3,        // MOV P4.3,C (AMP)
            0x75, 0xa4, 0x08,  // MOV P4TRIS,#8
            0x80, 0xfe,        // SJMP $
        ]).unwrap();
        for (directive, flag, level) in [("", false, 1), ("fm-sda-low", false, 0), ("", true, 0)] {
            fs::write(&file, format!("app read.bin\nseconds 0.005\n{directive}\npower-cycle 0.002\n\
                expect-level 0.001 AMP {level}\nexpect-level 0.004 AMP {level}\n")).unwrap();
            let mut args = vec!["--scenario".into(), file.to_str().unwrap().into()];
            if flag {
                args.push("--fm-sda-low".into());
            }
            crate::cli::run(args).unwrap();
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    /// TD-H3 bus stimulus. SCL is P1.6 and SDA is P5.0, driven low or released via P5TRIS.
    fn eeprom_program(bytes: &[u8], stop: bool) -> Vec<u8> {
        let mut code = vec![0x75, 0xd8, 0xfe, 0x75, 0xa1, 0x40]; // SDA latch low, SCL output high
        let mut edge = |op: &[u8]| {
            code.extend_from_slice(op);
            code.extend([0x7f, 32, 0xdf, 0xfe]); // MOV R7,#32 / DJNZ R7,$ for the bus timing
        };
        let (high, low) = (&[0xd2, 0x96], &[0xc2, 0x96]); // SETB / CLR SCL
        edge(&[0x75, 0xa5, 1]); // START
        edge(low);
        for byte in bytes {
            for bit in (0..8).rev() {
                edge(&[0x75, 0xa5, u8::from(byte & (1 << bit) == 0)]);
                edge(high);
                edge(low);
            }
            edge(&[0x75, 0xa5, 0]); // release for ACK
            edge(high);
            edge(low);
        }
        if stop {
            edge(&[0x75, 0xa5, 1]);
            edge(high);
            edge(&[0x75, 0xa5, 0]);
        }
        code.extend([0x80, 0xfe]); // SJMP $
        code
    }

    #[test]
    fn eeprom_data_before_stop_and_power_cycle() {
        use std::fs;

        let dir = std::env::temp_dir().join(format!("tidemu-eeprom-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("write.scn");
        let bytes = [0xa0, 0x00, 0x12, 0x5a];
        for (len, stop) in [(3, true), (4, false), (4, true)] {
            fs::write(dir.join("write.bin"), eeprom_program(&bytes[..len], stop)).unwrap();
            let committed = len == 4 && stop;
            let value = if committed { "5A" } else { "FF" };
            // First stop the CPU on the next boot to test evidence from the first boot alone.
            // Then let it run twice to check that the accepted byte count accumulates.
            for (cycle, boots) in [("", 1), ("power-cycle 0.002\nstall 0.002\n", 1), ("power-cycle 0.002\n", 2)] {
                fs::write(&file, format!("app write.bin\nseconds 0.005\neeprom-twr 5\n{cycle}\
                    expect-no-writes eeprom-data\nexpect-no-writes eeprom\nexpect-no-writes eeprom 0012-0012\n\
                    expect-no-writes eeprom 0013-0014\nexpect-eeprom 0012 {value}\nexpect-no-notes\n")).unwrap();
                let out = super::Scenario::load(&file).unwrap().run(crate::board::key, false).unwrap();
                let accepted = (len - 3) * boots;
                let passes = [accepted == 0, !committed, !committed, true, true, true];
                assert_eq!(out.failed, passes.iter().filter(|&&ok| !ok).count(), "{:?}", out.lines);
                assert_eq!(out.lines.len(), passes.len());
                for (line, pass) in out.lines.iter().zip(passes) {
                    assert_eq!(line.trim_start().starts_with("PASS"), pass, "{:?}", out.lines);
                }
                assert!(out.lines[0].ends_with(&format!("= {accepted}")), "{:?}", out.lines);
            }
        }
        for bad in ["eeprom-data 0000-0012", "eeprom 0013-0012", "eeprom-dataa"] {
            fs::write(&file, format!("app write.bin\nexpect-no-writes {bad}\n")).unwrap();
            assert!(super::Scenario::load(&file).is_err(), "{bad}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn apc_pulse_is_visible_after_clearing_duty_and_cycling_power() {
        use std::fs;

        let dir = std::env::temp_dir().join(format!("tidemu-apc-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("pulse.scn");
        // A single write, immediately cleared. Stop the CPU at the second
        // power-on so a second pulse cannot mask loss of the first record.
        for (address, value, duty) in [(0x42, 0, 0), (0x42, 7, 7), (0x43, 1, 256)] {
            fs::write(dir.join("pulse.bin"), [
                0x90, 0xf1, address, // MOV DPTR,#PWM1 duty byte
                0x74, value, 0xf0,  // MOV A,#value / MOVX @DPTR,A
                0xe4, 0xf0,         // CLR A / MOVX @DPTR,A
                0x80, 0xfe,         // SJMP $
            ]).unwrap();
            for cycle in ["", "power-cycle 0.002\nstall 0.002\n"] {
                fs::write(&file, format!("app pulse.bin\nseconds 0.005\n{cycle}\
                    expect-pwm 0.004 1 0\nexpect-no-writes apc\nexpect-no-tx\n\
                    expect-tx-safety\nexpect-no-tx 0.003\nexpect-tx-safety 0.003\n")).unwrap();
                let out = super::Scenario::load(&file).unwrap().run(crate::board::key, false).unwrap();
                assert_eq!(out.failed, if duty == 0 { 0 } else { 3 }, "{:?}", out.lines);
                assert_eq!(out.passed + out.failed, 6, "{:?}", out.lines);
                assert!(out.lines[1].contains(&format!("= {duty}")), "{:?}", out.lines);
            }
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    fn outcome(name: &str, code: &[u8], body: &str) -> Result<super::Outcome, String> {
        let dir = std::env::temp_dir().join(format!("tidemu-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("app.bin"), code).unwrap();
        let file = dir.join("run.scn");
        std::fs::write(&file, format!("app app.bin\nseconds 0.005\n{body}")).unwrap();
        let out = super::Scenario::load(&file).and_then(|s| s.run(crate::board::key, false));
        std::fs::remove_dir_all(&dir).unwrap();
        out
    }

    #[test]
    fn a_held_jack_ptt_survives_a_power_cycle() {
        // Turn VHF TX on only if P1.1 is low at start-up.
        let code = [
            0x20, 0x91, 0x06, // JB P1.1,done
            0x75, 0xc0, 0x00, // MOV P4,#0
            0x75, 0xa4, 0x20, // MOV P4TRIS,#20H
            0x80, 0xfe,       // done: SJMP $
        ];
        for (press, failed) in [("0.001-0.004", 2), ("0.002-0.004", 2), ("0.001-0.0015", 0)] {
            let out = outcome("jack", &code, &format!("power-cycle 0.002\njack-ptt {press}\nexpect-no-tx\nexpect-no-drive 0-0.005 VHF-TX-EN 0\n")).unwrap();
            assert_eq!(out.failed, failed, "{press}: {:?}", out.lines);
        }
    }

    #[test]
    fn a_window_sees_a_continuing_hazard_but_not_the_boot_before_it() {
        // Both TX paths low, then nothing changes. The NOPs put an instruction boundary exactly on the cycle.
        let paths = [0x75, 0xc0, 0x00, 0x75, 0xa4, 0xa0, 0, 0, 0, 0, 0x80, 0xfe];
        let out = outcome("window", &paths, "expect-tx-safety 0.001\nexpect-no-tx 0.001\n").unwrap();
        assert_eq!(out.failed, 2, "{:?}", out.lines);
        let out = outcome("window", &paths, "power-cycle 0.003\nstall 0.003\nexpect-drive 0.003-0.003 VHF-TX-EN z\n\
            expect-no-tx 0.003\nexpect-tx-safety 0.003\nexpect-tx-safety 0.0029\n").unwrap();
        assert_eq!(out.lines.iter().map(|l| l.trim_start().starts_with("PASS")).collect::<Vec<_>>(), [true, true, true, false], "{:?}", out.lines);
        for bad in ["expect-no-tx NaN", "expect-tx-safety NaN", "expect-tx-safety inf", "expect-tx-safety hold NaN", "expect-tx-safety hold -1", "expect-no-tx 0 1", "expect-tx-safety hold 1 hold 2"] {
            assert!(outcome("window", &paths, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn notes_and_assumption_counts_span_power_cycles() {
        // Write SPDR twice so the second write collides.
        let code = [0x75, 0xec, 0x50, 0x75, 0xee, 0x11, 0x75, 0xee, 0x10, 0x80, 0xfe];
        for cycle in ["", "power-cycle 0.002\nstall 0.002\n"] {
            let out = outcome("notes", &code, &format!("{cycle}expect-no-notes\nexpect-no-unknown-sfr\nexpect-assumption-max cpu-timing 1\n")).unwrap();
            assert_eq!(out.failed, 2, "{:?}", out.lines);
        }
    }

    #[test]
    fn updating_a_hash_keeps_the_rest_of_the_line() {
        assert_eq!(with_hash("expect-screen 4.0", 0xAB), "expect-screen 4.0 00000000000000ab");
        assert_eq!(with_hash("expect-screen 4.0 12  # home", 0xAB), "expect-screen 4.0 00000000000000ab  # home");
        assert_eq!(with_hash("expect-screen 4.0 12 mask 0-15 # clock", 0xAB), "expect-screen 4.0 00000000000000ab mask 0-15  # clock");
        assert_eq!(with_hash("expect-wire-screen 4 12 area 0-20 10-40", 0xAB), "expect-wire-screen 4 00000000000000ab area 0-20 10-40");
    }
}
