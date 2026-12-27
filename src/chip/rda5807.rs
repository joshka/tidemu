// SPDX-License-Identifier: MIT OR Apache-2.0
//! RDA5807M FM receiver on I²C bus 1. Register fields from the RDA5807M
//! datasheet V1.0 [S5] (§2.5 and §6) and
//! the RDA5807SP Programming Manual V2.5 [S43] (§2 I²C modes,
//! §4 tune). Scripted station RSSI is a test input; where S5 and S43 disagree, the code says so.
//!
//! Access modes:
//! - sequential, chip address 0010000b = 8-bit 0x20 (write) / 0x21 (read): writes start at REG_02,
//!   reads at REG_0A, high byte first, the address counter wraps from 0x3A to 0x00 [S5 §2.5, confirmed];
//! - indexed ("standard I²C"), chip address 0010001b = 0x22 / 0x23: register address byte first, then
//!   data words; a read follows a 0x22 address write [S43 §2; not in S5]. Neither stock nor NicFW uses it.
//!   S43 also lists an unused third address 0xC0/0xC1, not modelled.

use crate::chip::i2c::I2cDevice;
use std::collections::BTreeMap;

/// A scripted FM broadcast station: frequency in kHz and the REG_0B RSSI it produces (0–127).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FmStation {
    pub khz: u32,
    pub rssi: u8,
}

impl FmStation {
    /// `MHZ:RSSI`, e.g. `98.1:40`.
    pub fn parse(s: &str) -> Result<FmStation, String> {
        let (f, r) = s.split_once(':').ok_or(format!("fm-station MHZ:RSSI, got {s}"))?;
        let mhz: f64 = f.parse().map_err(|_| format!("bad MHz {f}"))?;
        let rssi: u8 = r.parse().map_err(|_| format!("bad RSSI {r} (0-127)"))?;
        if rssi > 127 {
            return Err(format!("RSSI {rssi} > 127"));
        }
        Ok(FmStation { khz: (mhz * 1000.0).round() as u32, rssi })
    }
}

/// Tune time before REG_0A STC is set: "the whole tune takes 50 ms" [S43 §4]. S5 gives no figure;
/// the RDA5807P manual says 10 ms for the tune and 20 ms to judge a true station [S44 §tune].
pub const TUNE_SECS: f64 = 0.050;

pub struct Rda5807 {
    pub regs: [u16; 0x40],
    /// Current time in seconds, set by the board before each bus update.
    pub now: f64,
    pub stations: Vec<FmStation>,
    /// Address bytes seen (8-bit, with R/W), as the old stub reported.
    pub seen: BTreeMap<u8, u32>,
    /// Register writes: (time, reg, value). Kept for scenarios and the report.
    pub log: Vec<(f64, u8, u16)>,
    pub trace: bool,
    pub diagnostic: Option<crate::capture::Capture>,
    random: bool,
    reading: bool,
    /// Register pointer and byte phase (false = high byte next).
    ptr: u8,
    lo: bool,
    hi_byte: u8,
    /// Random mode: the first write byte is the register number.
    want_reg: bool,
    /// When the current tune completes (STC set).
    tune_done: Option<f64>,
}

impl Default for Rda5807 {
    fn default() -> Self {
        Self::new()
    }
}

impl Rda5807 {
    pub fn new() -> Self {
        let mut r = Rda5807 {
            regs: [0; 0x40],
            now: 0.0,
            stations: Vec::new(),
            seen: BTreeMap::new(),
            log: Vec::new(),
            trace: false,
            diagnostic: None,
            random: false,
            reading: false,
            ptr: 0,
            lo: false,
            hi_byte: 0,
            want_reg: false,
            tune_done: None,
        };
        r.reset();
        r
    }

    fn reset(&mut self) {
        self.regs = [0; 0x40];
        self.regs[0x00] = 0x5800; // CHIPID[15:8] = 0x58 [S5 §6]; low byte unspecified there
    }

    pub fn enabled(&self) -> bool {
        self.regs[0x02] & 0x0001 != 0
    }
    /// Audio out: ENABLE (bit 0), DHIZ (bit 15, 0 = high impedance) and DMUTE (bit 14, 0 = mute) [S5 §6 REG_02].
    pub fn audible(&self) -> bool {
        self.enabled() && self.regs[0x02] & 0xC000 == 0xC000
    }

    /// Tuned frequency in kHz from REG_03 (CHAN 15:6, BAND 3:2, SPACE 1:0 = 100/200/50/25 kHz) [S5 §6
    /// REG_03, REG_0A READCHAN formula]. Band 11 is 65–76 MHz when REG_07 bit 9 (65M_50M MODE) is 1,
    /// else 50–76 [S5 §6 REG_07].
    pub fn tuned_khz(&self) -> u32 {
        let r3 = self.regs[0x03];
        let base = match (r3 >> 2) & 3 {
            0 => 87_000,
            1 | 2 => 76_000,
            _ => if self.regs[0x07] & 0x0200 != 0 { 65_000 } else { 50_000 },
        };
        let space = [100, 200, 50, 25][(r3 & 3) as usize];
        base + (r3 >> 6) as u32 * space
    }

    /// The station heard on the tuned channel: within half the channel spacing [test-input convention].
    pub fn heard(&self) -> Option<FmStation> {
        if !self.enabled() {
            return None;
        }
        let f = self.tuned_khz();
        let half = [100, 200, 50, 25][(self.regs[0x03] & 3) as usize] / 2;
        self.stations.iter().filter(|s| s.khz.abs_diff(f) < half).max_by_key(|s| s.rssi).copied()
    }

    fn status(&mut self, r: u8) -> u16 {
        let stc = match self.tune_done {
            Some(t) if self.now >= t => {
                // TUNE clears when the tune completes [S5].
                self.regs[0x03] &= !0x0010;
                true
            }
            _ => false,
        };
        let chan = (self.regs[0x03] >> 6) & 0x3FF;
        match r {
            // 0A: bit 14 STC, bit 10 ST, bits 9:0 READCHAN [S5 §6]. Scripted stations are mono, so ST = 0
            // [test-input convention; the chip default is 1 (S5) and stock and NicFW don't read ST].
            0x0A => ((stc as u16) << 14) | chan,
            // 0B: RSSI 15:9, FM_TRUE bit 8 (1 = the current channel is a station), FM_READY bit 7 [S5 §6,
            // S43 register table]; valid after STC [S43 §4]. Neither source gives a threshold rule, so
            // FM_TRUE = a scripted station is on the tuned channel. (S43 makes SEEKTH REG_05[14:8] an RSSI
            // threshold for seek; S5 makes it REG_05[11:8], an SNR threshold. Seek isn't modelled.)
            0x0B => {
                let st = if stc { self.heard() } else { None };
                let rssi = st.map_or(0, |s| s.rssi) as u16;
                let fm_true = st.is_some();
                (rssi << 9) | ((fm_true as u16) << 8) | 0x0080
            }
            _ => self.regs[r as usize & 0x3F],
        }
    }

    fn write_reg(&mut self, r: u8, v: u16) {
        if let Some(trace) = &self.diagnostic {
            trace.at_seconds(self.now, "rda_write", || serde_json::json!({"register":r,"raw":v}));
        }
        let r = r & 0x3F;
        if self.trace {
            crate::diag!("[rda5807] t={:.4} W {:02X}={:04X}", self.now, r, v);
        }
        self.log.push((self.now, r, v));
        // SOFT_RESET: REG_02 bit 1 going 0 → 1 [S5 §2.4]; we reset on any write with it set.
        if r == 0x02 && v & 0x0002 != 0 {
            self.reset();
            self.regs[0x02] = v;
            self.tune_done = None;
            return;
        }
        self.regs[r as usize] = v;
        // TUNE starts a tune; STC sets and TUNE clears when it completes [S5 §6 REG_03, S43 §4]. Duration: TUNE_SECS.
        if r == 0x03 && v & 0x0010 != 0 {
            self.tune_done = Some(self.now + TUNE_SECS);
        }
    }

    /// REG_02 / REG_03 writes as text, for reports: `t=… 02=D2E1 (on, unmuted)`, `03=… → 98.100 MHz`.
    pub fn describe(&self) -> Vec<String> {
        self.log
            .iter()
            .filter(|(_, r, _)| matches!(r, 0x02 | 0x03))
            .map(|&(t, r, v)| {
                if r == 0x02 {
                    let s = if v & 2 != 0 { "soft reset" } else if v & 1 == 0 { "off" } else if v & 0xC000 == 0xC000 { "on, unmuted" } else { "on, muted" };
                    format!("t={t:.3} 02={v:04X} ({s})")
                } else {
                    let mut tmp = Rda5807::new();
                    tmp.regs[0x03] = v;
                    tmp.regs[0x07] = 0x4212;
                    format!("t={t:.3} 03={v:04X} ({:.3} MHz{})", tmp.tuned_khz() as f64 / 1000.0, if v & 0x10 != 0 { ", tune" } else { "" })
                }
            })
            .collect()
    }
}

/// The address counter wraps from 0x3A to 0x00 [S5 §2.5].
fn next_reg(r: u8) -> u8 {
    if r >= 0x3A { 0 } else { r + 1 }
}

impl I2cDevice for Rda5807 {
    fn select(&mut self, addr: u8) -> bool {
        *self.seen.entry(addr).or_default() += 1;
        if let Some(trace) = &self.diagnostic {
            trace.at_seconds(self.now, "rda_address", || serde_json::json!({
                "address":addr,"ack":matches!(addr & 0xFE, 0x20 | 0x22)
            }));
        }
        let a = addr & 0xFE;
        if a != 0x20 && a != 0x22 {
            return false;
        }
        self.random = a == 0x22;
        self.reading = addr & 1 != 0;
        self.lo = false;
        if !self.reading {
            if self.random {
                self.want_reg = true;
            } else {
                self.ptr = 0x02;
            }
        } else if !self.random {
            self.ptr = 0x0A;
        }
        true
    }

    fn write(&mut self, b: u8) -> bool {
        if self.random && self.want_reg {
            self.ptr = b & 0x3F;
            self.want_reg = false;
            return true;
        }
        if !self.lo {
            self.hi_byte = b;
            self.lo = true;
        } else {
            let v = (self.hi_byte as u16) << 8 | b as u16;
            self.write_reg(self.ptr, v);
            self.ptr = next_reg(self.ptr);
            self.lo = false;
        }
        true
    }

    fn read(&mut self) -> u8 {
        let v = self.status(self.ptr);
        if let Some(trace) = &self.diagnostic {
            trace.at_seconds(self.now, "rda_read_byte", || serde_json::json!({
                "register":self.ptr,"high":!self.lo,"raw":if self.lo { v as u8 } else { (v >> 8) as u8 }
            }));
        }
        if !self.lo {
            self.lo = true;
            (v >> 8) as u8
        } else {
            self.lo = false;
            self.ptr = next_reg(self.ptr);
            v as u8
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wr(d: &mut Rda5807, addr: u8, bytes: &[u8]) {
        assert!(d.select(addr));
        for &b in bytes {
            d.write(b);
        }
        d.stop();
    }

    #[test]
    fn sequential_tune_and_status() {
        let mut d = Rda5807::new();
        d.stations.push(FmStation::parse("98.1:40").unwrap());
        // Stock tune: 02=D2E1 03=(ch<<6)|0x18, ch = (98.1 − 76)/0.1 = 221.
        let r3 = (221u16 << 6) | 0x18;
        wr(&mut d, 0x20, &[0xD2, 0xE1, (r3 >> 8) as u8, r3 as u8]);
        assert_eq!(d.tuned_khz(), 98_100);
        assert!(d.audible());
        d.select(0x21);
        let a = (d.read() as u16) << 8 | d.read() as u16;
        assert_eq!(a & 0x4000, 0, "STC not yet");
        d.now = 0.06;
        d.select(0x21);
        let a = (d.read() as u16) << 8 | d.read() as u16;
        let b = (d.read() as u16) << 8 | d.read() as u16;
        assert_eq!(a, 0x4000 | 221);
        assert_eq!(b >> 9, 40);
        assert!(b & 0x0100 != 0, "FM_TRUE");
        assert_eq!(d.regs[0x03] & 0x10, 0, "TUNE cleared");
    }

    #[test]
    fn random_access() {
        let mut d = Rda5807::new();
        wr(&mut d, 0x22, &[0x05, 0xC3, 0xAD]);
        assert_eq!(d.regs[0x05], 0xC3AD);
        wr(&mut d, 0x22, &[0x05]);
        d.select(0x23);
        assert_eq!(((d.read() as u16) << 8) | d.read() as u16, 0xC3AD);
    }
}
