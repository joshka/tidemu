// SPDX-License-Identifier: MIT OR Apache-2.0
//! BK1080 FM broadcast receiver on TD-H8 rev A / TID-700 (chip from board photos).
//! Scope: what stock 230923/220919B do in FM mode: init, tune, read status.
//!
//! Sources:
//! - DS = [S37] BK1080 datasheet v2.7 (PDF page).
//! - FW = what stock 230923 does on the bus, seen in emulation.
//!
//! Modelled:
//! - Bus: I²C framing on SCL/SDA. Device byte 0x80, then a control byte = (start register << 1) | R/W, then 16-bit
//!   words, MSB first, for consecutive registers [DS p13; FW]. On a read, the chip transmits right after the
//!   control byte's ACK clock (there's no repeated START) [DS p13; FW clocks the ACK slot and then reads].
//! - REG0 = 0x0006 and REG1 = 0x1080 (chip ID) are read-only [DS p22].
//! - Tune: REG3[15] TUNE with CHAN[9:0]. STC (REG10[14]) is set `TUNE_S` after TUNE rises, and clearing TUNE clears
//!   STC [DS p23, p25]. The tuned frequency is 87.5 MHz (BAND 00) or 76 MHz (BAND 01/10) + spacing × CHAN, with BAND
//!   at REG5[7:6] and SPACE at REG5[5:4] (00 200, 01 100, 10 50 kHz) [DS p23–24].
//! - Seek: REG2[8] SEEK, [9] SEEKUP, [10] SKMODE. It stops on the next station with RSSI ≥ SEEKTH (REG5[15:8]);
//!   otherwise it sets SF/BL (REG10[13]). Clearing SEEK clears STC and SF/BL [DS p22, p25]. Stock 230923 hasn't
//!   used SEEK in emulated runs: it steps by tuning.
//! - REG10: RSSI[7:0] in dBµV, from the scripted station on READCHAN (± half a spacing); 0 with none. ST/STEN
//!   (bits 8, 9) are set when a station is heard; AFCRL (bit 12) is set when none is [DS p25–26]. REG11 READCHAN
//!   [DS p26].
//!
//! Not modelled: audio, volume, soft mute, GPIO interrupts, and REG7 SNR/FREQD.

/// Tune or per-channel seek time [our default; DS gives no figure].
pub const TUNE_S: f64 = 0.05;

pub struct Bk1080 {
    pub regs: [u16; 0x22],
    /// Scripted stations (frequency in kHz, REG10 RSSI in dBµV).
    pub stations: Vec<(u32, u8)>,
    pub now: f64,
    /// Register pointer and byte phase for the current transfer.
    ptr: usize,
    hi: Option<u8>,
    ctrl_seen: bool,
    read: bool,
    tx_lo: bool,
    /// When the pending tune or seek completes.
    stc_at: Option<f64>,
    read_chan: u16,
    sf_bl: bool,
    pub writes: u64,
    pub log: Vec<(f64, u8, u16)>,
    pub trace: bool,
}

impl Default for Bk1080 {
    fn default() -> Self {
        Self::new()
    }
}

impl Bk1080 {
    pub fn new() -> Self {
        let mut regs = [0u16; 0x22];
        regs[0] = 0x0006;
        regs[1] = 0x1080;
        Bk1080 { regs, stations: Vec::new(), now: 0.0, ptr: 0, hi: None, ctrl_seen: false, read: false, tx_lo: false,
            stc_at: None, read_chan: 0, sf_bl: false, writes: 0, log: Vec::new(), trace: false }
    }

    fn band_base_khz(&self) -> u32 {
        if (self.regs[5] >> 6) & 3 == 0 { 87_500 } else { 76_000 }
    }
    fn spacing_khz(&self) -> u32 {
        match (self.regs[5] >> 4) & 3 { 0 => 200, 1 => 100, _ => 50 }
    }
    fn band_top_khz(&self) -> u32 {
        match (self.regs[5] >> 6) & 3 { 2 => 90_000, 3 => 76_000, _ => 108_000 }
    }
    fn chan_khz(&self, chan: u16) -> u32 {
        self.band_base_khz() + self.spacing_khz() * chan as u32
    }
    /// The frequency the receiver sits on (READCHAN), in kHz.
    pub fn tuned_khz(&self) -> u32 {
        self.chan_khz(self.read_chan)
    }
    pub fn enabled(&self) -> bool {
        self.regs[2] & 1 != 0 && self.regs[2] & 0x40 == 0
    }
    fn rssi_at(&self, khz: u32) -> Option<u8> {
        let half = self.spacing_khz() / 2;
        self.stations.iter().filter(|s| s.0.abs_diff(khz) < half.max(1)).map(|s| s.1).max()
    }
    pub fn heard_rssi(&self) -> Option<u8> {
        if self.enabled() { self.rssi_at(self.tuned_khz()) } else { None }
    }

    fn settle(&mut self) {
        if let Some(t) = self.stc_at {
            if self.now >= t {
                self.stc_at = None;
                self.regs[0x0A] |= 0x4000;
            }
        }
    }

    fn status(&mut self) -> u16 {
        self.settle();
        let mut v = self.regs[0x0A] & 0x4000;
        if self.sf_bl {
            v |= 0x2000;
        }
        match self.heard_rssi() {
            Some(r) => v |= 0x0300 | r as u16,
            None => v |= 0x1000,
        }
        v
    }

    fn start_seek(&mut self) {
        let up = self.regs[2] & 0x0200 != 0;
        let wrap = self.regs[2] & 0x0400 == 0;
        let th = (self.regs[5] >> 8) as u8;
        let n = ((self.band_top_khz() - self.band_base_khz()) / self.spacing_khz()) as i32;
        let start = self.read_chan as i32;
        let mut c = start;
        let mut steps = 0;
        self.sf_bl = true;
        while steps < n {
            c += if up { 1 } else { -1 };
            steps += 1;
            if c < 0 || c > n {
                if !wrap {
                    c = c.clamp(0, n);
                    break;
                }
                c = if c < 0 { n } else { 0 };
            }
            if self.rssi_at(self.chan_khz(c as u16)).is_some_and(|r| r >= th) {
                self.sf_bl = false;
                break;
            }
        }
        if self.sf_bl && wrap {
            c = start;
        }
        self.read_chan = c as u16;
        self.stc_at = Some(self.now + TUNE_S * steps.max(1) as f64);
    }

    fn write_reg(&mut self, r: usize, v: u16) {
        self.writes += 1;
        self.log.push((self.now, r as u8, v));
        if self.trace {
            crate::diag!("[bk1080] t={:.4} W {:02X}={:04X}", self.now, r, v);
        }
        if r >= self.regs.len() || r <= 1 || r == 0x0A || r == 0x0B {
            return; // read-only or out of range [DS p22, p25–26]
        }
        let old = self.regs[r];
        self.regs[r] = v;
        match r {
            2 => {
                if old & 0x0100 == 0 && v & 0x0100 != 0 {
                    self.start_seek();
                } else if v & 0x0100 == 0 && old & 0x0100 != 0 {
                    self.regs[0x0A] &= !0x4000;
                    self.sf_bl = false;
                    self.stc_at = None;
                }
            }
            3 => {
                if old & 0x8000 == 0 && v & 0x8000 != 0 {
                    self.read_chan = v & 0x03FF;
                    self.sf_bl = false;
                    self.stc_at = Some(self.now + TUNE_S);
                } else if v & 0x8000 == 0 && old & 0x8000 != 0 {
                    self.regs[0x0A] &= !0x4000;
                    self.stc_at = None;
                }
            }
            _ => {}
        }
    }

    fn read_word(&mut self, r: usize) -> u16 {
        match r {
            0x0A => self.status(),
            0x0B => self.read_chan & 0x03FF,
            _ if r < self.regs.len() => self.regs[r],
            _ => 0,
        }
    }

    /// Short description for reports.
    pub fn describe(&self) -> String {
        format!("BK1080: enabled {}, READCHAN {} = {:.1} MHz, RSSI {:?}, {} writes",
            self.enabled(), self.read_chan, self.tuned_khz() as f64 / 1000.0, self.heard_rssi(), self.writes)
    }
}

impl crate::chip::i2c::I2cDevice for Bk1080 {
    fn select(&mut self, addr: u8) -> bool {
        self.ctrl_seen = false;
        self.read = false;
        self.hi = None;
        self.tx_lo = false;
        addr == 0x80
    }
    fn write(&mut self, b: u8) -> bool {
        if !self.ctrl_seen {
            self.ctrl_seen = true;
            self.ptr = (b >> 1) as usize;
            self.read = b & 1 != 0;
            if self.read && self.trace {
                crate::diag!("[bk1080] t={:.4} R from {:02X}", self.now, self.ptr);
            }
            return true;
        }
        match self.hi.take() {
            None => self.hi = Some(b),
            Some(h) => {
                let p = self.ptr;
                self.write_reg(p, (h as u16) << 8 | b as u16);
                self.ptr += 1;
            }
        }
        true
    }
    fn read(&mut self) -> u8 {
        let w = self.read_word(self.ptr);
        if self.tx_lo {
            self.tx_lo = false;
            self.ptr += 1;
            w as u8
        } else {
            self.tx_lo = true;
            (w >> 8) as u8
        }
    }
    fn read_after_write(&self) -> bool {
        self.ctrl_seen && self.read
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chip::i2c::I2cDevice;

    #[test]
    fn tune_stc_rssi_and_seek() {
        let mut d = Bk1080::new();
        d.stations = vec![(98_100, 40), (101_500, 12)];
        assert!(d.select(0x80));
        d.write(2 << 1);
        for b in [0x02, 0x01, 0x00, 0x00, 0x40, 0xC0, 0x0A, 0x5F] {
            d.write(b); // REG2 = 0201, REG3 = 0000, REG4 = 40C0, REG5 = 0A5F (76–108, 100 kHz, SEEKTH 10)
        }
        // Tune 98.1 MHz: CHAN = (98.1 − 76) / 0.1 = 221.
        d.select(0x80);
        d.write(3 << 1);
        d.write(0x80);
        d.write(221);
        assert_eq!(d.status() & 0x4000, 0, "STC not yet");
        d.now = 0.06;
        let s = d.status();
        assert_eq!(s & 0x4000, 0x4000, "STC after the tune time");
        assert_eq!(s & 0xFF, 40);
        assert_eq!(d.tuned_khz(), 98_100);
        // Read back over the bus framing: control byte for REG10 with R/W = 1.
        d.select(0x80);
        d.write((0x0A << 1) | 1);
        assert!(d.read_after_write());
        assert_eq!(((d.read() as u16) << 8 | d.read() as u16) & 0x40FF, 0x4028);
        assert_eq!(((d.read() as u16) << 8 | d.read() as u16), 221, "REG11 READCHAN follows");
        // Clearing TUNE clears STC. Seek up from 98.1 stops at 101.5 (RSSI 12 ≥ SEEKTH 10).
        d.select(0x80);
        d.write(3 << 1);
        d.write(0x00);
        d.write(221);
        assert_eq!(d.status() & 0x4000, 0);
        d.select(0x80);
        d.write(2 << 1);
        d.write(0x03);
        d.write(0x01);
        d.now = 10.0;
        assert_eq!(d.tuned_khz(), 101_500);
        assert_eq!(d.status() & 0x6000, 0x4000, "STC, no SF/BL");
    }
}
