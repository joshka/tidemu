// SPDX-License-Identifier: MIT OR Apache-2.0
//! AT1846S transceiver on TD-H8 rev A and the TID-700 image (chip marking read from board
//! photos). Scope: what stock 230830/230923/220919B need to boot and receive.
//!
//! Sources, cited per item by PDF page:
//! - PG = [S41] Auctus AT1846S/AT1846SD Programming Guide 1.4.
//! - HS = [C31] HamShield, OG = [C30] OpenGD77: cross-checks only (AGPL/GPL; no code copied).
//!
//! Modelled:
//! - Bus: 24 bits, R/W then A[6:0] then D[15:0], MSB first [PG p5]. The firmware clocks on SCK rising and samples read
//!   data while SCK is high [seen in emulation].
//! - Paging: `7F=0001` maps addresses > 0x7F onto page 1 [PG p5].
//! - REG_00 Chip_ID reads 0x1846 [PG p20].
//! - Frequency: REG_29[13:0]:REG_2A = f(MHz) × 16000 [PG p9, p23]. Checked: stock tunes 136.050 MHz from a blank
//!   EEPROM, as on the H3.
//! - REG_30[6] tx_on, [5] rx_on [PG p21].
//! - REG_1C flags: 9 ctcss1_cmp, 8 ctcss2_cmp, 2 css_cmp, 1 vox_cmp, 0 sq_cmp [PG p19]. sq_cmp follows the scripted
//!   `Signal`s; ctcss1_cmp and css_cmp are set when the heard CTCSS is within 1 Hz of REG_4A / 100 (CTCSS1 = Hz × 100,
//!   PG p11). CDCSS, VOX and ctcss2 read 0.
//! - Squelch: REG_49[13:7] open / [6:0] shut thresholds = 137 + dBm, 1 dB steps, with hysteresis [PG p13]. Until it's
//!   written, any heard signal opens.
//! - CTCSS1 compare needs REG_3A bit 0 (ctcss1 detect enable) [PG p12, p23].
//! - GPIO6 = sq when REG_1F[13:12] = 01 [PG p16–17]. With 3A[11] sq_out_sel = 1 it becomes sq & css [PG p12]; stock's
//!   0x3A values all have bit 11 = 0, so that variant isn't modelled. Stock writes 1F = 5AA9. The board wires GPIO6
//!   to `BoardConfig::rf_sq`.
//! - REG_7E: bit 4 dtmf_sample, bits 3:0 dtmf_code [PG p14–15]; it reads 0 (no DTMF received).
//! - REG_1B: rssi_db [15:8], noise_db [7:0], 1 dB units [PG p19]. The value is level + 137; that offset is [inferred]
//!   from the 0x49 convention, and stock doesn't read 0x1B.
//!
//! Not modelled: TX audio, tones out, DTMF decode, VOX, the calibration sequence (writes are stored).

use crate::chip::bk4819::Signal;

pub struct At1846s {
    pub regs: [[u16; 128]; 2],
    scn: bool,
    sck: bool,
    bits: u32,
    shift: u32,
    reg: u8,
    read: bool,
    rd_val: u16,
    pub sdio_out: bool,
    pub now: f64,
    pub trace: bool,
    pub writes: u64,
    pub reads: [u64; 128],
    /// Strongest signal heard at the last bus access (for status reads and the UI).
    pub heard_dbm: Option<f64>,
    pub noise_floor_dbm: f64,
    pub events: Vec<(f64, String)>,
    sq_open: bool,
    ctcss1_match: bool,
}

impl Default for At1846s {
    fn default() -> Self {
        Self::new()
    }
}

impl At1846s {
    pub fn new() -> Self {
        let mut regs = [[0u16; 128]; 2];
        regs[0][0x00] = 0x1846;
        At1846s {
            regs, scn: true, sck: false, bits: 0, shift: 0, reg: 0, read: false, rd_val: 0, sdio_out: true, now: 0.0,
            trace: false, writes: 0, reads: [0; 128], heard_dbm: None, noise_floor_dbm: -125.0,
            events: Vec::new(), sq_open: false, ctcss1_match: false,
        }
    }

    fn page(&self) -> usize {
        (self.regs[0][0x7F] & 1) as usize
    }

    pub fn tuned_hz(&self) -> u64 {
        ((self.regs[0][0x29] as u64) << 16 | self.regs[0][0x2A] as u64) * 1000 / 16
    }
    pub fn rx_on(&self) -> bool {
        self.regs[0][0x30] & 0x0020 != 0
    }
    pub fn tx_on(&self) -> bool {
        self.regs[0][0x30] & 0x0040 != 0
    }
    pub fn dbm(&self) -> f64 {
        self.heard_dbm.unwrap_or(self.noise_floor_dbm)
    }
    pub fn squelch_open(&self) -> bool {
        self.sq_open
    }

    /// Re-evaluate what the receiver hears; called on status reads and by the board for GPIO6.
    pub fn evaluate(&mut self, signals: &[Signal], floor: f64) {
        self.noise_floor_dbm = floor;
        let f = self.tuned_hz();
        let heard = if self.rx_on() {
            signals
                .iter()
                .filter(|s| self.now >= s.t_on && self.now < s.t_off && s.freq.abs_diff(f) <= s.width)
                .max_by(|a, b| a.dbm.partial_cmp(&b.dbm).unwrap())
        } else {
            None
        };
        self.heard_dbm = heard.map(|s| s.dbm.max(floor));
        // REG_49: 13:7 open, 6:0 shut threshold, each 137 + dBm [PG p13]: sq_cmp goes to 1 when rssi > open and
        // back to 0 when rssi < shut (hysteresis). Until 0x49 is written, any heard signal opens.
        let (open, shut) = ((self.regs[0][0x49] >> 7) & 0x7F, self.regs[0][0x49] & 0x7F);
        let sq = match heard {
            None => false,
            Some(_) if open == 0 => true,
            Some(_) if self.sq_open => self.dbm() >= shut as f64 - 137.0,
            Some(_) => self.dbm() > open as f64 - 137.0,
        };
        // ctcss1_cmp needs the CTCSS1 detect enable, REG_3A bit 0 [PG p12, p23 "3aH[0]=1 detect ctcss1"].
        let want = self.regs[0][0x4A] as f64 / 100.0;
        let detect = self.regs[0][0x3A] & 0x0001 != 0;
        self.ctcss1_match = sq && detect && want > 0.0 && heard.and_then(|s| s.ctcss).is_some_and(|c| (c - want).abs() <= 1.0);
        if sq != self.sq_open {
            self.sq_open = sq;
            self.events.push((self.now, format!("squelch {} at {:.5} MHz", if sq { "open" } else { "closed" }, f as f64 / 1e6)));
        }
    }

    fn read_value(&mut self, r: u8, signals: &[Signal], floor: f64) -> u16 {
        let p = self.page();
        match (p, r) {
            (0, 0x1C) => {
                self.evaluate(signals, floor);
                let mut v = self.regs[0][0x1C] & !0x0307;
                if self.sq_open {
                    v |= 0x0001;
                }
                if self.ctcss1_match {
                    v |= 0x0204;
                }
                v
            }
            (0, 0x1B) => {
                self.evaluate(signals, floor);
                let db = |d: f64| ((d + 137.0).clamp(0.0, 255.0)) as u16;
                db(self.dbm()) << 8 | db(floor)
            }
            (0, 0x7E) => 0,
            _ => self.regs[p][r as usize],
        }
    }

    fn write_reg(&mut self, r: u8, v: u16) {
        self.writes += 1;
        if self.trace {
            crate::diag!("[at1846] t={:.4} W p{} {:02X}={:04X}", self.now, self.page(), r, v);
        }
        if r == 0x7F {
            self.regs[0][0x7F] = v;
            return;
        }
        let p = self.page();
        if (p, r) == (0, 0x00) {
            return; // REG_00 is Chip_ID, read-only [PG p20]
        }
        self.regs[p][r as usize] = v;
    }

    pub fn update(&mut self, scn: bool, sck: bool, sdio: bool, signals: &[Signal], floor: f64) {
        if scn {
            if !self.scn && self.bits >= 24 && !self.read {
                self.write_reg(self.reg, (self.shift & 0xFFFF) as u16);
            }
            self.scn = true;
            self.sck = sck;
            self.sdio_out = true;
            return;
        }
        if self.scn {
            self.scn = false;
            self.bits = 0;
            self.shift = 0;
            self.read = false;
        }
        let (rise, fall) = (sck && !self.sck, !sck && self.sck);
        self.sck = sck;
        if rise {
            if self.bits < 8 || !self.read {
                self.shift = (self.shift << 1) | sdio as u32;
            }
            self.bits += 1;
            if self.bits == 8 {
                self.reg = (self.shift & 0x7F) as u8;
                self.read = self.shift & 0x80 != 0;
                if self.read {
                    self.rd_val = self.read_value(self.reg, signals, floor);
                    self.reads[self.reg as usize] += 1;
                    if self.trace {
                        crate::diag!("[at1846] t={:.4} R p{} {:02X}={:04X}", self.now, self.page(), self.reg, self.rd_val);
                    }
                }
            }
        }
        if self.read && self.bits >= 8 && self.bits < 24 && (fall || rise) {
            let n = if fall { self.bits - 8 } else { self.bits.wrapping_sub(9) }; // the rise at bits 8 is before the first data bit
            if n < 16 {
                self.sdio_out = self.rd_val & (0x8000 >> n) != 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Clock one frame the way stock `at1846_write_reg`/`at1846_read_reg` do; returns the 16 bits read.
    fn frame(c: &mut At1846s, addr: u8, data: u16, sig: &[Signal]) -> u16 {
        let mut got = 0u16;
        c.update(false, false, true, sig, -125.0);
        for i in (0..8).rev() {
            let b = addr >> i & 1 == 1;
            c.update(false, false, b, sig, -125.0);
            c.update(false, true, b, sig, -125.0);
        }
        for i in (0..16).rev() {
            c.update(false, false, data >> i & 1 == 1, sig, -125.0);
            c.update(false, true, data >> i & 1 == 1, sig, -125.0);
            got = got << 1 | c.sdio_out as u16;
        }
        c.update(false, false, true, sig, -125.0);
        c.update(true, false, true, sig, -125.0);
        got
    }

    /// A whole driver session as bus frames (set-up, receive, squelch, tone, power down): the model must
    /// answer every read it makes.
    #[test]
    fn answers_a_driver_session() {
        let mut c = At1846s::new();
        // Set-up: 30=0000, calibrate on then off, 1F=5AA9, read Chip_ID.
        frame(&mut c, 0x30, 0x0000, &[]);
        frame(&mut c, 0x30, 0x40A6, &[]);
        frame(&mut c, 0x30, 0x4006, &[]);
        frame(&mut c, 0x1F, 0x5AA9, &[]);
        assert_eq!(frame(&mut c, 0x80, 0, &[]), 0x1846, "Chip_ID");
        assert_eq!(c.regs[0][0x30], 0x4006);
        assert_eq!(c.regs[0][0x1F] >> 12 & 3, 1, "GPIO6 = sq");
        assert!(!c.rx_on());
        // rx(145.500 MHz, narrow): 29/2A = 145.5 × 16000 = 0x2385C0, 15=1100, 30 = xtal|pdn|rx_on|mute = 40A4.
        frame(&mut c, 0x29, 0x0023, &[]);
        frame(&mut c, 0x2A, 0x85C0, &[]);
        frame(&mut c, 0x15, 0x1100, &[]);
        frame(&mut c, 0x30, 0x40A4, &[]);
        assert_eq!(c.tuned_hz(), 145_500_000);
        assert!(c.rx_on());
        // set_af_mute(false): read-modify-write of 0x30.
        let v = frame(&mut c, 0xB0, 0, &[]);
        assert_eq!(v, 0x40A4);
        frame(&mut c, 0x30, v & !0x0080, &[]);
        assert!(c.rx_on());
        // set_squelch(-110, -115): open 27, shut 22.
        frame(&mut c, 0x49, 27 << 7 | 22, &[]);
        // set_tone(CTCSS 88.5 Hz) = 0x4A 8850; the driver doesn't set 0x3A's detect enable.
        frame(&mut c, 0x4A, 8850, &[]);
        let sig = [Signal::parse("0-:145.500:-100:ctcss=88.5").unwrap()];
        let f = frame(&mut c, 0x9C, 0, &sig);
        assert_eq!(f & 0x0001, 1, "sq_cmp: -100 dBm > -110");
        assert_eq!(f & 0x0204, 0, "no ctcss1_cmp: 0x3A bit 0 never set by the driver");
        // rssi_noise_raw(): 0x1B = (rssi + 137, noise + 137).
        assert_eq!(frame(&mut c, 0x9B, 0, &sig), (37 << 8) | 12);
        // Hysteresis: -112 dBm stays open (≥ shut -115); -120 closes.
        let weak = [Signal::parse("0-:145.500:-112").unwrap()];
        assert_eq!(frame(&mut c, 0x9C, 0, &weak) & 1, 1);
        let weaker = [Signal::parse("0-:145.500:-120").unwrap()];
        assert_eq!(frame(&mut c, 0x9C, 0, &weaker) & 1, 0);
        assert_eq!(frame(&mut c, 0x9C, 0, &weak) & 1, 0, "-112 doesn't reopen (needs > -110)");
        // dtmf_enable(true): RMW of 0x7A; dtmf_poll(): 0x7E reads 0.
        let v = frame(&mut c, 0xFA, 0, &[]);
        frame(&mut c, 0x7A, v | 0x8000, &[]);
        assert_eq!(c.regs[0][0x7A], 0x8000);
        assert_eq!(frame(&mut c, 0xFE, 0, &[]), 0);
        // off(): 30 = 4004.
        frame(&mut c, 0x30, 0x4004, &[]);
        assert!(!c.rx_on());
    }

    #[test]
    fn id_frequency_paging_and_squelch() {
        let mut c = At1846s::new();
        assert_eq!(frame(&mut c, 0x80, 0, &[]), 0x1846);
        // 136.050 MHz × 16000 = 0x213720 [PG p9].
        frame(&mut c, 0x29, 0x0021, &[]);
        frame(&mut c, 0x2A, 0x3720, &[]);
        frame(&mut c, 0x30, 0x0020, &[]);
        assert_eq!(c.tuned_hz(), 136_050_000);
        assert!(c.rx_on() && !c.tx_on());
        frame(&mut c, 0x7F, 0x0001, &[]);
        frame(&mut c, 0x06, 0x1234, &[]);
        frame(&mut c, 0x7F, 0x0000, &[]);
        assert_eq!(c.regs[1][0x06], 0x1234);
        assert_eq!(c.regs[0][0x06], 0);
        let sig = [Signal::parse("0-:136.050:-70:ctcss=88.5").unwrap()];
        frame(&mut c, 0x4A, 8850, &[]);
        frame(&mut c, 0x3A, 0x0001, &[]); // ctcss1 detect enable [PG p23]
        assert_eq!(frame(&mut c, 0x9C, 0, &[]) & 0x0207, 0, "no signal: flags clear");
        assert_eq!(frame(&mut c, 0x9C, 0, &sig) & 0x0207, 0x0205, "sq_cmp, ctcss_cmp, ctcss1_cmp");
    }
}
