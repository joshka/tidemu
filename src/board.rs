// SPDX-License-Identifier: MIT OR Apache-2.0
//! The radio board (TD-H3 by default; other wirings via `boards::BoardConfig`): the Cmsemicon CMS80F261x's SFRs/XSFRs (docs/hardware.md), on-chip peripherals, and the wiring to
//! the off-chip devices in `chip`. Register and bit meanings come from the CMS8S6990C manual [S12]
//! and the CMS80F261x manual [S17]; the tags are listed in docs/sources.md.

use crate::clocks::clocks;
use crate::cpu::{Bus, Cpu};
use crate::boards::{BoardConfig, Fm, Pin, Rf, TD_H3};
use crate::assumptions::assumption;
use crate::chip::{bk4819::*, eeprom::*, font_rom::FontRom, i2c::*, lcd::Lcd};
use crate::mdu::Mdu;
use crate::tx_safety::TxSample;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

mod spi;
#[cfg(test)]
mod fm_line;

pub use crate::cpu::FSYS;
pub const XRAM_SIZE: usize = 4096;
/// tidemu-only marker in undecoded XDATA that lets firmware notice it's being emulated: reads "H3EM", writes are ignored. On silicon this range
/// is [unknown] (open bus, 0xFF or an XRAM alias), so firmware must also write 0 to the first byte and see it unchanged.
pub const EMU_MARKER_ADDR: u16 = 0xEF00;
pub const EMU_MARKER: [u8; 4] = *b"H3EM";

/// The TD-H3's BK4819 data line: time from SCK↓ until a 0→1 bit reads as 1 at the MCU, both counted from the start of
/// their instruction. On a radio 0.31 µs was too short and 0.54 µs was enough, counted from the end of the first
/// instruction instead, which makes them 0.42 and 0.65 µs here (docs/accuracy.md, "The radio chip's data line").
pub const RF_SDIO_RISE: f64 = 0.55e-6;

// SFR addresses (CMS8S6990C UM §2.5 table).
const P0: u8 = 0x80;
const PCON: u8 = 0x87;
const TCON: u8 = 0x88;
const TMOD: u8 = 0x89;
const TL0: u8 = 0x8A;
const TL1: u8 = 0x8B;
const TH0: u8 = 0x8C;
const TH1: u8 = 0x8D;
const CKCON: u8 = 0x8E;
const CLKDIV: u8 = 0x8F;
const P1: u8 = 0x90;
const TA: u8 = 0x96;
const WDCON: u8 = 0x97;
const SCON0: u8 = 0x98;
const SBUF0: u8 = 0x99;
const P0TRIS: u8 = 0x9A;
const P2: u8 = 0xA0;
const P1TRIS: u8 = 0xA1;
const P2TRIS: u8 = 0xA2;
const P3TRIS: u8 = 0xA3;
const P4TRIS: u8 = 0xA4;
const P5TRIS: u8 = 0xA5;
const IE: u8 = 0xA8;
const EIE2: u8 = 0xAA;
const P3: u8 = 0xB0;
const EIF2: u8 = 0xB2;
const IP: u8 = 0xB8;
const EIP2: u8 = 0xBA;
const P4: u8 = 0xC0;
const P5: u8 = 0xD8;
const ADRESL: u8 = 0xDC;
const ADRESH: u8 = 0xDD;
const ADCON1: u8 = 0xDE;
const ADCON0: u8 = 0xDF;
const SCON1: u8 = 0xEA;
const SBUF1: u8 = 0xEB;
const SPCR: u8 = 0xEC;
const SPSR: u8 = 0xED;
const SPDR: u8 = 0xEE;
const MLOCK: u8 = 0xFB;
const MADRL: u8 = 0xFC;
const MADRH: u8 = 0xFD;
const MDATA: u8 = 0xFE;
const MCTRL: u8 = 0xFF;
/// SFR page select. CMS80F261x Reference Manual V1.0.8 [S17] §2.5: SFRS = 0x00 → BANK0, 0x01 → BANK1, other values
/// "No Access". The banked addresses are 0xD1–D7, 0xD9–DF, 0xE1–E7, 0xE9–EF, 0xF1–F7 (35 addresses); every
/// other SFR address is the same register in both banks.
const SFRS: u8 = 0x92;
fn banked(a: u8) -> bool {
    matches!(a, 0xD1..=0xD7 | 0xD9..=0xDF | 0xE1..=0xE7 | 0xE9..=0xEF | 0xF1..=0xF7)
}
/// BANK1 registers that exist ([S17] §2.5 BANK1 table): FUNCCR1 0xE2, PCON1 0xE3, SCON2/SBUF2 0xE4/E5,
/// SCON3/SBUF3 0xE6/E7, MD0–MD5 0xE9–EE, ARCON 0xEF. The other banked BANK1 addresses are "--".
/// MD0-MD5 and ARCON are in `mdu.rs`. The others aren't modelled; accesses are noted.
fn bank1_name(a: u8) -> Option<&'static str> {
    Some(match a {
        0xE2 => "FUNCCR1", 0xE3 => "PCON1", 0xE4 => "SCON2", 0xE5 => "SBUF2", 0xE6 => "SCON3", 0xE7 => "SBUF3",
        _ => return None,
    })
}

const PORT_SFR: [u8; 6] = [P0, P1, P2, P3, P4, P5];
const TRIS_SFR: [u8; 6] = [P0TRIS, P1TRIS, P2TRIS, P3TRIS, P4TRIS, P5TRIS];

/// SFRs this model implements or knows to be plain storage. Anything else gets reported.
const KNOWN_SFR: &[u8] = &[
    P0, PCON, TCON, TMOD, TL0, TL1, TH0, TH1, CKCON, CLKDIV, P1, 0x91, TA, WDCON, SCON0, SBUF0,
    P0TRIS, P2, P1TRIS, P2TRIS, P3TRIS, P4TRIS, P5TRIS, IE, EIE2, P3, EIF2, IP, 0xB9, EIP2, P4,
    P5, ADRESL, ADRESH, ADCON1, ADCON0, SCON1, SBUF1, SPCR, SPSR, SPDR, MLOCK, MADRL, MADRH,
    MDATA, MCTRL, SFRS,
];

/// SFRs that don't start at 0: [S17]'s reset values, and what a TD-H3 had after a start, a watchdog reset and a software
/// reset. WDCON depends on the reset (`Machine::do_reset`), and ports read their pins.
const RESET_SFR: [(u8, u8); 8] =
    [(CKCON, 0x07), (0xD4, 0xFF), (0xD5, 0xFF), (ADCON1, 0x40), (SPCR, 0x04), (0xEF, 0xFF), (MADRL, 0x3F), (MCTRL, 0x10)];
/// XSFRs that don't start at 0, read from a TD-H3 after each of the three. [S17] gives 0 for all but the last two:
/// the input pin choices of the timers, capture, ADC trigger and PWM brake (F0C0-F0CD), and the comparators' and op amps'
/// controls.
const RESET_XSFR: [(u16, u8); 22] = [
    (0xF0C0, 0xFF), (0xF0C1, 0xFF), (0xF0C2, 0xFF), (0xF0C3, 0xFF), (0xF0C4, 0xFF), (0xF0C5, 0xFF), (0xF0C6, 0xFF),
    (0xF0C7, 0xFF), (0xF0C8, 0xFF), (0xF0C9, 0xFF), (0xF0CA, 0xFF), (0xF0CB, 0xFF), (0xF0CC, 0xFF), (0xF0CD, 0xFF),
    (0xF501, 0x10), (0xF504, 0x10), (0xF520, 0x20), (0xF521, 0x10), (0xF523, 0x20), (0xF524, 0x10),
    (0xF694, 0xFF), (0xF695, 0xFF),
];

pub const XS_BOOTCON: u16 = 0xF691;
pub const SOFTWARE_RESET: &str = "software reset (WDCON.SWRST)";
/// Instructions after `TA = 0x55` during which a protected write is accepted.
pub const TA_WINDOW: u64 = 3;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum BootMap {
    /// While in BOOT mode, code reads at 0x0000..len come from the bootloader image.
    Remap,
    /// The bootloader sits at `boot_base` in flash and runs from there.
    Linear,
}

/// The high address byte of `MOVX @Ri`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RiPage {
    /// Always 0. Measured on a TD-H3 for MOVX A,@R0, with six settings of P2, DPH0, DPH1 and DPS. Inferred for @R1 and
    /// for writes.
    #[default]
    Zero,
    /// The selected DPH, as the manuals say. To check that an image doesn't depend on it.
    Dph,
    /// P2, as on the original 8051.
    P2,
}

impl RiPage {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "0" => Self::Zero,
            "dph" => Self::Dph,
            "p2" => Self::P2,
            _ => return None,
        })
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Zero => "0",
            Self::Dph => "DPH",
            Self::P2 => "P2",
        }
    }
}

pub struct Uart {
    pub tx: Vec<u8>,
    pub rx: VecDeque<u8>,
    tx_busy_until: u64,
    rx_next: u64,
    pub sbuf_in: u8,
    pub log_name: &'static str,
    pub echo: bool,
    /// Hold RX until this byte has been transmitted (a host waiting for a beacon).
    pub rx_wait_for: Option<u8>,
    /// Lose a byte that falls due while RI is still set, as a real receiver does (scenario `uart0-overrun`).
    /// Off, a byte waits for RI to clear.
    pub overrun: bool,
    /// Bytes lost that way.
    pub lost: u32,
}

impl Uart {
    fn new(name: &'static str) -> Self {
        Uart { tx: Vec::new(), rx: VecDeque::new(), tx_busy_until: 0, rx_next: 0, sbuf_in: 0, log_name: name, echo: false, rx_wait_for: None, overrun: false, lost: 0 }
    }
}

/// Switching point as a fraction of supply. One TD-H3 registered all 380 presses
/// in a probe that left about 18 µs for recovery. Half supply fits that result,
/// but the precise voltage and timing have not been measured (docs/accuracy.md).
const KEY_HIGH: f64 = 0.5;

/// A TD-H3 column has 100 pF more at the CPU's pin than a row has (C2, C7, C225 [S1 sheet 2]), as a part of a line's 1 nF.
const KEY_COLUMN_EXTRA: f64 = 0.1;

/// Only changes on matrix pins can change a charging group. In particular,
/// toggling a serial clock must not reconnect the keypad.
#[derive(Default, PartialEq, Eq)]
struct KeyPins {
    outputs: [u8; 6],
    high: [u8; 6],
    pull_up: [u8; 6],
}

#[derive(Clone, Copy)]
struct KeyLine {
    voltage: f64, // fraction of supply
    rate: f64,    // 1 / (R C) per second, zero while driven or floating
}

/// Logical row index meaning "wired straight to ground" (keys the scan finds with no row driven).
/// Logical keys use the TD-H3 matrix (6 rows × 3 columns); `BoardConfig::key_map` maps them.
pub const ROW_GND: usize = 6;
/// Logical rows ≥ this are raw physical positions (row − RAW_ROW, column) on the board's own matrix,
/// bypassing `key_map`: key names `mR.C` (main.rs), for mapping an unknown keypad.
pub const RAW_ROW: usize = 100;

/// Key name → (row index or ROW_GND, column index). TD-H3 matrix
/// (rows P0.0..P0.3 = 0..3, P2.6 = 4, P2.7 = 5; columns P2.3 = 0, P2.4 = 1, P2.5 = 2).
pub fn key(name: &str) -> Option<(usize, usize)> {
    Some(match name {
        "menu" => (3, 2),
        "up" => (3, 1),
        "exit" => (3, 0),
        "down" => (2, 1),
        "1" => (1, 2),
        "2" => (1, 1),
        "3" => (1, 0),
        "4" => (0, 2),
        "5" => (0, 1),
        "6" => (0, 0),
        "7" => (5, 2),
        "8" => (5, 1),
        "9" => (5, 0),
        "*" | "star" => (4, 2),
        "0" => (4, 1),
        "#" | "hash" => (4, 0),
        "ptta" | "ptt" => (ROW_GND, 0),
        "pttb" => (ROW_GND, 1),
        "light" | "flashlight" | "side1" | "slot2" => (ROW_GND, 2),
        // H8 top key and side key 2; no effect on the TD-H3.
        "top" | "slot1" => (ROW_GND, 3),
        "side2" | "slot3" => (ROW_GND, 4),
        // Raw physical matrix position on the selected board: mR.C (R = row index, or the row count
        // for "to ground"; C = column index). See boards.rs.
        n if n.starts_with('m') || matches!(n, "bt" | "bluetooth" | "ab" | "vfo-ab") => raw_key(n)?,
        _ => return None,
    })
}

/// Parse a raw key name `mR.C` into its logical position (RAW_ROW + R, C).
pub fn raw_key(name: &str) -> Option<(usize, usize)> {
    // H8 P3.0-column keys with known roles: 0x18 Bluetooth, 0x19 A/B VFO.
    let name = match name {
        "bt" | "bluetooth" => "m2.0",
        "ab" | "vfo-ab" => "m1.0",
        n => n,
    };
    let (r, c) = name.strip_prefix('m')?.split_once('.')?;
    Some((RAW_ROW + r.parse::<usize>().ok()?, c.parse().ok()?))
}

/// TD-H3 outputs logged by `drive_events` and `pin_events`. Other boards use `Board::cfg.watched`.
pub const WATCHED: &[(usize, u8, &str)] = TD_H3.watched;

pub(crate) fn drive_label(drive: Option<bool>) -> &'static str {
    match drive {
        Some(false) => "0",
        Some(true) => "1",
        None => "z",
    }
}

/// Per-pin use seen in a run: bit set if the firmware drove the pin as an output with both levels
/// (`toggled`) or sampled it as an input (`sampled`). Reported for pins the board config doesn't name.
#[derive(Default, Clone)]
pub struct PinUse {
    pub toggled: [u8; 6],
    pub sampled: [u8; 6],
    last_out: [u8; 6],
    seen_out: [u8; 6],
    seen_tris: [u8; 6],
}

pub struct Board {
    /// Pin wiring of the board being emulated (boards.rs).
    pub cfg: &'static BoardConfig,
    pub pin_use: PinUse,
    /// AT1846S model (td-h8a); idle on BK4819 boards. Shares `bk.signals` and `bk.noise_floor_dbm`.
    pub at: crate::chip::at1846s::At1846s,
    pub cpu_code: Vec<u8>,
    pub boot_image: Option<Vec<u8>>,
    pub boot_map: BootMap,
    pub boot_base: u16,
    pub boot_mode: bool,
    /// BOOTCON choice applied at the next reset.
    pub boot_next: Option<bool>,
    pub sfr: [u8; 128],
    /// BANK1 SFR storage for banked addresses 0xD0..0xFF (SFRS = 1).
    pub sfr_page1: [u8; 48],
    /// The multiply/divide unit (BANK1 0xE9..0xEF).
    pub mdu: Mdu,
    pub xram: Vec<u8>,
    pub xsfr: Vec<u8>,
    pub latch: [u8; 6],
    pub tris: [u8; 6],
    pins_in: [u8; 6],
    /// Lines on a board with capacitors, indexed by row, ground, then column.
    key_lines: Vec<KeyLine>,
    key_mask: [u8; 6],
    key_from: Option<(KeyPins, BTreeSet<(usize, usize)>)>,
    key_t: u64,
    key_samples: u64,
    key_high: f64,
    pub tsys: u64,
    /// CPU speed: at 2 an instruction takes the clocks in `clocks.rs`, at 3 half as many again. (The name is from when the
    /// CPU counted cycles of two clocks.) Fractions of a clock carry over in `tsys_frac`.
    pub tsys_per_cycle: f64,
    tsys_frac: f64,
    // Timer0/1
    t_pre: [u64; 2],
    // TA
    ta_state: u8,
    ta_open_until: u64,
    ta_saved: Vec<(u8, u64)>,
    pub instr_count: u64,
    // WDT
    wdt_count: u64,
    pub wdt_resets: u32,
    pub wdt_reset_enabled: bool,
    pub reset_request: Option<&'static str>,
    // ADC
    /// Clocks the conversion takes, from the write that starts it until that instruction ends.
    adc_starting: Option<u64>,
    adc_done_at: Option<u64>,
    /// Battery conversions started in these windows (s) never finish (`adc-dead`).
    pub adc_dead: Vec<(f64, f64)>,
    pub adc_values: BTreeMap<u8, u16>,
    spi: spi::Spi,
    // Flash IAP
    pub flash_log: Vec<String>,
    // Devices
    pub lcd: Lcd,
    pub font: FontRom,
    pub eeprom: I2cBus<Eeprom>,
    pub i2c1: I2cBus<crate::chip::rda5807::Rda5807>,
    /// BK1080 FM receiver on the `cfg.i2c1` pins when `cfg.fm == Fm::Bk1080` (td-h8a); `i2c1` is idle then.
    pub fm_bk: I2cBus<crate::chip::bk1080::Bk1080>,
    pub i2c2: I2cBus<I2cStub>,
    pub bk: Bk4819,
    pub uart0: Uart,
    pub uart1: Uart,
    /// Pressed keys as (row index or ROW_GND, column index).
    pub keys: BTreeSet<(usize, usize)>,
    pub ptt: bool,
    /// BLE module link output on P4.0 (hal_ble_link): Some(level) once a scenario uses `ble-link`.
    pub ble_link: Option<bool>,
    // Diagnostics
    pub unknown_sfr: BTreeMap<u8, (u32, u32)>,
    pub unknown_xsfr: BTreeMap<u16, (u32, u32, u8)>,
    pub xram_oob: BTreeMap<u16, u32>,
    pub notes: Vec<String>,
    noted: BTreeSet<String>,
    /// Unverified model assumptions the firmware relied on in this run: key → (first time s, count).
    /// Reported, not failed: each is a hardware unknown that only a real radio can
    /// settle. Keys and texts: `ASSUMPTIONS`.
    pub assumptions: BTreeMap<&'static str, (f64, u64)>,
    /// TD-H3 only. Model released P3.6 as low on the shared FM/U4 wire. The default is pulled up.
    /// Set before power-on. The MCU read low on a radio, but the voltage at the FM chip is unknown.
    pub fm_sda_low: bool,
    /// How long the BK4819's data line takes to read 1 once the chip lets it rise (s). A fall is instant.
    pub rf_sdio_rise_s: f64,
    /// When that line started to rise; None while it is low.
    rf_sdio_up: Option<f64>,
    /// Longest interval between watchdog clears while WDTRE was set, in Tsys.
    pub wdt_max_gap: u64,
    pub trace_io: bool,
    /// Caller addresses from the CPU stack (innermost first), refreshed each step while EEPROM
    /// tracing is on.
    pub call_stack: [u16; 8],
    /// Where MOVX @Ri gets its high address byte.
    pub movx_ri: RiPage,
    /// MOVX @Ri accesses, and how many of them another [`RiPage`] would have sent elsewhere.
    pub movx_ri_count: u64,
    pub movx_ri_differ: u64,
    /// Watched outputs by port. Serial clocks and other unrelated pins change frequently.
    watched_mask: [u8; 6],
    driven_last: [u8; 6],
    high_last: [u8; 6],
    apc_last: u16,
    /// TX timeline for `expect-tx-safety` / `expect-no-tx`: a sample whenever the RF path
    /// pins, APC duty or the RF chip's TX state change.
    pub tx_log: Vec<TxSample>,
    /// U4 voice chip tracing: P4.2 (clock) edges with the P3.6 (data) level at each edge.
    pub trace_u4: bool,
    u4_last_clk: Option<bool>,
    pub u4_edges: Vec<(f64, bool, bool)>,
    /// (seconds, watched pin, new MCU drive). Some(false) drives low, Some(true) high,
    /// and None releases the pin. This says nothing about voltage on an input.
    pub drive_events: Vec<(f64, &'static str, Option<bool>)>,
    /// Legacy changes of "driven high" after time zero. Both low and released are false.
    pub pin_events: Vec<(f64, &'static str, bool)>,
    /// Audio path observer (src/audio.rs): sources, amp, P4.6 beeps.
    pub audio: crate::audio::AudioMonitor,
    /// Battery ramps and TX sag for ADC channel 8 (src/battery.rs).
    pub battery: crate::battery::BatteryModel,
    /// PC of the instruction being executed (for notes).
    pub pc: u16,
}

impl Board {
    /// A TD-H3 board.
    pub fn new(app: &[u8], font: Vec<u8>, eeprom: Vec<u8>) -> Self {
        Self::with_config(app, font, eeprom, &TD_H3)
    }

    pub fn with_config(app: &[u8], font: Vec<u8>, eeprom: Vec<u8>, cfg: &'static BoardConfig) -> Self {
        let mut code = vec![0xFFu8; 0x10000];
        code[..app.len().min(0x10000)].copy_from_slice(&app[..app.len().min(0x10000)]);
        let mut adc_values = BTreeMap::new();
        adc_values.insert(cfg.batt_adc, 0xD00); // battery: arbitrary "healthy" raw value [inferred]
        let mut b = Board {
            cfg,
            pin_use: PinUse::default(),
            at: crate::chip::at1846s::At1846s::new(),
            cpu_code: code,
            boot_image: None,
            boot_map: BootMap::Remap,
            boot_base: 0xF800,
            boot_mode: false,
            boot_next: None,
            sfr: [0; 128],
            sfr_page1: [0; 48],
            mdu: Mdu::default(),
            xram: vec![0; XRAM_SIZE],
            xsfr: vec![0; 0x800],
            latch: [0xFF; 6],
            tris: [0; 6],
            pins_in: [0xFF; 6],
            key_lines: Vec::new(),
            key_mask: cfg.rows.iter().chain(cfg.cols).fold([0; 6], |mut mask, &(p, b)| {
                mask[p] |= 1 << b;
                mask
            }),
            key_from: None,
            key_t: 0,
            key_samples: 0,
            key_high: KEY_HIGH,
            tsys: 0,
            tsys_per_cycle: 2.0,
            tsys_frac: 0.0,
            t_pre: [0; 2],
            ta_state: 0,
            ta_open_until: 0,
            ta_saved: Vec::new(),
            instr_count: 0,
            wdt_count: 0,
            wdt_resets: 0,
            wdt_reset_enabled: true,
            reset_request: None,
            adc_starting: None,
            adc_done_at: None,
            adc_dead: Vec::new(),
            adc_values,
            spi: spi::Spi::default(),
            flash_log: Vec::new(),
            lcd: Lcd::new(),
            font: FontRom::new(font),
            eeprom: {
                let mut b = I2cBus::new("eeprom", Eeprom::new(eeprom));
                b.limits = Some(AT24C64_LIMITS);
                b
            },
            i2c1: I2cBus::new("rda5807", crate::chip::rda5807::Rda5807::new()),
            fm_bk: I2cBus::new("bk1080", crate::chip::bk1080::Bk1080::new()),
            i2c2: I2cBus::new("u4", I2cStub { addrs: vec![], seen: BTreeMap::new() }),
            bk: Bk4819::new(),
            uart0: Uart::new("uart0"),
            uart1: Uart::new("uart1"),
            keys: BTreeSet::new(),
            ptt: false,
            ble_link: None,
            unknown_sfr: BTreeMap::new(),
            unknown_xsfr: BTreeMap::new(),
            xram_oob: BTreeMap::new(),
            notes: Vec::new(),
            noted: BTreeSet::new(),
            assumptions: BTreeMap::new(),
            fm_sda_low: false,
            rf_sdio_rise_s: if cfg.name == "td-h3" { RF_SDIO_RISE } else { 0.0 },
            rf_sdio_up: Some(f64::NEG_INFINITY),
            wdt_max_gap: 0,
            trace_io: false,
            call_stack: [0; 8],
            movx_ri: RiPage::Zero,
            movx_ri_count: 0,
            movx_ri_differ: 0,
            watched_mask: cfg.watched.iter().fold([0; 6], |mut mask, &(p, b, _)| {
                mask[p] |= 1 << b;
                mask
            }),
            driven_last: [0; 6],
            high_last: [0; 6],
            apc_last: 0,
            tx_log: Vec::new(),
            trace_u4: false,
            u4_last_clk: None,
            u4_edges: Vec::new(),
            drive_events: Vec::new(),
            pin_events: Vec::new(),
            audio: Default::default(),
            battery: Default::default(),
            pc: 0,
        };
        b.reset_regs();
        b
    }

    /// Tuned RF frequency in Hz, from whichever RF chip this board has.
    pub fn tuned_hz(&self) -> u64 {
        if self.cfg.rf == Rf::At1846s { self.at.tuned_hz() } else { self.bk.tuned_hz() }
    }
    pub fn rf_rx_on(&self) -> bool {
        if self.cfg.rf == Rf::At1846s { self.at.rx_on() } else { self.bk.rx_on() }
    }
    /// APC (PWM1) duty, XSFR F142/F143; 200 = full.
    pub fn apc_duty(&self) -> u16 {
        self.pwm_duty(1)
    }
    /// PWM channel `ch` duty register (16-bit, XSFR 0xF140 + 2·ch low, +1 high).
    pub fn pwm_duty(&self, ch: u8) -> u16 {
        let a = 0xF140 + 2 * ch as u16;
        self.xs(a) as u16 | (self.xs(a + 1) as u16) << 8
    }
    pub fn rf_tx_on(&self) -> bool {
        if self.cfg.rf == Rf::At1846s { self.at.tx_on() } else { self.bk.tx_on() }
    }
    pub fn rf_dbm(&self) -> f64 {
        if self.cfg.rf == Rf::At1846s { self.at.dbm() } else { self.bk.dbm() }
    }
    /// Backlight level in percent from the board's backlight drive (`BoardConfig::backlight`): PWM duty / period,
    /// or 0/100 for a GPIO-switched backlight.
    pub fn backlight_pct(&self) -> u32 {
        match self.cfg.backlight {
            crate::boards::Backlight::Pwm { duty, period } => {
                let d = self.xs(duty) as u32 | (self.xs(duty + 1) as u32) << 8;
                let p = (self.xs(period) as u32 | (self.xs(period + 1) as u32) << 8).max(1);
                (d * 100 / p).min(100)
            }
            crate::boards::Backlight::Gpio((p, b)) => {
                if self.drive(p, b) == Some(true) { 100 } else { 0 }
            }
        }
    }
    pub fn rf_writes(&self) -> u64 {
        if self.cfg.rf == Rf::At1846s { self.at.writes } else { self.bk.writes }
    }

    /// Port bits the firmware toggled as outputs or sampled as inputs that this board's config
    /// doesn't name: (pin, "out"/"in"/"out+in"). Feeds the report's pin-use line.
    pub fn unmapped_pins(&self) -> Vec<(Pin, &'static str)> {
        let nets = self.cfg.nets();
        let mut v = Vec::new();
        for p in 0..6 {
            for b in 0..8u8 {
                if nets.iter().any(|n| n.0 == (p, b)) {
                    continue;
                }
                let (o, i) = (self.pin_use.toggled[p] >> b & 1 == 1, self.pin_use.sampled[p] >> b & 1 == 1);
                match (o, i) {
                    (true, true) => v.push(((p, b), "out+in")),
                    (true, false) => v.push(((p, b), "out")),
                    (false, true) => v.push(((p, b), "in")),
                    _ => {}
                }
            }
        }
        v
    }

    /// Record a divergence or surprise once.
    pub fn note(&mut self, s: String) {
        if self.noted.insert(s.clone()) {
            crate::diag!("[note] t={:.3}s pc={:#06X} {}", self.secs(), self.pc, s);
            self.notes.push(s);
        }
    }

    /// Record that the firmware relied on a model assumption (`ASSUMPTIONS`).
    pub fn assume(&mut self, key: &'static str) {
        let t = self.secs();
        self.assumptions.entry(key).or_insert((t, 0)).1 += 1;
    }

    /// Assumptions relied on, including ones derived from device counters at the end of a run.
    pub fn assumptions_relied(&self) -> Vec<(&'static str, f64, u64)> {
        let mut v: Vec<_> = self.assumptions.iter().map(|(k, (t, n))| (*k, *t, *n)).collect();
        if self.lcd.pixels > 0 {
            v.push(("lcd-glass-mapping", f64::NAN, self.lcd.pixels));
        }
        if self.cfg.rf == Rf::Bk4819 {
            if self.bk.reads[0x67] > 0 {
                v.push(("bk4819-rssi-scale", f64::NAN, self.bk.reads[0x67]));
            }
            if let crate::chip::bk4819::Settle::Step(_) = self.bk.settle {
                let n = self.bk.reads[0x67] + self.bk.reads[0x0C];
                if n > 0 {
                    v.push(("bk4819-settling-step", f64::NAN, n));
                }
            }
            if self.bk.settling_reads > 0 {
                v.push(("bk4819-settling", f64::NAN, self.bk.settling_reads));
            }
            if self.bk.stale_reads > 0 {
                v.push(("bk4819-retune", f64::NAN, self.bk.stale_reads));
            }
            let ng = self.bk.reads[0x63] + self.bk.reads[0x65];
            if ng > 0 {
                v.push(("bk4819-noise-glitch", f64::NAN, ng));
            }
            let reads = self.bk.reads.iter().sum();
            if reads > 0 && self.rf_sdio_rise_s > 0.0 {
                v.push(("bk4819-data-rise", f64::NAN, reads));
            }
            let sq = self.bk.squelch_writes;
            if sq > 0 {
                v.push(("bk4819-squelch-thresholds", f64::NAN, sq));
            }
        }
        if self.key_samples > 0 || self.pin_use_sampled_any(self.cfg.cols) {
            v.push(("keypad-column-pullups", f64::NAN, 1));
        }
        if self.key_samples > 0 {
            v.push(("keypad-input-threshold", f64::NAN, self.key_samples));
        }
        if self.wdt_max_gap > 0 {
            v.push(("wdt-period", f64::NAN, self.wdt_max_gap * 100 / self.wdt_period()));
        }
        v.push(("cpu-timing", f64::NAN, 1));
        v.sort_by_key(|a| (assumption(a.0).map(|x| x.evidence), a.0));
        v
    }

    fn pin_use_sampled_any(&self, pins: &[Pin]) -> bool {
        pins.iter().any(|&(p, b)| self.pin_use.sampled[p] >> b & 1 == 1)
    }

    pub fn secs(&self) -> f64 {
        self.tsys as f64 / FSYS as f64
    }

    pub fn reset_regs(&mut self) {
        self.sfr = [0; 128];
        for (a, v) in RESET_SFR {
            *self.s_mut(a) = v;
        }
        self.sfr_page1 = [0; 48];
        self.mdu = Mdu::default();
        self.latch = [0xFF; 6];
        self.tris = [0; 6];
        self.xsfr.fill(0);
        for (a, v) in RESET_XSFR {
            self.xsfr[(a - 0xF000) as usize] = v;
        }
        self.wdt_count = 0;
        self.adc_starting = None;
        self.adc_done_at = None;
        // Nothing that was under way carries over: a byte on the SPI bus, or part of a timer count.
        self.spi = spi::Spi::default();
        self.t_pre = [0; 2];
        self.ta_state = 0;
        self.lcd.reset();
        self.lcd.glass_mode = self.cfg.glass_mode;
        self.update_pins();
    }

    fn s(&self, a: u8) -> u8 {
        self.sfr[(a - 0x80) as usize]
    }
    fn s_mut(&mut self, a: u8) -> &mut u8 {
        &mut self.sfr[(a - 0x80) as usize]
    }
    pub fn xs(&self, a: u16) -> u8 {
        self.xsfr[(a - 0xF000) as usize]
    }

    // ------------------------------------------------------------ pins

    /// The MCU's drive on a pin: Some(level) if output, None if input (high-Z).
    fn drive(&self, port: usize, bit: u8) -> Option<bool> {
        if self.tris[port] & (1 << bit) != 0 {
            Some(self.latch[port] & (1 << bit) != 0)
        } else {
            None
        }
    }
    /// MCU drive or passive line level. A device can still pull SDA low.
    fn level(&self, port: usize, bit: u8) -> bool {
        self.drive(port, bit).unwrap_or_else(|| {
            !(self.fm_sda_low && (port, bit) == (3, 6) && self.cfg.name == "td-h3")
        })
    }
    fn lv(&self, p: Pin) -> bool {
        self.level(p.0, p.1)
    }

    fn set_in(&mut self, port: usize, bit: u8, v: bool) {
        if v {
            self.pins_in[port] |= 1 << bit;
        } else {
            self.pins_in[port] &= !(1 << bit);
        }
    }

    /// Is the named WATCHED pin driven by the MCU (an output)?
    pub fn tris_of(&self, name: &str) -> bool {
        self.cfg.watched.iter().find(|w| w.2 == name).is_some_and(|&(p, b, _)| self.tris[p] >> b & 1 == 1)
    }

    /// Propagate MCU pin outputs to devices and device outputs back to input pins.
    pub fn update_pins(&mut self) {
        let c = self.cfg;
        // Font ROM (H3: CS# P1.4, SCLK P1.7, SI P3.7, SO → P1.5).
        let (cs, sclk, si) = (self.lv(c.font_cs), self.lv(c.font_sclk), self.lv(c.font_si));
        self.font.update(cs, sclk, si);
        // EEPROM (H3: SCL P1.6, SDA P5.0).
        let (scl, sda) = (self.lv(c.eeprom_scl), self.lv(c.eeprom_sda));
        if self.eeprom.dev.trace {
            self.eeprom.dev.ctx = (self.secs(), self.pc, self.call_stack);
        }
        let now = self.secs();
        self.eeprom.now = now;
        self.eeprom.dev.now = now;
        self.eeprom.update(scl, sda);
        for (name, seen, lim) in std::mem::take(&mut self.eeprom.timing.pending) {
            let src = AT24C64_LIMITS.source;
            self.note(timing_note("EEPROM I²C", name, seen, lim, src));
        }
        // Bus 1 (RDA5807; H3 SCL P3.7, SDA P3.6). Bus 2 (U4; H3 SCL P4.2, SDA P3.6): wired-AND
        // when both buses share SDA.
        let (b1, b2) = (c.i2c1, c.i2c2);
        let shared = b2.is_some_and(|b| b.1 == b1.1);
        let sda1 = self.lv(b1.1) && (!shared || self.i2c2.sda_out());
        if c.fm == Fm::Bk1080 {
            self.fm_bk.dev.now = self.secs();
            self.fm_bk.update(self.lv(b1.0), sda1);
        } else {
            self.i2c1.dev.now = self.secs();
            self.i2c1.update(self.lv(b1.0), sda1);
        }
        if let Some((scl2, sda2p)) = b2 {
            let sda2 = self.lv(sda2p) && (!shared || self.i2c1.sda_out());
            self.i2c2.update(self.lv(scl2), sda2);
        }
        // RF chip 3-wire bus (H3 BK4819: SDIO P5.2, SCN P5.3, SCK P5.4).
        let sdio_m = self.drive(c.rf_sdio.0, c.rf_sdio.1);
        let (scn, sck) = (self.lv(c.rf_scn), self.lv(c.rf_sck));
        match c.rf {
            Rf::Bk4819 => {
                self.bk.now = self.secs();
                self.bk.update(scn, sck, sdio_m.unwrap_or(true));
                if let Some((seen, lim)) = self.bk.t_nxt_pending.take() {
                    self.note(timing_note("BK4819 read", "tNXT", seen, lim, "BK4819 datasheet §2.6"));
                }
            }
            Rf::At1846s => {
                self.at.now = self.secs();
                self.at.update(scn, sck, sdio_m.unwrap_or(true), &self.bk.signals, self.bk.noise_floor_dbm);
            }
        }
        // LCD reset (H3 P0.7, active low).
        if let Some(r) = c.lcd_rst {
            if !self.lv(r) && !self.lcd.sleeping {
                self.lcd.reset();
                self.lcd.glass_mode = c.glass_mode;
            }
        }

        // Inputs: start from the MCU drive or passive level, then let devices pull down.
        for p in 0..6 {
            let mut v = 0u8;
            for bit in 0..8 {
                if self.level(p, bit) {
                    v |= 1 << bit;
                }
            }
            self.pins_in[p] = v;
        }
        let so = if !cs { self.font.so } else { true };
        let (fso, esda) = (c.font_so, c.eeprom_sda);
        self.set_in(fso.0, fso.1, so && self.lv(fso));
        self.set_in(esda.0, esda.1, self.lv(esda) && self.eeprom.sda_out());
        let s1 = b1.1;
        let mut sda = self.lv(s1) && if c.fm == Fm::Bk1080 { self.fm_bk.sda_out() } else { self.i2c1.sda_out() };
        if shared {
            sda &= self.i2c2.sda_out();
        }
        self.set_in(s1.0, s1.1, sda);
        if let Some((_, s2)) = b2.filter(|_| !shared) {
            self.set_in(s2.0, s2.1, self.lv(s2) && self.i2c2.sda_out());
        }
        let out = sdio_m.unwrap_or(if c.rf == Rf::At1846s { self.at.sdio_out } else { self.bk.sdio_out });
        self.rf_sdio_up = match (out, sdio_m) {
            (false, _) => None,
            (true, Some(_)) => Some(f64::NEG_INFINITY), // the MCU drives it hard
            (true, None) => self.rf_sdio_up.or(Some(self.secs())),
        };
        if sdio_m.is_none() {
            let high = self.rf_sdio_up.is_some_and(|t| self.secs() - t >= self.rf_sdio_rise_s);
            self.set_in(c.rf_sdio.0, c.rf_sdio.1, high);
        }
        // RF chip squelch output (AT1846S GPIO6) on an MCU input.
        if let (Some(q), Rf::At1846s) = (c.rf_sq, c.rf) {
            if self.drive(q.0, q.1).is_none() {
                self.at.now = self.secs();
                self.at.evaluate(&self.bk.signals, self.bk.noise_floor_dbm);
                let gpio6 = self.at.regs[0][0x1F] >> 12 & 3;
                let v = match gpio6 { 1 => self.at.squelch_open(), 2 => false, _ => true };
                self.set_in(q.0, q.1, v);
            }
        }
        // Jack PTT on P1.1 when it's a GPIO (P11CFG = 0).
        if self.xs(0xF011) == 0 && self.ptt {
            self.set_in(c.ptt.0, c.ptt.1, false);
        }
        // BLE link (hal_ble_link, P4.0): high while a host is connected, driven only when a scenario says so.
        if let Some(v) = self.ble_link {
            self.set_in(4, 0, v);
        }
        self.keypad();
        self.log_pins();
        self.sample_audio();
        if let (true, Some((ck, dt))) = (self.trace_u4, b2) {
            let (clk, dat) = (self.lv(ck), self.lv(dt) && self.i2c1.sda_out() && self.i2c2.sda_out());
            if Some(clk) != self.u4_last_clk {
                self.u4_last_clk = Some(clk);
                self.u4_edges.push((self.secs(), clk, dat));
            }
        }
    }

    /// Feed the audio observer: amp and BEEP outputs, BK4819 REG_47/REG_30, RDA5807 mute.
    /// Pins from the board config: "AMP" in `cfg.watched` (H3 P4.3, H8 P5.3), "BEEP" in `cfg.other` (P4.6 on all boards).
    fn sample_audio(&mut self) {
        let out = |b: &Self, p: usize, n: u8| b.tris[p] >> n & 1 == 1 && b.latch[p] >> n & 1 == 1;
        let amp = self.cfg.watched.iter().find(|w| w.2 == "AMP").is_some_and(|&(p, n, _)| out(self, p, n));
        let beep = self.cfg.other.iter().find(|o| o.1 == "BEEP").is_some_and(|&((p, n), _)| out(self, p, n));
        let i = crate::audio::AudioInputs {
            amp,
            beep_pin: beep,
            bk47: self.bk.regs[0x47],
            bk30: self.bk.regs[0x30],
            rda_audible: self.i2c1.dev.audible(),
        };
        let now = self.secs();
        self.audio.sample(now, i);
    }

    fn record_drive(&mut self, port: usize, bit: u8, name: &'static str, drive: Option<bool>) {
        let t = self.secs();
        self.drive_events.push((t, name, drive));
        if self.bk.trace || self.trace_io {
            crate::diag!("[drive] t={t:.9} {name}={}", drive_label(drive));
        }
        if let Some(trace) = &self.bk.diagnostic {
            trace.event(self.tsys, "gpio_drive", || serde_json::json!({
                "port":port, "bit":bit, "name":name, "drive":drive_label(drive),
            }));
        }
    }

    /// Battery removal releases any remaining outputs. Keep the drive history across
    /// the fresh board in a power-cycle scenario, leaving legacy pin events per boot.
    pub(crate) fn inherit_drive_history(&mut self, old: &mut Board) {
        self.drive_events = std::mem::take(&mut old.drive_events);
        for &(port, bit, name) in self.cfg.watched {
            if old.drive(port, bit).is_some() {
                self.record_drive(port, bit, name, None);
            }
        }
    }

    /// Keep what earlier power-ons reported. The new board may already hold setup warnings.
    pub(crate) fn inherit_diagnostics(&mut self, old: &mut Board) {
        let setup = std::mem::replace(&mut self.notes, std::mem::take(&mut old.notes));
        self.noted = std::mem::take(&mut old.noted);
        for n in setup {
            if self.noted.insert(n.clone()) {
                self.notes.push(n);
            }
        }
        self.unknown_sfr = std::mem::take(&mut old.unknown_sfr);
        self.unknown_xsfr = std::mem::take(&mut old.unknown_xsfr);
        self.xram_oob = std::mem::take(&mut old.xram_oob);
    }

    fn log_drives(&mut self) {
        // Only walk the named pins when one changed. Latch writes to inputs don't count.
        let driven = std::array::from_fn(|p| self.tris[p] & self.watched_mask[p]);
        let high = std::array::from_fn(|p| self.latch[p] & driven[p]);
        if driven == self.driven_last && high == self.high_last {
            return;
        }
        for &(port, bit, name) in self.cfg.watched {
            let mask = 1 << bit;
            let high_changed = (high[port] ^ self.high_last[port]) & mask != 0;
            if !high_changed && (driven[port] ^ self.driven_last[port]) & mask == 0 {
                continue;
            }
            self.record_drive(port, bit, name, self.drive(port, bit));
            // Keep the original projection for expect-pin and tools parsing [pin] lines.
            if self.tsys > 0 && high_changed {
                let value = high[port] & mask != 0;
                if self.bk.trace {
                    crate::diag!("[pin] t={:.4} {name} {}", self.secs(), value as u8);
                }
                self.pin_events.push((self.secs(), name, value));
            }
        }
        self.driven_last = driven;
        self.high_last = high;
    }

    fn log_pins(&mut self) {
        // With --trace-bk, also log APC (PWM1 duty, XSFR F142/F143) changes in line with the BK writes.
        let apc = self.xs(0xF142) as u16 | (self.xs(0xF143) as u16) << 8;
        if self.battery.sag.is_some() {
            let tx = self.rf_tx_on();
            if (tx, apc) != self.battery.load() {
                let now = self.secs();
                self.battery.step(now, tx, apc);
            }
        }
        if apc != self.apc_last {
            if self.bk.trace {
                crate::diag!("[apc] t={:.4} duty {apc} ({apc:#06X})", self.secs());
            }
            self.apc_last = apc;
        }
        self.log_drives();
        self.log_tx(apc);
    }

    /// RF path enables: (name, is TX path, active). Active = driven low (paths are active-low).
    pub fn rf_paths(&self) -> [(&'static str, bool, bool); 4] {
        let mut out = [("", false, false); 4];
        for (i, name) in ["VHF-RX-EN", "VHF-TX-EN", "UHF-TX-EN", "UHF-RX-EN"].into_iter().enumerate() {
            let on = self.cfg.watched.iter().find(|w| w.2 == name).is_some_and(|&(p, b, _)| self.drive(p, b) == Some(false));
            out[i] = (name, name.contains("TX"), on);
        }
        out
    }

    fn log_tx(&mut self, apc: u16) {
        let paths = self.rf_paths();
        self.bk.fc_paths = Some([paths[0].2, paths[3].2]);
        let mask = paths.iter().enumerate().fold(0u8, |m, (i, p)| m | (p.2 as u8) << i);
        let s = TxSample { t: self.secs(), paths: mask, apc, rf_tx: self.rf_tx_on() };
        if self.tx_log.last().is_none_or(|l| l.paths != s.paths || l.apc != s.apc || l.rf_tx != s.rf_tx) {
            self.tx_log.push(s);
        }
    }

    /// Set the fraction of the supply at which a keypad line reads high.
    /// The default is inferred. Try 0.7 for the datasheet's guaranteed high.
    pub fn set_key_high(&mut self, fraction: f64) -> Result<(), String> {
        if self.cfg.key_rc.is_none() {
            return Err(format!("key-high needs a keypad timing model, which {} lacks", self.cfg.name));
        }
        if !(fraction > 0.0 && fraction < 1.0) {
            return Err("key-high must be a fraction greater than 0 and less than 1".into());
        }
        self.key_high = fraction;
        Ok(())
    }

    /// Resolve the key matrix: each pressed key joins its row and column line; a group is low
    /// if any member is driven low (or is ground). `keys` hold logical (TD-H3) positions.
    fn keypad(&mut self) {
        if self.keys.is_empty() && self.cfg.key_rc.is_none() {
            return;
        }
        let mut pins = KeyPins::default();
        if self.cfg.key_rc.is_some() {
            self.charge_lines();
            for (p, &mask) in self.key_mask.iter().enumerate() {
                pins.outputs[p] = self.tris[p] & mask;
                pins.high[p] = self.latch[p] & pins.outputs[p];
                // PxUP, CMS80F261x manual [S17 §7.1]. Changes call update_pins() at the write.
                pins.pull_up[p] = self.xsfr[16 * p + 10] & mask;
            }
            if self.key_from.as_ref().is_some_and(|(old, keys)| *old == pins && *keys == self.keys) {
                self.set_lines();
                return;
            }
        }
        let (rows, cols) = (self.cfg.rows, self.cfg.cols);
        let gnd = rows.len();
        // Nodes: rows 0..gnd, gnd = GND, then columns.
        let n_nodes = gnd + 1 + cols.len();
        let mut parent: Vec<usize> = (0..n_nodes).collect();
        fn find(p: &mut [usize], x: usize) -> usize {
            let mut x = x;
            while p[x] != x {
                p[x] = p[p[x]];
                x = p[x];
            }
            x
        }
        let keys: Vec<(usize, usize)> = self.keys.iter().copied().collect();
        for (r, c) in keys {
            let phys = if r >= RAW_ROW { Some((r - RAW_ROW, c)) } else { (self.cfg.key_map)((r, c)) };
            let Some((pr, pc)) = phys else {
                self.note(format!("key ({r}, {c}) has no position on {}", self.cfg.name));
                continue;
            };
            let pr = if pr >= gnd { gnd } else { pr };
            if pc >= cols.len() {
                continue;
            }
            let (a, b) = (find(&mut parent, pr), find(&mut parent, gnd + 1 + pc));
            parent[a] = b;
        }
        let pin_of = |n: usize| -> Option<Pin> {
            if n < gnd { Some(rows[n]) } else if n == gnd { None } else { Some(cols[n - gnd - 1]) }
        };
        let mut low = vec![false; n_nodes];
        for n in 0..n_nodes {
            let is_low = match pin_of(n) { None => true, Some((p, b)) => self.drive(p, b) == Some(false) };
            if is_low {
                let g = find(&mut parent, n);
                low[g] = true;
            }
        }
        if let Some(rc) = self.cfg.key_rc {
            for n in 0..n_nodes {
                parent[n] = find(&mut parent, n);
            }
            self.join_lines(&parent, &pins, &low, rc);
            self.key_from = Some((pins, self.keys.clone()));
            self.set_lines();
            return;
        }
        for n in 0..n_nodes {
            let g = find(&mut parent, n);
            if let (true, Some((p, b))) = (low[g], pin_of(n)) {
                self.set_in(p, b, false);
            }
        }
    }

    /// Integrate the *old* circuit up to this port write, switch change or read.
    /// This also covers pulses between reads and a switch opening mid-rise.
    fn charge_lines(&mut self) {
        let dt = (self.tsys - self.key_t) as f64 / FSYS as f64;
        self.key_t = self.tsys;
        if dt > 0.0 {
            for line in &mut self.key_lines {
                if line.rate > 0.0 && line.voltage < 1.0 {
                    line.voltage = 1.0 - (1.0 - line.voltage) * (-dt * line.rate).exp();
                }
            }
        }
    }

    fn set_lines(&mut self) {
        let c = self.cfg;
        for (i, &(p, b)) in c.rows.iter().chain(c.cols).enumerate() {
            let n = if i < c.rows.len() { i } else { i + 1 }; // ground sits between them
            self.set_in(p, b, self.key_lines[n].voltage >= self.key_high);
        }
    }

    /// A driven group settles at once (100 Ω in series). Otherwise conserve charge
    /// when joining lines, then charge their parallel capacitors through all pull-ups.
    fn join_lines(&mut self, group: &[usize], pins: &KeyPins, low: &[bool], rc: f64) {
        let gnd = self.cfg.rows.len();
        if self.key_lines.is_empty() {
            self.key_lines = (0..group.len()).map(|n| KeyLine {
                voltage: if n > gnd { 1.0 } else { 0.0 },
                rate: 0.0,
            }).collect();
        }
        for g in 0..group.len() {
            if group[g] != g {
                continue;
            }
            let lines = (0..group.len()).filter(|&n| group[n] == g && n != gnd);
            let (mut high, mut cap, mut charge, mut pull) = (false, 0.0, 0.0, 0.0);
            for n in lines.clone() {
                let (p, b) = if n < gnd { self.cfg.rows[n] } else { self.cfg.cols[n - gnd - 1] };
                high |= pins.high[p] & (1 << b) != 0;
                // Units of 1 nF and 1/(10 kΩ) [S1, sheet 2]. The CPU adds a
                // typical 32 kΩ [S16 p. 35] only when PxUP enables it.
                let c = if n > gnd { 1.0 + KEY_COLUMN_EXTRA } else { 1.0 };
                cap += c;
                charge += c * self.key_lines[n].voltage;
                if n > gnd {
                    pull += 1.0;
                }
                if pins.pull_up[p] & (1 << b) != 0 {
                    pull += 10.0 / 32.0;
                }
            }
            if low[g] && high {
                self.note("a pressed key joins a key row driven high to a line held low".into());
            }
            let state = if low[g] || high {
                KeyLine { voltage: if low[g] { 0.0 } else { 1.0 }, rate: 0.0 }
            } else {
                KeyLine { voltage: charge / cap, rate: pull / (rc * cap) }
            };
            for n in lines {
                self.key_lines[n] = state;
            }
        }
    }

    // ------------------------------------------------------------ time

    /// Advance the peripherals by an instruction of `clocks`, scaled by `tsys_per_cycle`.
    pub fn tick(&mut self, clocks: u32) {
        let x = clocks as f64 * (self.tsys_per_cycle / 2.0) + self.tsys_frac;
        let dt = x as u64;
        self.tsys_frac = x - dt as f64;
        self.tsys += dt;
        self.start_units();
        self.spi_tick();
        self.timer(0, dt);
        self.timer(1, dt);
        self.wdt(dt);
        if let Some(t) = self.adc_done_at {
            if self.tsys >= t {
                self.adc_complete();
            }
        }
        self.uarts();
    }

    /// Start what the instruction that just ended wrote to: these units count from there.
    fn start_units(&mut self) {
        self.mdu.instruction_done(self.tsys);
        if let Some(clocks) = self.adc_starting.take() {
            self.adc_done_at = Some(self.tsys + clocks);
        }
    }

    /// Clocks of a battery or voltage reading: 16 periods of the ADC clock, which ADCON1.6-4 (ADCKS) sets to Fsys/2 to
    /// Fsys/256. On a TD-H3 one reading with Fsys/128 was timed, by polling. The count fits 2036 to 2072 clocks, so 16
    /// periods (2048) fit and the 18.5 of [S17] §24.2.4 (2368) don't. Other dividers weren't timed.
    fn adc_clocks(&self) -> u64 {
        16 * (2 << (self.s(ADCON1) >> 4 & 7))
    }

    /// Timers 0 and 1 ([S17] §TMOD/TCON/CKCON): TRn = TCON bit 4/6, TFn = bit 5/7, mode = TMOD bits 1:0 / 5:4,
    /// clock Tsys/4 when CKCON T0M (bit 3) / T1M (bit 4) is set, else Tsys/12. Mode 3 isn't modelled (runs as mode 0).
    fn timer(&mut self, n: usize, dt: u64) {
        let (tr, tf, ckm, sh, tl_r, th_r) = if n == 0 { (0x10, 0x20, 0x08, 0, TL0, TH0) } else { (0x40, 0x80, 0x10, 4, TL1, TH1) };
        if self.s(TCON) & tr == 0 {
            return;
        }
        let div = if self.s(CKCON) & ckm != 0 { 4 } else { 12 };
        self.t_pre[n] = self.t_pre[n] % div + dt; // `div` may have changed since the last step
        let k = self.t_pre[n] / div;
        self.t_pre[n] %= div;
        if k == 0 {
            return;
        }
        let mode = (self.s(TMOD) >> sh) & 3;
        let (tl, th) = (self.s(tl_r) as u32, self.s(th_r) as u32);
        match mode {
            1 => {
                let v = (th << 8 | tl) + k as u32;
                if v > 0xFFFF {
                    *self.s_mut(TCON) |= tf;
                }
                let v = v & 0xFFFF; // multiple overflows within one step are not possible in practice
                *self.s_mut(tl_r) = v as u8;
                *self.s_mut(th_r) = (v >> 8) as u8;
            }
            2 => {
                let mut v = tl + k as u32;
                while v > 0xFF {
                    *self.s_mut(TCON) |= tf;
                    v = v - 0x100 + th;
                }
                *self.s_mut(tl_r) = v as u8;
            }
            _ => {
                let v = (th << 5 | (tl & 0x1F)) + k as u32;
                if v > 0x1FFF {
                    *self.s_mut(TCON) |= tf;
                }
                *self.s_mut(tl_r) = (v & 0x1F) as u8;
                *self.s_mut(th_r) = ((v >> 5) & 0xFF) as u8;
            }
        }
    }

    pub fn wdt_period(&self) -> u64 {
        let wts = self.s(CKCON) >> 5;
        let e = match wts { 6 => 24, 7 => 26, n => 17 + n as u32 };
        1u64 << e
    }

    /// CMS80F261x Reference Manual V1.0.8 [S17] §3.4 / WDCON (§3.1): the counter runs on Tsys; an overflow sets WDTIF
    /// (bit 3) and, if WDTRE (bit 1) is set, resets the CPU and sets WDTRF (bit 2). Overflow time per
    /// CKCON.WTS (`wdt_period`). WDTCLR (bit 0) clears the counter.
    fn wdt(&mut self, dt: u64) {
        self.wdt_count += dt;
        if self.s(WDCON) & 0x02 != 0 && self.wdt_count > self.wdt_max_gap {
            self.wdt_max_gap = self.wdt_count;
        }
        if self.wdt_count >= self.wdt_period() {
            self.wdt_count = 0;
            *self.s_mut(WDCON) |= 0x08; // WDTIF
            if self.s(WDCON) & 0x02 != 0 && self.wdt_reset_enabled {
                *self.s_mut(WDCON) |= 0x04; // WDTRF
                self.wdt_resets += 1;
                self.reset_request = Some("watchdog");
            }
        }
    }

    fn adc_complete(&mut self) {
        self.adc_done_at = None;
        let ch = (self.s(ADCON1) & 0x0F) | if self.s(ADCON0) & 0x80 != 0 { 0x10 } else { 0 };
        let mut v = *self.adc_values.get(&ch).unwrap_or(&0x800) & 0xFFF;
        if ch == self.cfg.batt_adc {
            self.assume("battery-scale");
            let (now, tx, duty) = (self.secs(), self.rf_tx_on(), self.apc_duty());
            self.battery.step(now, tx, duty);
            v = self.battery.raw(now, v, tx) & 0xFFF;
        }
        // Left-aligned 12-bit result: ADRESH = v[11:4], ADRESL[7:4] = v[3:0].
        *self.s_mut(ADRESH) = (v >> 4) as u8;
        *self.s_mut(ADRESL) = ((v & 0xF) << 4) as u8;
        *self.s_mut(ADCON0) &= !0x02;
        *self.s_mut(EIF2) |= 0x10;
    }

    fn baud_tsys(&self, uart1: bool) -> u64 {
        // Fsys/16/(65536 - reload) per bit; 10 bits per byte.
        let base = if uart1 { 0xF5C1 } else { 0xF5C5 };
        let reload = self.xs(base) as u64 | (self.xs(base + 1) as u64) << 8;
        let n = 65536 - reload.min(65535);
        16 * n * 10
    }

    fn uarts(&mut self) {
        for u1 in [false, true] {
            let (scon, t_byte) = (if u1 { SCON1 } else { SCON0 }, self.baud_tsys(u1));
            let now = self.tsys;
            let u = if u1 { &mut self.uart1 } else { &mut self.uart0 };
            let mut set = 0u8;
            if u.tx_busy_until != 0 && now >= u.tx_busy_until {
                u.tx_busy_until = 0;
                set |= 0x02;
            }
            let s = self.sfr[(scon - 0x80) as usize];
            let rx_ok = s & 0x10 != 0 && s & 0x01 == 0 && (!u1 || self.xsfr[0x011] == 2);
            if let Some(w) = u.rx_wait_for {
                if u.tx.contains(&w) {
                    u.rx_wait_for = None;
                    u.rx_next = now + 20 * t_byte;
                }
            }
            if rx_ok && u.rx_wait_for.is_none() && !u.rx.is_empty() && now >= u.rx_next {
                u.sbuf_in = u.rx.pop_front().unwrap();
                u.rx_next = now + t_byte;
                set |= 0x01;
            } else if u.overrun && s & 0x11 == 0x11 && u.rx_wait_for.is_none() && !u.rx.is_empty() && now >= u.rx_next {
                u.rx.pop_front(); // RI still set: SBUF keeps the old byte [inferred; S17 doesn't say]
                u.rx_next = now + t_byte;
                u.lost += 1;
            }
            self.sfr[(scon - 0x80) as usize] |= set;
        }
    }

    // ------------------------------------------------------------ TA and resets

    /// Interrupt entry/exit: an ISR doesn't consume the TA window of the code it interrupted
    /// (emulator default; real-chip behaviour [unknown]).
    pub fn ta_irq(&mut self, entering: bool) {
        if entering {
            let rem = self.ta_open_until.saturating_sub(self.instr_count);
            self.ta_saved.push((self.ta_state, rem));
            self.ta_state = 0;
        } else if let Some((st, rem)) = self.ta_saved.pop() {
            self.ta_state = st;
            self.ta_open_until = self.instr_count + rem;
        }
    }

    fn ta_open(&self) -> bool {
        self.ta_state == 2 && self.instr_count <= self.ta_open_until
    }

    fn protected_write(&mut self, what: &str) -> bool {
        if self.ta_open() {
            // The manual wants the protected write right after TA = 0x55; anything later (or across an ISR)
            // uses the wider window this model allows.
            if self.instr_count + TA_WINDOW > self.ta_open_until + 1 {
                self.assume("ta-window-wide");
            }
            self.ta_state = 0;
            true
        } else {
            self.note(format!("write to TA-protected {what} without the 0xAA/0x55 sequence; ignored"));
            false
        }
    }

    // ------------------------------------------------------------ flash

    fn mctrl(&mut self, v: u8) {
        let addr = (self.s(MADRH) as u16) << 8 | self.s(MADRL) as u16;
        let unlocked = self.s(MLOCK) == 0xAA;
        let mut status = v & !0x01; // done immediately: busy bit 0 reads 0
        match v & 0x0F {
            0x01 => {
                *self.s_mut(MDATA) = self.cpu_code[addr as usize];
            }
            0x09 | 0x0D if !unlocked => {
                self.note("MCTRL program/erase with MLOCK != 0xAA".into());
                status |= 0x20;
            }
            0x09 if addr >= self.boot_base => {
                self.note(format!("flash program into the boot area at {addr:#06X}; blocked"));
                status |= 0x20;
            }
            0x09 => {
                let d = self.s(MDATA);
                self.cpu_code[addr as usize] &= d;
                if self.flash_log.len() < 100_000 {
                    self.flash_log.push(format!("P {addr:#06X}={d:#04X}"));
                }
            }
            0x0D => {
                let base = (addr & !0x1FF) as usize;
                if base as u16 >= self.boot_base {
                    self.note(format!("flash erase in the boot area at {base:#06X}; blocked"));
                    status |= 0x20;
                } else {
                    self.cpu_code[base..base + 0x200].fill(0xFF);
                    self.flash_log.push(format!("E {base:#06X}"));
                }
            }
            0x00 => {} // idle (boot 0x04C7 parks MCTRL = 0)
            _ => self.note(format!("MCTRL write {v:#04X}: unmodelled command")),
        }
        *self.s_mut(MCTRL) = status;
    }

    fn pending(&self) -> Option<(u16, u8)> {
        let ie = self.s(IE);
        if ie & 0x80 == 0 {
            return None;
        }
        let ip = self.s(IP);
        let eip2 = self.s(EIP2);
        let mut best: Option<(u16, u8)> = None;
        let mut consider = |vec: u16, prio: bool| {
            let p = prio as u8;
            match best {
                Some((_, bp)) if bp >= p => {}
                _ => best = Some((vec, p)),
            }
        };
        // Natural order (UM §6.1) breaks ties: earlier vectors first.
        if ie & 0x02 != 0 && self.s(TCON) & 0x20 != 0 {
            consider(0x000B, ip & 0x02 != 0);
        }
        if ie & 0x08 != 0 && self.s(TCON) & 0x80 != 0 {
            consider(0x001B, ip & 0x08 != 0);
        }
        if ie & 0x10 != 0 && self.s(SCON0) & 0x03 != 0 {
            consider(0x0023, ip & 0x10 != 0);
        }
        if ie & 0x40 != 0 && self.s(SCON1) & 0x03 != 0 {
            consider(0x0033, ip & 0x40 != 0);
        }
        if self.s(EIE2) & 0x10 != 0 && self.s(EIF2) & 0x10 != 0 {
            consider(0x009B, eip2 & 0x10 != 0);
        }
        best
    }
}

impl Bus for Board {
    fn code(&self, a: u16) -> u8 {
        if self.boot_mode {
            if let Some(img) = &self.boot_image {
                if self.boot_map == BootMap::Remap && (a as usize) < img.len() {
                    return img[a as usize];
                }
            }
        }
        self.cpu_code[a as usize]
    }

    fn sfr_read(&mut self, a: u8, latch: bool) -> u8 {
        if self.s(SFRS) == 1 && banked(a) {
            if (0xE9..=0xEF).contains(&a) {
                let (v, note) = self.mdu.read((a - 0xE9) as usize, self.tsys);
                if let Some(n) = note {
                    self.note(n);
                }
                return v;
            }
            let name = bank1_name(a).unwrap_or("reserved");
            self.note(format!("read of BANK1 SFR {a:#04X} ({name}, SFRS = 1): not modelled"));
            return self.sfr_page1[(a - 0xD0) as usize];
        }
        if let Some(p) = PORT_SFR.iter().position(|&x| x == a) {
            if latch {
                return self.latch[p];
            }
            self.update_pins();
            // Output pins read back their latch; inputs read the line.
            // Pin-use report: only bit instructions (JB/JNB/JBC, MOV C,bit, ANL/ORL C,[/]bit) say
            // which pin is read; byte reads are ignored.
            // Count a whole-port read as one keypad sample when it includes an
            // input on the matrix. Firmware may mask the byte after reading it.
            let mut inputs = !self.tris[p];
            let op = self.code(self.pc);
            if matches!(op, 0x10 | 0x20 | 0x30 | 0xA2 | 0x82 | 0x72 | 0xB0 | 0xA0) {
                let bit = self.code(self.pc.wrapping_add(1));
                if bit & 0xF8 == a {
                    if self.cfg.name == "td-h3" && p == 3 && bit & 7 == 6 && self.tris[p] & 0x40 == 0 {
                        self.assume(if self.fm_sda_low { "fm-sda-low" } else { "fm-sda-readback" });
                        if let Some(trace) = &self.i2c1.dev.diagnostic {
                            trace.event(self.tsys, "gpio_sample", || serde_json::json!({
                                "port":3,"bit":6,"high":self.pins_in[p] & 0x40 != 0,"pc":self.pc
                            }));
                        }
                    }
                    inputs &= 1 << (bit & 7);
                    self.pin_use.sampled[p] |= inputs;
                }
            }
            if self.cfg.key_rc.is_some() && inputs & self.key_mask[p] != 0 {
                self.key_samples += 1;
            }
            return (self.latch[p] & self.tris[p]) | (self.pins_in[p] & !self.tris[p]);
        }
        if let Some(p) = TRIS_SFR.iter().position(|&x| x == a) {
            return self.tris[p];
        }
        match a {
            SBUF0 => return self.uart0.sbuf_in,
            SBUF1 => return self.uart1.sbuf_in,
            SPSR => return self.spi_status(),
            SPDR => self.spi_access(),
            _ => {}
        }
        if !KNOWN_SFR.contains(&a) {
            self.unknown_sfr.entry(a).or_default().0 += 1;
        }
        self.s(a)
    }

    fn sfr_write(&mut self, a: u8, v: u8) {
        if self.trace_io {
            crate::diag!("[sfr] {a:#04X} <- {v:#04X}");
        }
        if self.s(SFRS) == 1 && banked(a) {
            if (0xE9..=0xEF).contains(&a) {
                if let Some(n) = self.mdu.write((a - 0xE9) as usize, v, self.tsys) {
                    self.note(n);
                }
                return;
            }
            let name = bank1_name(a).unwrap_or("reserved");
            self.note(format!("write of BANK1 SFR {a:#04X} ({name}) = {v:#04X} (SFRS = 1): not modelled"));
            self.sfr_page1[(a - 0xD0) as usize] = v;
            return;
        }
        if a == SFRS && v > 1 {
            self.note(format!("SFRS <- {v:#04X}: the manual (§2.5) says values other than 0/1 are 'No Access'"));
        }
        if let Some(p) = PORT_SFR.iter().position(|&x| x == a) {
            let u = &mut self.pin_use;
            let out = self.tris[p];
            u.toggled[p] |= out & u.seen_out[p] & (u.last_out[p] ^ v);
            u.seen_out[p] |= out;
            u.last_out[p] = v;
            self.latch[p] = v;
            self.update_pins();
            return;
        }
        if let Some(p) = TRIS_SFR.iter().position(|&x| x == a) {
            let u = &mut self.pin_use;
            u.toggled[p] |= u.seen_tris[p] & (self.tris[p] ^ v);
            u.seen_tris[p] = 0xFF;
            self.tris[p] = v;
            self.update_pins();
            return;
        }
        match a {
            TA => {
                self.ta_state = match (self.ta_state, v) {
                    (_, 0xAA) => 1,
                    (1, 0x55) => {
                        // UM §1.10 says the protected write must be the very next instruction,
                        // but the vendor bootloader puts CLR A in between (boot 0x047C–0x0483).
                        // Default: allow 3 instructions [inferred]; docs/accuracy.md.
                        self.ta_open_until = self.instr_count + TA_WINDOW;
                        2
                    }
                    _ => 0,
                };
                *self.s_mut(TA) = v;
                return;
            }
            WDCON => {
                // [S17] §3.1: PORF (bit 6) is cleared by writing 0 without the TA sequence.
                if !self.ta_open()
                    && v & 0x40 == 0 && self.s(WDCON) & 0x40 != 0 && v & 0xBF == self.s(WDCON) & 0xBF {
                        *self.s_mut(WDCON) &= !0x40;
                        return;
                    }
                if !self.protected_write("WDCON") {
                    return;
                }
                // SWRST still reads 1 after a software reset. Writing that 1 back, as a watchdog clear with `ORL WDCON,#1` does,
                // can't restart the chip again, or the bootloader's reset would make stock restart for ever [inferred].
                let was = self.s(WDCON) & 0x80;
                if v & 0x80 != 0 && was == 0 {
                    self.reset_request = Some(SOFTWARE_RESET);
                }
                if v & 0x01 != 0 {
                    self.wdt_count = 0;
                }
                // Flag bits are write-0-to-clear; keep it simple: store control bits.
                // Flag bits 6..2 are cleared by writing 0 [inferred from UM §4]; but a write
                // with the bit set leaves it alone.
                let keep = self.s(WDCON) & 0x7C & v;
                *self.s_mut(WDCON) = keep | (v & 0x02) | (v & was);
                return;
            }
            CLKDIV => {
                if !self.protected_write("CLKDIV") {
                    return;
                }
                if v != 0 {
                    self.note(format!("CLKDIV set to {v:#04X}: clock divider not modelled"));
                }
            }
            ADCON0 => {
                let dead = { let t = self.secs(); self.adc_dead.iter().any(|&(a, b)| t >= a && t < b) };
                if !dead && v & 0x02 != 0 && self.s(ADCON1) & 0x80 != 0 {
                    self.adc_starting = Some(self.adc_clocks());
                }
            }
            SBUF0 | SBUF1 => {
                let u1 = a == SBUF1;
                let t = self.tsys + self.baud_tsys(u1);
                let u = if u1 { &mut self.uart1 } else { &mut self.uart0 };
                u.tx.push(v);
                u.tx_busy_until = t;
                if u.echo {
                    crate::diag!("[{}] tx {:#04X}", u.log_name, v);
                }
                return;
            }
            SPSR => return self.spi_set_status(v),
            SPDR => return self.spi_write(v),
            MCTRL => {
                self.mctrl(v);
                return;
            }
            _ => {}
        }
        if !KNOWN_SFR.contains(&a) {
            self.unknown_sfr.entry(a).or_default().1 += 1;
        }
        *self.s_mut(a) = v;
    }

    fn xread(&mut self, a: u16) -> u8 {
        if (a as usize) < XRAM_SIZE {
            return self.xram[a as usize];
        }
        if (0xF000..0xF800).contains(&a) {
            if !xsfr_known(a) {
                self.unknown_xsfr.entry(a).or_default().0 += 1;
            }
            return self.xs(a);
        }
        if (EMU_MARKER_ADDR..EMU_MARKER_ADDR + 4).contains(&a) {
            return EMU_MARKER[(a - EMU_MARKER_ADDR) as usize];
        }
        *self.xram_oob.entry(a).or_default() += 1;
        0xFF
    }

    fn xwrite(&mut self, a: u16, v: u8) {
        if (a as usize) < XRAM_SIZE {
            self.xram[a as usize] = v;
            return;
        }
        if (0xF000..0xF800).contains(&a) {
            if self.trace_io {
                crate::diag!("[xsfr] {a:#06X} <- {v:#04X}");
            }
            if a == XS_BOOTCON {
                // The bootloader writes BOOTCON before its TA sequence (boot 0x048B, 0x0495),
                // so it's treated as unprotected; the mode takes effect at the next reset.
                match v {
                    0xAA => self.boot_next = Some(false),
                    0x55 => self.boot_next = Some(true),
                    _ => self.note(format!("BOOTCON <- {v:#04X}")),
                }
            }
            if !xsfr_known(a) {
                let e = self.unknown_xsfr.entry(a).or_default();
                e.1 += 1;
                e.2 = v;
            }
            self.xsfr[(a - 0xF000) as usize] = v;
            // Pin functions, and the APC duty (F142/F143): the TX timeline must see every duty write, not just the
            // next pin change.
            if (0xF000..0xF060).contains(&a) || a == 0xF142 || a == 0xF143 {
                self.update_pins();
            }
            return;
        }
        if (EMU_MARKER_ADDR..EMU_MARKER_ADDR + 4).contains(&a) {
            return; // read-only marker
        }
        *self.xram_oob.entry(a).or_default() += 1;
    }

    fn pending_irq(&mut self) -> Option<(u16, u8)> {
        self.pending()
    }

    fn movx_ri_page(&mut self, dph: u8) -> u8 {
        let p2 = self.latch[2];
        self.movx_ri_count += 1;
        if dph != 0 || p2 != 0 {
            self.movx_ri_differ += 1;
        }
        match self.movx_ri {
            RiPage::Zero => 0,
            RiPage::Dph => dph,
            RiPage::P2 => p2,
        }
    }

    fn irq_taken(&mut self, vector: u16) {
        match vector {
            0x000B => *self.s_mut(TCON) &= !0x20,
            0x001B => *self.s_mut(TCON) &= !0x80,
            _ => {}
        }
    }
}

/// XSFRs already identified, so not reported as unknown.
fn xsfr_known(a: u16) -> bool {
    matches!(a,
        0xF000..=0xF05F // PxxCFG pin functions
        | 0xF120..=0xF16F // PWM block
        | 0xF5C0..=0xF5C6 // BRT, BRT1
        | 0xF691 | 0xF692)
}

/// The whole machine: CPU plus board.
pub struct Machine {
    pub cpu: Cpu,
    pub board: Board,
    pub resets: Vec<(f64, &'static str)>,
    /// Scenario `stall T`: the CPU spins in place (`SJMP $`, interrupts off) while timers and the WDT run on. Any reset
    /// clears it, as a real hang ends at the WDT reset.
    pub stalled: bool,
    /// Scenario `delay T MS`: until this time (s), code outside interrupts doesn't progress, but pending interrupts are
    /// still taken and their handlers run; RETI lands on the held PC. Models a long blocking call. While EA = 0 the code
    /// runs on until it sets EA again. Any reset clears it.
    pub delay_until: Option<f64>,
}

/// Clocks of the `SJMP $` that a stalled or delayed CPU is taken to run.
const SPIN: u32 = clocks(0x80).0;

impl Machine {
    pub fn new(mut board: Board) -> Self {
        // A new board can start at a nonzero scenario time. A CPU-only reset leaves the
        // peripheral state intact and must propagate any actual pin edges.
        if board.fm_sda_low && board.cfg.name == "td-h3" {
            board.i2c1.set_initial_sda(false);
            board.i2c2.set_initial_sda(false);
        }
        let mut m = Machine { cpu: Cpu::new(), board, resets: Vec::new(), stalled: false, delay_until: None };
        m.power_on();
        m
    }

    pub fn power_on(&mut self) {
        self.board.boot_mode = self.board.boot_image.is_some();
        self.cpu.reset();
        self.board.reset_regs();
        // PORF (WDCON.6) is set by a power-on reset and survives the others (UM §4).
        self.board.sfr[(0x97 - 0x80) as usize] |= 0x40;
        if self.board.boot_mode && self.board.boot_map == BootMap::Linear {
            self.cpu.pc = self.board.boot_base;
        }
    }

    fn do_reset(&mut self, why: &'static str) {
        self.resets.push((self.board.secs(), why));
        crate::diag!("[reset] t={:.3}s {} (pc was {:#06X})", self.board.secs(), why, self.cpu.pc);
        let boot = self.board.boot_next.take().unwrap_or(self.board.boot_mode);
        // PORF and WDTRF stay until firmware clears them. SWRST reads 1 after a software reset, and WDTIF is gone after one
        // by the watchdog: a TD-H3 had WDCON = 80 and 04.
        let flags = self.board.sfr[(0x97 - 0x80) as usize] & 0x44 | if why == SOFTWARE_RESET { 0x80 } else { 0 };
        self.cpu.reset();
        self.board.reset_regs();
        self.board.sfr[(0x97 - 0x80) as usize] = flags;
        self.board.boot_mode = boot;
        if boot && self.board.boot_map == BootMap::Linear {
            self.cpu.pc = self.board.boot_base;
        }
    }

    pub fn step(&mut self) -> u32 {
        if self.stalled {
            // Like SJMP $: the board (timers, WDT) advances, the CPU doesn't.
            self.board.tick(SPIN);
            if let Some(why) = self.board.reset_request.take() {
                self.stalled = false;
                self.do_reset(why);
            }
            return SPIN;
        }
        if let Some(end) = self.delay_until {
            if self.board.secs() >= end {
                self.delay_until = None;
            } else if self.cpu.isr_depth() == 0 && self.board.s(IE) & 0x80 != 0 {
                // With EA = 0 the main code runs on to the end of its critical section (a real blocking call never
                // starts inside one), and the hold takes effect there.
                self.board.instr_count = self.cpu.instructions;
                let c0 = self.cpu.clocks;
                let c = if self.cpu.check_irq(&mut self.board) {
                    self.board.ta_irq(true);
                    (self.cpu.clocks - c0) as u32
                } else {
                    SPIN
                };
                self.board.tick(c);
                if let Some(why) = self.board.reset_request.take() {
                    self.delay_until = None;
                    self.do_reset(why);
                }
                return c;
            }
        }
        self.board.instr_count = self.cpu.instructions;
        self.board.pc = self.cpu.pc;
        if self.board.eeprom.dev.trace {
            // Walk return addresses off the stack top: each frame is PCL at sp-1, PCH at sp.
            let c = &self.cpu;
            let mut sp = c.sp;
            for slot in self.board.call_stack.iter_mut() {
                let ret = (c.iram[sp as usize] as u16) << 8 | c.iram[sp.wrapping_sub(1) as usize] as u16;
                *slot = if sp >= 0x08 { ret.wrapping_sub(3) } else { 0 };
                sp = sp.wrapping_sub(2);
            }
        }
        let depth = self.cpu.isr_depth();
        let c = self.cpu.step(&mut self.board);
        let d2 = self.cpu.isr_depth();
        if d2 != depth {
            self.board.instr_count = self.cpu.instructions;
            self.board.ta_irq(d2 > depth);
        }
        self.board.tick(c);
        if let Some(why) = self.board.reset_request.take() {
            self.do_reset(why);
        }
        c
    }

    /// Run until simulated time reaches `t` seconds, or the CPU faults.
    pub fn run_until(&mut self, t: f64) -> Result<(), String> {
        let end = (t * FSYS as f64) as u64;
        while self.board.tsys < end {
            self.step();
            if let Some(f) = self.cpu.fault.take() {
                return Err(f);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cpu::Bus;

    /// Bytes offered faster than RI clears (here it never does): with `overrun` all but the first are
    /// lost and counted; without it they wait and none is lost.
    #[test]
    fn uart0_overrun_is_opt_in() {
        for (on, lost, left) in [(true, 4, 0), (false, 0, 4)] {
            let mut b = Board::new(&[0u8; 64], Vec::new(), vec![0xFF; 8192]);
            b.uart0.overrun = on;
            b.uart0.rx.extend([1, 2, 3, 4, 5]);
            b.sfr[(SCON0 - 0x80) as usize] = 0x10; // REN
            for _ in 0..5 {
                b.uarts();
                b.tsys += 1 << 24;
            }
            assert_eq!((b.uart0.lost, b.uart0.rx.len()), (lost, left));
            assert_eq!(b.uart0.sbuf_in, 1);
        }
    }

    /// One BK4819 read: each bit is sampled `bit` clocks after SCK falls, the first of the second byte `byte` clocks.
    fn bk_read(b: &mut Board, reg: u8, bit: u64, byte: u64) -> u16 {
        let (sdio, scn, sck_bit) = (4u8, 8u8, 16u8);
        b.tris[5] = sdio | scn | sck_bit;
        b.latch[5] = 0;
        b.update_pins();
        for i in (0..8).rev() {
            let d = if (reg | 0x80) >> i & 1 != 0 { sdio } else { 0 };
            for sck in [0, sck_bit] {
                b.latch[5] = d | sck;
                b.tsys += 10;
                b.update_pins();
            }
        }
        b.latch[5] = 0;
        b.update_pins();
        b.tris[5] = scn | sck_bit;
        b.update_pins(); // the chip has the line
        b.tsys += 100;
        let mut v = 0u16;
        for i in 0..16 {
            b.latch[5] = sck_bit;
            b.update_pins();
            v = v << 1 | (b.sfr_read(P5, false) & sdio != 0) as u16;
            b.latch[5] = 0;
            b.tsys += 4;
            b.update_pins(); // SCK falls
            b.tsys += if i == 7 { byte } else { bit };
        }
        b.latch[5] = scn;
        b.tris[5] = sdio | scn | sck_bit;
        b.update_pins();
        v
    }

    /// What a TD-H3 read back with 20 clocks a bit and 41 before the second byte, and what was right. With 31 clocks a bit
    /// it made no mistake in 999 readings of three values, 5A55 among them.
    #[test]
    fn slow_data_line_gives_the_radios_wrong_readings() {
        const RADIO: [(u16, u16); 7] = [(0xCD88, 0xC480), (0x00DB, 0x00C9), (0x7F60, 0x3F20), (0x00F7, 0x00F3), (0x0818, 0x0008), (0x00F8, 0x00F8), (0x5A55, 0x0800)];
        let mut b = Board::new(&[0u8; 64], Vec::new(), vec![0xFF; 8192]);
        for (sent, read) in RADIO {
            b.bk.regs[0x38] = sent;
            b.rf_sdio_rise_s = RF_SDIO_RISE;
            assert_eq!(bk_read(&mut b, 0x38, 20, 41), read, "{sent:04X}");
            assert_eq!(bk_read(&mut b, 0x38, 31, 52), sent, "slow enough");
            b.rf_sdio_rise_s = 0.0;
            assert_eq!(bk_read(&mut b, 0x38, 20, 41), sent, "perfect line");
        }
    }

    #[test]
    fn emu_marker_reads_h3em_and_ignores_writes() {
        let mut b = Board::new(&[0x80, 0xFE], Vec::new(), vec![0xFF; 8192]);
        let got: Vec<u8> = (0..4).map(|i| b.xread(EMU_MARKER_ADDR + i)).collect();
        assert_eq!(got, b"H3EM");
        b.xwrite(EMU_MARKER_ADDR, 0);
        assert_eq!(b.xread(EMU_MARKER_ADDR), b'H');
        assert!(b.xram_oob.is_empty());
    }
    fn key_board() -> Board {
        let mut b = Board::new(&[0x80, 0xFE], Vec::new(), vec![0xFF; 8192]);
        b.sfr_write(P0, 0);
        b.sfr_write(P2, 0);
        b.sfr_write(P0TRIS, 0x0F);
        b.sfr_write(P2TRIS, 0xC0);
        b.sfr_write(P0TRIS, 0);
        b.sfr_write(P2TRIS, 0);
        b
    }

    fn switch(b: &mut Board, name: &str, down: bool) {
        let pos = key(name).unwrap();
        if down {
            b.keys.insert(pos);
        } else {
            b.keys.remove(&pos);
        }
        b.update_pins();
    }

    #[test]
    fn keypad_reads_include_whole_ports_but_exclude_latches_and_other_bits() {
        let mut b = Board::new(&[0x20, 0xA2, 0], Vec::new(), Vec::new()); // JB P2.2, +0
        b.sfr_read(P2, false);
        b.sfr_read(P2, true);
        assert_eq!(b.key_samples, 0);
        b.pc = 2;
        b.sfr_read(P2, false);
        assert!(b.assumptions_relied().iter().any(|&(k, _, n)| k == "keypad-input-threshold" && n == 1));
    }

    /// States observed with all six rows released on one TD-H3. The digits share P0.1.
    #[test]
    fn keypad_released_rows_and_chords() {
        for (digit, col) in [("1", 0x20), ("2", 0x10), ("3", 0x08)] {
            let mut b = key_board();
            assert_eq!(b.sfr_read(P0, false) & 0x0F, 0);
            assert_eq!(b.sfr_read(P2, false) & 0xF8, 0x38);
            switch(&mut b, digit, true);
            b.tsys += 480_000; // 10 ms between samples in the probe
            assert_eq!(b.sfr_read(P0, false) & 0x0F, 2);
            switch(&mut b, "light", true);
            assert_eq!(b.sfr_read(P0, false) & 0x0F, if digit == "1" { 0 } else { 2 });
            switch(&mut b, "1", true);
            assert_eq!(b.sfr_read(P0, false) & 0x0F, 0);
            assert_eq!(b.sfr_read(P2, false) & 0xF8, 0x18 & !col);
        }
    }

    #[test]
    fn keypad_side_switches_and_ghosts() {
        for (ptt, other, digit, col) in [("ptta", "pttb", "3", 8), ("pttb", "ptta", "2", 16)] {
            let mut b = key_board();
            switch(&mut b, ptt, true);
            assert_eq!(b.sfr_read(P2, false) & 0x38, 0x38 ^ col);
            switch(&mut b, other, true);
            assert_eq!(b.sfr_read(P2, false) & 0x38, 0x20);
            switch(&mut b, ptt, false);
            b.tsys += 480_000;
            assert_eq!(b.sfr_read(P2, false) & 0x38, 0x20 | col);

            // Inference from the wiring. With both digits down the light key alone
            // can keep the PTT's column low after the actual switch is released.
            let mut b = key_board();
            for name in [ptt, "light", "1", digit] {
                switch(&mut b, name, true);
            }
            switch(&mut b, ptt, false);
            b.tsys += 480_000;
            assert_eq!(b.sfr_read(P2, false) & 0x38, 0x18 ^ col);
            switch(&mut b, digit, false);
            b.tsys += 48 * 18;
            assert_eq!(b.sfr_read(P2, false) & 0x38, 0x18);
        }
    }

    #[test]
    fn keypad_charge_follows_switches_between_reads() {
        let mut b = key_board();
        // Two discharged 1 nF rows join one charged 1.1 nF column. Start
        // at 1.1 / 3.1 of supply and cross half at 31 * ln(4/3.1) = 7.90 us.
        switch(&mut b, "2", true);
        switch(&mut b, "5", true);
        b.tsys += 48 * 7;
        assert_eq!(b.sfr_read(P2, false) & 0x10, 0);
        b.tsys += 48;
        assert_eq!(b.sfr_read(P2, false) & 0x10, 0x10);

        // The row is grounded briefly, then released. Neither edge is read.
        b.sfr_write(P0TRIS, 2);
        b.tsys += 480;
        b.sfr_write(P0TRIS, 0);
        b.tsys += 48 * 10;
        switch(&mut b, "5", false); // 10 us at 31 us, then only the 21 us load
        b.tsys += 48 * 7;
        assert_eq!(b.sfr_read(P2, false) & 0x10, 0);
        b.tsys += 48;
        assert_eq!(b.sfr_read(P2, false) & 0x10, 0x10);
        assert_eq!(b.sfr_read(P0, false) & 3, 2); // the detached row stayed below half
    }

    #[test]
    fn keypad_pullup_starts_at_the_register_write() {
        let mut b = key_board();
        b.tsys += 480_000;
        b.xwrite(0xF00A, 2); // P0UP, 32 kΩ into 1 nF
        b.xwrite(0xF02A, 0x80); // P2UP
        b.tsys += 48 * 18;
        assert_eq!(b.sfr_read(P0, false) & 0x0F, 0); // probe sample
        assert_eq!(b.sfr_read(P2, false) & 0xC0, 0);
        b.xwrite(0xF02A, 0);
        b.tsys += 48 * 6;
        assert_eq!(b.sfr_read(P0, false) & 0x0F, 2); // predicted crossing at 22.18 us
        assert_eq!(b.sfr_read(P2, false) & 0xC0, 0);
    }

    #[test]
    fn keypad_threshold_compares_the_two_scan_delays() {
        for (threshold, keys, high_at_18_us) in [
            (0.5, &["2"][..], true),
            (0.7, &["2"][..], false),
            (0.7, &["up", "down", "2", "5", "8", "0"][..], false),
        ] {
            let mut b = key_board();
            b.set_key_high(threshold).unwrap();
            for k in keys {
                switch(&mut b, k, true);
            }
            b.sfr_write(P0TRIS, 0x0F);
            b.sfr_write(P2TRIS, 0xC0);
            b.sfr_write(P0TRIS, 0);
            b.sfr_write(P2TRIS, 0);
            b.tsys += 48 * 18;
            assert_eq!(b.sfr_read(P2, false) & 0x10 != 0, high_at_18_us);
            b.tsys += 48 * 96;
            assert_eq!(b.sfr_read(P2, false) & 0x10, 0x10);
            switch(&mut b, "pttb", true);
            b.tsys += 48 * 114;
            assert_eq!(b.sfr_read(P2, false) & 0x10, 0); // held beyond either delay
        }
    }

    #[test]
    fn keypad_threshold_rejects_invalid_values_and_boards_without_capacitors() {
        let mut b = key_board();
        for x in [0.0, 1.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(b.set_key_high(x).is_err());
        }
        let mut h8 = Board::with_config(&[0], Vec::new(), Vec::new(), &crate::boards::TD_H8B);
        assert!(h8.set_key_high(0.7).is_err());
    }

    /// Times to half the supply are 0.693 R C, with 1 nF for each line joined to the column and 100 pF at the pin. One key
    /// has to recover within 18 us, as on a radio.
    #[test]
    fn a_column_takes_time_to_recover() {
        let (p0, p2) = (0x80, 0xA0);
        let at = |b: &mut Board, us: f64| {
            b.tsys = 1_000_000 + (us * 48.0) as u64;
            b.sfr_read(p2, false) & 0x38
        };
        // Keys 2; 2 and 5; and all six keys of P2.4's column.
        for (rows, us) in [(vec![1], 14.6), (vec![1, 0], 21.5), (vec![0, 1, 2, 3, 4, 5], 49.2)] {
            let mut b = Board::new(&[0x80, 0xFE], Vec::new(), vec![0xFF; 8192]);
            for r in &rows {
                b.keys.insert((*r, 1));
            }
            b.latch[0] &= 0xF0;
            b.latch[2] &= 0x3F;
            b.tris[0] |= 0x0F; // all rows low
            b.tris[2] |= 0xC0;
            b.tsys = 990_000;
            b.update_pins();
            assert_eq!(b.sfr_read(p2, false) & 0x38, 0x28);
            b.tsys = 1_000_000; // held low for 208 us, with no look in between
            b.sfr_write(0x9A, 0xF0); // let go
            b.sfr_write(0xA2, 0x06);
            assert_eq!(at(&mut b, us - 0.5), 0x28, "{rows:?}");
            assert_eq!(at(&mut b, us + 0.5), 0x38, "{rows:?}");
            // The rows the keys join to the column rise with it. The others stay low.
            let want = rows.iter().map(|&r| b.cfg.rows[r]).filter(|r| r.0 == 0).fold(0, |m, r| m | 1 << r.1);
            assert_eq!(b.sfr_read(p0, false) & 0x0F, want);
        }
    }

    /// TD-H3 firmware that rests with P2.7 low and the other rows high: 1 and 7 together short them.
    #[test]
    fn rows_that_fight_are_noted() {
        for (second, fights) in [("4", false), ("7", true)] {
            let mut b = Board::new(&[0x80, 0xFE], Vec::new(), vec![0xFF; 8192]);
            (b.latch[0], b.latch[2]) = (0x0F, 0x40);
            (b.tris[0], b.tris[2]) = (0xFF, 0xC6);
            b.keys.extend([key("1").unwrap(), key(second).unwrap()]);
            b.update_pins();
            assert_eq!(b.notes.iter().any(|n| n.contains("held low")), fights);
        }
    }

    #[test]
    fn a_reset_ends_a_byte_and_a_timer_count_under_way() {
        let mut m = Machine::new(Board::new(&[0x80, 0xFE], Vec::new(), Vec::new()));
        m.board.sfr_write(SPCR, 0x54);
        m.board.sfr_write(TCON, 0x10); // timer 0 runs from Fsys/12
        m.board.sfr_write(SPDR, 0xAA);
        m.board.tick(5);
        let part = m.board.t_pre[0];
        assert!(part > 0, "part of a count");
        assert_eq!(m.board.sfr_read(SPSR, false) & 0x80, 0, "sending");
        m.do_reset("test");
        assert_eq!(m.board.sfr_read(SPSR, false), 0, "reset creates no completion flag");
        m.board.sfr_write(TCON, 0x10);
        // The first count comes 12 clocks after the reset, not sooner.
        let end = m.board.tsys + 12;
        while m.board.tsys + 2 < end {
            m.board.tick(1);
            assert_eq!(m.board.sfr_read(TL0, false), 0, "at {} clocks to go", end - m.board.tsys);
        }
        m.board.tick(2);
        assert_eq!(m.board.sfr_read(TL0, false), 1);
        m.board.tick(40);
        assert_eq!(m.board.sfr_read(SPSR, false), 0, "the aborted byte stays aborted");
    }

    /// The case that was tried on a radio is the read through R0 with page 0.
    #[test]
    fn movx_ri_page_of_a_read() {
        for op in [0xE2, 0xE3] {
            // MOV P2,#01; MOV DPTR,#0x0200; MOV R0,#0x34; MOV R1,#0x34; MOVX A,@R0 or @R1; SJMP $
            let prog = [0x75, 0xA0, 0x01, 0x90, 0x02, 0x00, 0x78, 0x34, 0x79, 0x34, op, 0x80, 0xFE];
            for (page, want) in [(RiPage::Zero, 0xA0), (RiPage::P2, 0xA1), (RiPage::Dph, 0xA2)] {
                let mut b = Board::new(&prog, Vec::new(), Vec::new());
                b.movx_ri = page;
                (b.xram[0x0034], b.xram[0x0134], b.xram[0x0234]) = (0xA0, 0xA1, 0xA2);
                let mut m = Machine::new(b);
                for _ in 0..5 {
                    m.step();
                }
                assert_eq!(m.cpu.acc, want, "{page:?} {op:#04X}");
                assert_eq!((m.board.movx_ri_count, m.board.movx_ri_differ), (1, 1));
            }
        }
    }

    /// Which page a write goes to is inferred from the reads.
    #[test]
    fn movx_ri_page_of_a_write() {
        // MOV P2,#01; MOV DPTR,#0x0200; MOV R0,#0x34; MOV A,#0xAB; MOVX @R0,A; SJMP $
        let prog = [0x75, 0xA0, 0x01, 0x90, 0x02, 0x00, 0x78, 0x34, 0x74, 0xAB, 0xF2, 0x80, 0xFE];
        for (page, want) in [(RiPage::Zero, 0x0034), (RiPage::Dph, 0x0234), (RiPage::P2, 0x0134)] {
            let mut b = Board::new(&prog, Vec::new(), Vec::new());
            b.movx_ri = page;
            let mut m = Machine::new(b);
            for _ in 0..6 {
                m.step();
            }
            for a in [0x0034, 0x0134, 0x0234] {
                assert_eq!(m.board.xram[a], if a == want { 0xAB } else { 0 }, "{page:?} {a:#06X}");
            }
            assert_eq!((m.board.movx_ri_count, m.board.movx_ri_differ), (1, 1));
        }
    }

    /// [S17] §2.5: all 35 banked addresses switch with SFRS; ADC/I²C/TL3 addresses are "--" in BANK1.
    #[test]
    fn sfrs_banks_match_reference_manual() {
        let banked_count = (0x80u8..=0xFF).filter(|&a| banked(a)).count();
        assert_eq!(banked_count, 35);
        let mut b = Board::new(&[0u8; 16], Vec::new(), Vec::new());
        b.sfr_write(ADCON1, 0x88);
        b.sfr_write(SFRS, 1);
        assert_eq!(b.sfr_read(ADCON1, false), 0, "0xDE is reserved in BANK1, not ADCON1");
        b.sfr_write(SFRS, 0);
        assert_eq!(b.sfr_read(ADCON1, false), 0x88);
        assert!(b.notes.iter().any(|n| n.contains("reserved")));
        b.sfr_write(SFRS, 2);
        assert!(b.notes.iter().any(|n| n.contains("No Access")));
    }

    /// [S17] §3.1/§3.4: overflow sets WDTIF; only WDTRE resets (and sets WDTRF).
    #[test]
    fn delay_inside_ea_off_runs_on_then_holds_with_timer0() {
        // 0000: NOP; NOP; SETB EA; 0004: NOP; SJMP $ ... 000B: RETI (Timer0).
        let mut prog = vec![0x00, 0x00, 0xD2, 0xAF, 0x00, 0x80, 0xFE, 0, 0, 0, 0, 0x32];
        prog.resize(16, 0);
        let mut b = Board::new(&prog, Vec::new(), Vec::new());
        b.sfr[(TMOD - 0x80) as usize] = 0x02; // T0 mode 2, reload 0
        b.sfr[(IE - 0x80) as usize] = 0x02; // ET0, EA off
        b.sfr[(TCON - 0x80) as usize] = 0x10; // TR0
        let mut m = Machine { cpu: Cpu::new(), board: b, resets: Vec::new(), stalled: false, delay_until: Some(0.01) };
        let mut isrs = 0;
        while m.board.secs() < 0.01 {
            m.step();
            if m.cpu.pc == 0x000B {
                isrs += 1;
            }
            if m.cpu.isr_depth() == 0 && m.board.secs() > 0.0001 {
                assert_eq!(m.cpu.pc, 0x0004, "held right after SETB EA, never reaching the NOP/SJMP");
            }
        }
        assert!(isrs > 10, "Timer0 kept running during the hold: {isrs}");
    }

    #[test]
    fn timer1_mode1_overflow_vectors_to_1b() {
        let mut b = Board::new(&[0u8; 16], Vec::new(), Vec::new());
        b.sfr[(TMOD - 0x80) as usize] = 0x10; // T1 mode 1, T0 mode 0
        b.sfr[(CKCON - 0x80) as usize] = 0x10; // T1M: Tsys/4
        b.sfr[(TH1 - 0x80) as usize] = 0xFF;
        b.sfr[(TL1 - 0x80) as usize] = 0xF0;
        b.sfr[(IE - 0x80) as usize] = 0x88; // EA, ET1
        b.sfr[(TCON - 0x80) as usize] = 0x40; // TR1
        b.tick(4);
        assert_eq!(b.s(TCON) & 0x80, 0, "no overflow yet");
        b.tick(1000);
        assert_eq!(b.s(TCON) & 0xA0, 0x80, "TF1 set, TF0 untouched");
        assert_eq!(b.pending(), Some((0x001B, 0)));
        b.sfr[(IP - 0x80) as usize] = 0x08;
        assert_eq!(b.pending(), Some((0x001B, 1)), "PT1");
        b.irq_taken(0x001B);
        assert_eq!(b.s(TCON) & 0x80, 0, "TF1 cleared on vectoring");
    }

    #[test]
    fn wdt_flags_per_reference_manual() {
        let mut b = Board::new(&[0u8; 16], Vec::new(), Vec::new());
        b.sfr[(CKCON - 0x80) as usize] = 0x07; // WTS = 0: 2^17 Tsys
        b.tick(1 << 17);
        assert_eq!(b.s(WDCON) & 0x0C, 0x08, "WDTIF set, WDTRF clear, no reset");
        assert!(b.reset_request.is_none());
        b.sfr[(WDCON - 0x80) as usize] |= 0x02; // WDTRE
        b.tick(1 << 17);
        assert_eq!(b.s(WDCON) & 0x0C, 0x0C);
        assert_eq!(b.reset_request, Some("watchdog"));
    }

    #[test]
    fn sfrs_page_select() {
        let mut b = Board::new(&[0u8; 16], Vec::new(), Vec::new());
        b.sfr_write(SFRS, 0);
        assert!(b.unknown_sfr.is_empty() && b.notes.is_empty(), "SFRS = 0 is known and quiet");
        b.sfr_write(SCON1, 0x50);
        b.sfr_write(SFRS, 1);
        b.sfr_write(0xEA, 0x34); // MD1
        assert_eq!(b.sfr_read(0xEA, false), 0x34);
        assert!(b.notes.is_empty(), "the multiply/divide unit is modelled");
        b.sfr_write(0xE4, 0x12); // SCON2 on page 1
        assert_eq!(b.sfr_read(0xE4, false), 0x12);
        assert_eq!(b.notes.len(), 2, "page-1 write and read are both noted");
        b.sfr_write(SFRS, 0);
        assert_eq!(b.sfr_read(SCON1, false) & 0xF0, 0x50, "page 0 SCON1 is untouched");
    }
}

/// Note text for a bus interval under a datasheet minimum, or within `chip::i2c::MARGIN` of it.
fn timing_note(bus: &str, name: &str, seen: f64, lim: f64, src: &str) -> String {
    if seen < lim {
        format!("{bus} {name} {:.2} µs < {:.2} µs minimum ({src}): faster than the part allows", seen * 1e6, lim * 1e6)
    } else {
        format!(
            "{bus} {name} {:.2} µs is within {}× of the {:.2} µs minimum ({src}); little margin for a radio that runs differently",
            seen * 1e6,
            MARGIN,
            lim * 1e6
        )
    }
}
