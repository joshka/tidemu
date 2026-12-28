// SPDX-License-Identifier: MIT OR Apache-2.0
//! Per-model board wiring: which MCU pins reach which off-chip device. `board.rs` reads every pin
//! through a `BoardConfig`; the MCU itself is the same CMS80F261x on all three boards
//! (docs/hardware.md). Pins come from schematics and board photos, corrected by what each radio's
//! own firmware does in emulation.

/// (port 0–5, bit 0–7).
pub type Pin = (usize, u8);

/// FM broadcast receiver on the bus at `i2c1`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fm {
    /// TD-H3; a stand-in device on bus 1.
    Rda5807,
    /// H8 rev B: [unknown] chip, LSB-first 3-wire driver; stand-in device.
    Unknown,
    /// H8 rev A / TID-700.
    Bk1080,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Rf {
    Bk4819,
    At1846s,
}

/// Backlight drive: a PWM channel (duty and period XSFR addresses, low byte) or an on/off GPIO.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Backlight {
    Pwm { duty: u16, period: u16 },
    Gpio(Pin),
}

pub struct BoardConfig {
    pub name: &'static str,
    /// Model shown in the UIs (device label, window title).
    pub model: &'static str,
    pub aliases: &'static [&'static str],
    /// Keypad lines the MCU drives (rows) and reads (columns). Physical key = (row index, or
    /// `rows.len()` for "wired to ground", column index).
    pub rows: &'static [Pin],
    pub cols: &'static [Pin],
    /// Do the rows read low while the MCU drives none of them? They do on a TD-H3 with nothing pressed, pull-ups on or off
    /// [measured on one radio]. Holding 1, 2 or 3 there makes its row read high, unless a side key holds that key's
    /// column down. This model still reads the row low. The other number keys weren't tried. With some rows driven, as in
    /// NicFW's scan, nobody has looked, so an undriven one still reads high then. Nobody has looked on an H8 at all.
    pub rows_idle_low: bool,
    /// Logical key (the TD-H3 matrix position used by key names, `ui::keys`) → physical position.
    pub key_map: fn((usize, usize)) -> Option<(usize, usize)>,
    pub lcd_dc: Pin,
    pub lcd_rst: Option<Pin>,
    pub font_cs: Pin,
    pub font_sclk: Pin,
    pub font_si: Pin,
    pub font_so: Pin,
    pub eeprom_scl: Pin,
    pub eeprom_sda: Pin,
    /// (SCL, SDA) of the RDA5807 FM bus and of the U4 voice-chip wire.
    pub i2c1: (Pin, Pin),
    pub i2c2: Option<(Pin, Pin)>,
    pub rf: Rf,
    pub rf_sdio: Pin,
    pub rf_scn: Pin,
    pub rf_sck: Pin,
    /// Jack PTT input (UART1 RXD as GPIO when P11CFG = 0).
    pub ptt: Pin,
    /// Outputs logged as pin events (scenario `expect-pin`, UI indicators).
    pub watched: &'static [(usize, u8, &'static str)],
    /// Nets that are known but have no device model (beeper, ADC, PWM outputs, …). The pin-use
    /// report treats these as expected.
    pub other: &'static [(Pin, &'static str)],
    /// Glass mapping (chip::lcd::Lcd::glass_mode): 0 = TD-H3, 1 = H8 panel (MADCTL 0x60).
    pub glass_mode: u8,
    /// ADC channel of the battery divider (ADCON1[3:0] | ADCON0.7 << 4). H3 8 (P3.4); H8 12 (P4.0)
    /// [found in emulation: 4829-250905 and 230923 select 0x0C and wait for raw ≥ 0xAF7 at boot].
    pub batt_adc: u8,
    /// MCU input wired to the RF chip's squelch output (AT1846S GPIO6), if any.
    pub rf_sq: Option<Pin>,
    pub fm: Fm,
    pub backlight: Backlight,
}

impl BoardConfig {
    /// Every pin this config names, with its net.
    pub fn nets(&self) -> Vec<(Pin, String)> {
        let mut v: Vec<(Pin, String)> = Vec::new();
        for (i, &p) in self.rows.iter().enumerate() {
            v.push((p, format!("key row {i}")));
        }
        for (i, &p) in self.cols.iter().enumerate() {
            v.push((p, format!("key col {i}")));
        }
        v.push((self.lcd_dc, "LCD D/C".into()));
        if let Some(p) = self.lcd_rst {
            v.push((p, "LCD RST".into()));
        }
        for (p, n) in [(self.font_cs, "font CS"), (self.font_sclk, "font SCLK"), (self.font_si, "font SI"), (self.font_so, "font SO"),
            (self.eeprom_scl, "EEPROM SCL"), (self.eeprom_sda, "EEPROM SDA"), (self.i2c1.0, "I2C1 SCL"), (self.i2c1.1, "I2C1 SDA"),
            (self.rf_sdio, "RF SDIO"), (self.rf_scn, "RF SCN"), (self.rf_sck, "RF SCK"), (self.ptt, "PTT/UART1 RXD")] {
            v.push((p, n.into()));
        }
        if let Some((c, d)) = self.i2c2 {
            v.push((c, "U4 CLK".into()));
            v.push((d, "U4 DAT".into()));
        }
        for &(p, b, n) in self.watched {
            v.push(((p, b), n.into()));
        }
        for &(p, n) in self.other {
            v.push((p, n.into()));
        }
        v
    }
}

fn identity(k: (usize, usize)) -> Option<(usize, usize)> {
    Some(k)
}

/// TD-H3, the default board.
pub static TD_H3: BoardConfig = BoardConfig {
    name: "td-h3",
    model: "TD-H3",
    aliases: &[],
    rows: &[(0, 0), (0, 1), (0, 2), (0, 3), (2, 6), (2, 7)],
    cols: &[(2, 3), (2, 4), (2, 5)],
    rows_idle_low: true,
    key_map: identity,
    lcd_dc: (0, 6),
    lcd_rst: Some((0, 7)),
    font_cs: (1, 4),
    font_sclk: (1, 7),
    font_si: (3, 7),
    font_so: (1, 5),
    eeprom_scl: (1, 6),
    eeprom_sda: (5, 0),
    i2c1: ((3, 7), (3, 6)),
    i2c2: Some(((4, 2), (3, 6))),
    rf: Rf::Bk4819,
    rf_sdio: (5, 2),
    rf_scn: (5, 3),
    rf_sck: (5, 4),
    ptt: (1, 1),
    watched: &[
        (1, 0, "RX-LED-UHF"), (1, 2, "TX-LED-UHF"), (3, 0, "RX-LED-VHF"), (3, 1, "TX-LED-VHF"),
        (4, 3, "AMP"), (4, 4, "VHF-RX-EN"), (4, 5, "VHF-TX-EN"), (4, 7, "UHF-TX-EN"), (5, 5, "UHF-RX-EN"),
        (3, 5, "TORCH"), (3, 2, "KEY-LIGHT"),
    ],
    other: &[((4, 6), "BEEP"), ((3, 4), "BATT ADC"), ((3, 3), "BT power"), ((4, 0), "BT status"), ((4, 1), "APC PWM"), ((1, 3), "UART1 TXD"), ((2, 0), "UART0 RXD"), ((2, 1), "UART0 TXD"),
        ((0, 4), "LCD SCK"), ((0, 5), "LCD MOSI")],
    glass_mode: 0,
    batt_adc: 8,
    rf_sq: None,
    fm: Fm::Rda5807,
    // PG0: PWMD0 0xF140 / PWMP0 0xF130.
    backlight: Backlight::Pwm { duty: 0xF140, period: 0xF130 },
};

/// H8 keypad [found in emulation]: rows P1.4–P1.7 driven, columns P3.0–P3.4
/// read, P1.1 = side keys to ground. Filled in by `h8_key_map`.
pub const H8_ROWS: &[Pin] = &[(1, 4), (1, 5), (1, 6), (1, 7)];
pub const H8_COLS: &[Pin] = &[(3, 0), (3, 1), (3, 2), (3, 3), (3, 4), (1, 1)];

/// TD-H3 logical key → H8 physical key. The H8 firmware's key scan
/// returns, per row: P1.7 → 0B, 02, 05, 08, 17 (cols P3.4..P3.0); P1.6 → 0C, 03, 06, 09, 18;
/// P1.5 → 0D, 04, 07, 0A, 19; P1.4 → 0E, 0F, 01, 10 (P3.0 not scanned); with all rows high,
/// P1.1 low → 13, P3.4 → 16, P3.3 → 11, P3.2 → 12.
/// Matrix codes are the H3 code + 1: pressing each position in emulation shows
/// digit = code − 1, 0B opens the menu, 0C/0D step up/down [found in emulation].
/// Side keys (to ground, all rows high): P3.3 → 11, P3.2 → 12, P3.4 → 16, P1.1 → 13. Matched against the
/// programmable-key defaults that stock writes at EEPROM 0x0C90 (short top/side1/side2 = none/torch/radio):
/// P3.3 lights the torch (rev B P5.2, rev A P5.1), so
/// it's side key 1; P3.2 opens FM radio, so it's side key 2; P3.4 does nothing on a short press, so it's the
/// top key [inferred from defaults + emulation]. P1.1 keys TX (the jack PTT line; the H8's PTT key is
/// presumably on it too [inferred]). Names: `light` = side key 1, `ptta` = P1.1. Side key 2 (m4.2), the top
/// key (m4.4) have no H3 name. The P3.0 column: 0x18 = Bluetooth on/off (`bt` = m2.0), 0x19 = A/B VFO
/// (`ab` = m1.0), 0x17 (m3.0) [unknown].
fn h8_key_map(k: (usize, usize)) -> Option<(usize, usize)> {
    H8_KEYS.iter().find(|e| e.0 == k).map(|e| e.1)
}
pub static H8_KEYS: &[((usize, usize), (usize, usize))] = &[
    ((3, 2), (3, 4)), // menu (H8 code 0B)
    ((3, 1), (2, 4)), // up 0C
    ((2, 1), (1, 4)), // down 0D
    ((3, 0), (0, 4)), // exit 0E
    ((4, 2), (0, 3)), // * 0F
    ((4, 1), (0, 2)), // 0 01
    ((4, 0), (0, 1)), // # 10
    ((1, 2), (3, 3)), // 1 02
    ((1, 1), (2, 3)), // 2 03
    ((1, 0), (1, 3)), // 3 04
    ((0, 2), (3, 2)), // 4 05
    ((0, 1), (2, 2)), // 5 06
    ((0, 0), (1, 2)), // 6 07
    ((5, 2), (3, 1)), // 7 08
    ((5, 1), (2, 1)), // 8 09
    ((5, 0), (1, 1)), // 9 0A
    ((6, 2), (4, 3)), // light / side1 / slot2: side key 1 (P3.3 to ground, 11; torch by default)
    ((6, 3), (4, 4)), // top / slot1: top key (P3.4 to ground, 16)
    ((6, 4), (4, 2)), // side2 / slot3: side key 2 (P3.2 to ground, 12; FM radio by default)
    ((6, 0), (4, 5)), // ptta: P1.1 to ground (13), keys TX
];

/// TD-H8 rev B (3rd gen, "4829" builds): BK4819 on a remapped pinout.
pub static TD_H8B: BoardConfig = BoardConfig {
    name: "td-h8b",
    model: "TD-H8 rev B",
    aliases: &["h8b"],
    rows: H8_ROWS,
    cols: H8_COLS,
    rows_idle_low: false,
    key_map: h8_key_map,
    lcd_dc: (0, 7),
    lcd_rst: Some((0, 3)),
    // Font ROM: CS# P0.0, SCLK P0.6, SI P3.7, SO P0.1 [found in emulation: the firmware's pin use].
    font_cs: (0, 0),
    font_sclk: (0, 6),
    font_si: (3, 7),
    font_so: (0, 1),
    eeprom_scl: (4, 4),
    eeprom_sda: (4, 5),
    i2c1: ((2, 3), (2, 2)),
    i2c2: Some(((5, 5), (5, 4))), // U4 voice chip CLK P5.5 / DATA P5.4, same protocol as the H3
    rf: Rf::Bk4819,
    rf_sdio: (2, 5),
    rf_scn: (2, 6),
    rf_sck: (2, 7),
    ptt: (1, 1),
    watched: &[
        (1, 2, "RX-LED"), (1, 0, "TX-LED"), (5, 3, "AMP"), (4, 2, "VHF-RX-EN"), (3, 6, "VHF-TX-EN"),
        (3, 5, "UHF-TX-EN"), (4, 1, "UHF-RX-EN"), (5, 2, "TORCH"),
    ],
    other: &[((4, 6), "BEEP"), ((4, 0), "BATT ADC"), ((1, 3), "UART1 TXD"), ((2, 0), "UART0 RXD"), ((2, 1), "UART0 TXD"),
        ((4, 7), "BLE power key (high pulse toggles)"), ((5, 1), "BLE status (input; rev B)"),
        ((0, 4), "LCD SCK"), ((0, 5), "LCD MOSI")],
    glass_mode: 1,
    batt_adc: 12,
    rf_sq: None,
    fm: Fm::Unknown,
    // PG3 on P4.3: PWMD3 0xF146 / PWMP3 0xF136 (CMS80F261x.H).
    backlight: Backlight::Pwm { duty: 0xF146, period: 0xF136 },
};

/// TD-H8 rev A (2nd gen, 2023 builds) and the TID-700 image: AT1846S-family RF chip.
const H8A: BoardConfig = BoardConfig {
    name: "td-h8a",
    model: "TD-H8 rev A",
    aliases: &["h8a"],
    rows: H8_ROWS,
    cols: H8_COLS,
    rows_idle_low: false,
    key_map: h8_key_map,
    lcd_dc: (0, 7),
    // The rev A LCD CS is P0.6 (cleared before every LCD byte); the LCD model ignores CS, so it's listed under `other`.
    lcd_rst: Some((0, 3)),
    // No font ROM traffic in rev A runs: text comes from the app's own font [found in emulation:
    // 0 font reads, all text rendered]. These pins are rev B's, kept only so the model has a wiring;
    // P0.0 is the squelch input here, so CS is never driven low.
    font_cs: (0, 0),
    font_sclk: (0, 6),
    font_si: (3, 7),
    font_so: (0, 1),
    eeprom_scl: (4, 4),
    eeprom_sda: (4, 5),
    i2c1: ((2, 3), (2, 2)),
    i2c2: Some(((5, 5), (5, 4))), // U4 voice chip CLK P5.5 / DATA P5.4, same protocol as the H3
    rf: Rf::At1846s,
    rf_sdio: (2, 5),
    rf_scn: (2, 4),
    rf_sck: (2, 6),
    ptt: (1, 1),
    // P4.3 = BACKLIGHT (GPIO).
    // RF path pins are rev B's: the firmware drives P3.5, P3.6, P4.1 and P4.2 the same way [inferred].
    // P1.2 lights on "signal present", so it's the RX LED [inferred].
    // TORCH P5.1: side key 1 (default torch) sets P5.1 [found in emulation].
    watched: &[(1, 2, "RX-LED"), (1, 0, "TX-LED"), (5, 3, "AMP"), (4, 2, "VHF-RX-EN"), (3, 6, "VHF-TX-EN"),
        (3, 5, "UHF-TX-EN"), (4, 1, "UHF-RX-EN"), (4, 3, "BACKLIGHT"), (5, 1, "TORCH")],
    other: &[((4, 6), "BEEP"), ((4, 0), "BATT ADC"), ((1, 3), "UART1 TXD"), ((2, 0), "UART0 RXD"), ((2, 1), "UART0 TXD"),
        ((4, 7), "BLE power key (high pulse toggles)"),
        ((0, 4), "LCD SCK"), ((0, 5), "LCD MOSI"), ((0, 2), "PWM (P02CFG = 5)"),
        ((0, 6), "LCD CS")],
    glass_mode: 1,
    batt_adc: 12,
    // AT1846S GPIO6 (sq_cmp; REG_1F = 5AA9) → P0.0 [inferred: rev A firmware treats P0.0 high as "signal
    // present" and lights P1.2; nothing else reads P0.0; guide "Register 1fh"].
    rf_sq: Some((0, 0)),
    // BK1080 on SCL P2.3 / SDA P2.2, device 0x80.
    fm: Fm::Bk1080,
    // P4.3 GPIO, set at the end of the LCD setup; no backlight PWM on rev A.
    backlight: Backlight::Gpio((4, 3)),
};

pub static TD_H8A: BoardConfig = H8A;

/// The TID-700 image: the H8 rev A board, shown under its own name.
pub static TID_700: BoardConfig = BoardConfig { name: "tid-700", model: "TID-700", aliases: &[], ..H8A };

pub static BOARDS: [&BoardConfig; 4] = [&TD_H3, &TD_H8B, &TD_H8A, &TID_700];

pub fn by_name(name: &str) -> Option<&'static BoardConfig> {
    BOARDS.iter().copied().find(|b| b.name == name || b.aliases.contains(&name))
}
