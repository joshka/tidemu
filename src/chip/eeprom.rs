// SPDX-License-Identifier: MIT OR Apache-2.0
//! AT24C64 EEPROM: the radio's settings, channels and calibration.

use super::i2c::{I2cDevice, I2cLimits};
use std::collections::BTreeMap;

/// AT24C64D at VCC 1.7–5.5 V (400 kHz column): DS20005937D Table 4-3 [S29].
pub const AT24C64_LIMITS: I2cLimits =
    I2cLimits { t_low: 1.3e-6, t_high: 0.6e-6, t_su_sta: 0.6e-6, t_hd_sta: 0.6e-6, t_su_sto: 0.6e-6, t_buf: 1.3e-6, source: "AT24C64D DS20005937 [S29]" };

/// AT24C64: 8 KB, 16-bit word address, 32-byte pages.
pub struct Eeprom {
    pub mem: Vec<u8>,
    addr: u16,
    state: u8, // 0 = expect addr hi, 1 = addr lo, 2 = data
    page_base: u16,
    pub dirty: bool,
    pub writes: BTreeMap<u16, u8>,
    pub trace: bool,
    /// Trace context set by the board before each bus update: (seconds, PC, return addresses
    /// on the stack, innermost first; 0 = none).
    pub ctx: (f64, u16, [u16; 8]),
    /// Emulated time in seconds (set by the board before each bus update).
    pub now: f64,
    /// Self-timed write cycle: data bytes are latched into a page buffer and programmed at STOP; until
    /// `now` passes `busy_until` the part does not acknowledge its address (DS20005937 §7.3 acknowledge
    /// polling; tWR ≤ 5 ms, Table 4-3 [S29]). 0 = no write cycle (the old instant model).
    pub t_wr: f64,
    busy_until: f64,
    page: Vec<(u16, u8)>,
    /// Address bytes NACKed because a write cycle was in progress, and reads/writes started then.
    pub busy_naks: u64,
    /// Write cycles started (STOPs after at least one data byte).
    pub write_cycles: u64,
    /// Write data bytes accepted into the page buffer, including repeated addresses
    /// and bytes discarded before STOP. Excludes device and word addresses.
    pub write_data_bytes: u64,
    /// Failed reads to inject (`eeprom-nack`): start address, from, to (seconds). The read address byte is NACKed.
    pub read_faults: Vec<(u16, f64, f64)>,
}

/// AT24C64D tWR maximum, DS20005937D Table 4-3 [S29].
pub const AT24C64_TWR_MAX: f64 = 5e-3;
/// Default modelled tWR [inferred]. Stock firmware doesn't acknowledge-poll: it waits a fixed time between
/// page writes and retries a NACKed address with no timeout until the watchdog resets it. Measured in
/// emulation (uncalibrated CPU timing), last data byte to next write burst: TD-H3 240625 ~4.0 ms, TD-H8
/// 4829-250905 ~4.5 ms, TD-H8 230830 ~3.1 ms (that one hangs at tWR 3 ms). Stock works on real radios, so
/// the real part finishes inside the shortest of these; 2.5 ms sits under all of them. `--eeprom-twr-ms 5`
/// or `eeprom-twr 5` gives the datasheet worst case.
pub const AT24C64_TWR: f64 = 2.5e-3;

impl Eeprom {
    pub fn new(mem: Vec<u8>) -> Self {
        let mut m = mem;
        m.resize(8192, 0xFF);
        Eeprom {
            mem: m,
            addr: 0,
            state: 0,
            page_base: 0,
            dirty: false,
            writes: BTreeMap::new(),
            trace: false,
            ctx: (0.0, 0, [0; 8]),
            now: 0.0,
            t_wr: AT24C64_TWR,
            busy_until: 0.0,
            page: Vec::new(),
            busy_naks: 0,
            write_cycles: 0,
            write_data_bytes: 0,
            read_faults: Vec::new(),
        }
    }

    pub fn busy(&self) -> bool {
        self.now < self.busy_until
    }
}

impl Eeprom {
    /// "pc=… callers=a<b<c" for traces. Callers are LCALL sites (return address − 3) read from the
    /// top of the stack; they're a heuristic, since pushed registers can sit between frames.
    fn ctx_str(&self) -> String {
        let callers: Vec<String> = self.ctx.2.iter().filter(|&&a| a != 0).map(|a| format!("{:#06X}", a)).collect();
        format!("pc={:#06X} callers={}", self.ctx.1, callers.join("<"))
    }
}

impl I2cDevice for Eeprom {
    fn data_setup_min(&self) -> Option<f64> {
        Some(100e-9) // DS20005937D Table 4-3, tSU.DAT [S29]
    }
    fn select(&mut self, addr: u8) -> bool {
        if addr & 0xFE != 0xA0 {
            return false;
        }
        if addr == 0xA1 && self.read_faults.iter().any(|f| f.0 == self.addr && (f.1..f.2).contains(&self.now)) {
            if self.trace {
                eprintln!("[eeprom] t={:.4} FAIL {:#06X}", self.ctx.0, self.addr);
            }
            return false;
        }
        if self.busy() {
            self.busy_naks += 1;
            if self.trace {
                crate::diag!("[eeprom] t={:.4} NACK {:#04X}: write cycle busy for {:.0} µs more {}", self.ctx.0, addr, (self.busy_until - self.now) * 1e6, self.ctx_str());
            }
            return false;
        }
        self.page.clear();
        if addr & 1 == 0 {
            self.state = 0;
        }
        true
    }
    fn write(&mut self, b: u8) -> bool {
        match self.state {
            0 => { self.addr = ((b as u16) << 8) & 0x1F00; self.state = 1 }
            1 => { self.addr |= b as u16; self.page_base = self.addr & !31; self.state = 2 }
            _ => {
                if self.trace {
                    crate::diag!("[eeprom] t={:.4} W {:#06X} = {:#04X} {}", self.ctx.0, self.addr, b, self.ctx_str());
                }
                // Latched into the page buffer; programmed at STOP (a later byte to the same address wins).
                self.write_data_bytes += 1;
                self.page.retain(|e| e.0 != self.addr);
                self.page.push((self.addr, b));
                self.addr = self.page_base | ((self.addr + 1) & 31);
            }
        }
        true
    }
    fn stop(&mut self) {
        if self.page.is_empty() {
            return;
        }
        for (a, b) in self.page.drain(..) {
            self.mem[a as usize] = b;
            self.writes.insert(a, b);
        }
        self.dirty = true;
        self.write_cycles += 1;
        self.busy_until = self.now + self.t_wr;
    }
    fn read(&mut self) -> u8 {
        let v = self.mem[self.addr as usize];
        if self.trace {
            crate::diag!("[eeprom] t={:.4} R {:#06X} = {:#04X} {}", self.ctx.0, self.addr, v, self.ctx_str());
        }
        self.addr = (self.addr + 1) & 0x1FFF;
        v
    }
}

#[cfg(test)]
mod eeprom_twr_tests {
    use super::*;
    use crate::chip::i2c::I2cBus;

    /// Bit-bang master on an EEPROM bus with `dt` seconds per line change.
    struct M {
        bus: I2cBus<Eeprom>,
        dt: f64,
    }
    impl M {
        fn set(&mut self, scl: bool, sda: bool) {
            self.after(self.dt, scl, sda);
        }
        fn after(&mut self, dt: f64, scl: bool, sda: bool) {
            self.bus.now += dt;
            self.bus.dev.now = self.bus.now;
            self.bus.update(scl, sda);
        }
        fn setup(&self) -> Option<(f64, u64)> {
            self.bus.timing.stats.iter().find(|s| s.0 == "tSU.DAT").map(|&(_, dt, n)| (dt, n))
        }
        fn start(&mut self) {
            self.set(true, true);
            self.set(true, false);
            self.set(false, false);
        }
        fn stop(&mut self) {
            self.set(false, false);
            self.set(true, false);
            self.set(true, true);
        }
        fn bits(&mut self, b: u8) {
            for i in 0..8 {
                let bit = b & (0x80 >> i) != 0;
                self.set(false, bit);
                self.set(true, bit);
                self.set(false, bit);
            }
        }
        /// Clock out a byte; true = ACKed.
        fn byte(&mut self, b: u8) -> bool {
            self.bits(b);
            self.set(false, true);
            self.set(true, true);
            let ack = !self.bus.sda_out();
            self.set(false, true);
            ack
        }
    }

    fn master(dt: f64) -> M {
        let mut bus = I2cBus::new("eeprom", Eeprom::new(vec![0xFF; 8192]));
        bus.limits = Some(AT24C64_LIMITS);
        bus.dev.t_wr = AT24C64_TWR_MAX;
        M { bus, dt }
    }

    #[test]
    fn setup_checks_the_last_master_edge_at_the_address_and_data_bits() {
        for address in [true, false] {
            for ns in [0, 99, 100, 101, 199, 200, 201] {
                let mut m = master(2.5e-6);
                m.start();
                if !address {
                    assert!(m.byte(0xA0));
                }
                m.bus.timing = Default::default();
                // Last transition wins. An unrelated pin update must not shorten setup.
                m.set(false, address);
                m.set(false, !address);
                m.set(false, address);
                let dt = f64::from(ns) / 1e9;
                m.after(dt, true, address);
                m.set(true, address);
                m.set(false, address);
                let (t, n) = m.setup().unwrap();
                assert!((t - dt).abs() < 1e-15);
                assert_eq!(n, u64::from(ns < 100), "{ns} ns");
                assert_eq!(m.bus.timing.pending.len(), usize::from(ns < 200), "{ns} ns");
            }
        }
    }

    #[test]
    fn setup_distinguishes_clock_edges_and_repeated_pin_samples() {
        let mut m = master(2.5e-6);
        m.start();
        m.set(true, true); // change SDA and raise SCL at once
        m.set(false, false); // change SDA on the fall for the next bit
        assert_eq!(m.setup(), Some((0.0, 1)));
        m.bus.timing = Default::default();
        m.set(false, false); // no pin change
        m.after(10e-9, true, false);
        m.set(false, false);
        let (dt, n) = m.setup().unwrap();
        assert!((dt - 2.51e-6).abs() < 1e-15);
        assert_eq!(n, 0);
        m.bus.timing = Default::default();
        m.set(false, false);
        m.set(true, false);
        m.set(false, false);
        assert_eq!(m.setup(), None, "no new data edge");
    }

    #[test]
    fn setup_excludes_the_clock_before_restart_or_stop() {
        for restart in [true, false] {
            let mut m = master(2.5e-6);
            m.start();
            assert!(m.byte(0xA0));
            m.bus.timing = Default::default();
            m.set(false, !restart);
            m.set(false, restart);
            m.after(50e-9, true, restart);
            m.set(true, !restart); // high SCL plus falling SDA for START or rising SDA for STOP
            m.set(false, !restart);
            assert_eq!(m.setup(), None);
        }
    }

    #[test]
    fn setup_excludes_the_chip_ack_and_transmitted_bits_but_checks_the_master_ack() {
        let mut m = master(2.5e-6);
        m.start();
        m.bits(0xA0);
        m.bus.timing = Default::default();
        m.set(false, true); // release a low bit just before clocking the chip's ACK
        m.after(50e-9, true, true);
        m.set(false, true);
        assert_eq!(m.setup(), None);

        for data in [0xAA, 0x55] {
            let mut m = master(2.5e-6);
            m.bus.dev.mem[0] = data;
            m.start();
            assert!(m.byte(0xA1));
            m.bus.timing = Default::default();
            for _ in 0..8 {
                m.set(false, true); // only the chip is changing SDA
                m.after(50e-9, true, true);
                m.set(false, true);
            }
            assert_eq!(m.setup(), None);
            m.set(false, false); // master ACK
            m.after(50e-9, true, false);
            m.set(false, false);
            let (dt, n) = m.setup().unwrap();
            assert!((dt - 50e-9).abs() < 1e-15);
            assert_eq!(n, 1);
        }
    }

    #[test]
    fn write_commits_at_stop_then_nacks_for_twr() {
        let mut m = master(2.5e-6);
        m.start();
        assert!(m.byte(0xA0) && m.byte(0x01) && m.byte(0x20) && m.byte(0x5A));
        assert_eq!(m.bus.dev.write_data_bytes, 1);
        assert_eq!(m.bus.dev.mem[0x0120], 0xFF, "not programmed before STOP");
        m.stop();
        assert_eq!(m.bus.dev.mem[0x0120], 0x5A);
        // Acknowledge polling: NACK while the write cycle runs, ACK once tWR has passed.
        m.start();
        assert!(!m.byte(0xA0));
        m.stop();
        assert_eq!(m.bus.dev.busy_naks, 1);
        m.bus.now += AT24C64_TWR_MAX;
        m.start();
        assert!(m.byte(0xA0));
        m.stop();
        assert_eq!(m.bus.dev.write_data_bytes, 1);
        assert!(m.bus.timing.pending.is_empty(), "2.5 µs edges meet the AT24C64 minimums");
    }

    #[test]
    fn repeated_start_abandons_the_page() {
        let mut m = master(2.5e-6);
        m.start();
        assert!(m.byte(0xA0) && m.byte(0x00) && m.byte(0x10) && m.byte(0x11));
        m.start(); // no STOP: the AT24C64 discards the buffered byte
        assert!(m.byte(0xA0));
        m.stop();
        assert_eq!(m.bus.dev.mem[0x0010], 0xFF);
        assert_eq!(m.bus.dev.write_cycles, 0);
        assert_eq!(m.bus.dev.write_data_bytes, 1);
    }

    #[test]
    fn random_read_only_clocks_addresses_and_read_data() {
        let mut m = master(2.5e-6);
        m.bus.dev.mem[0x1234] = 0x5A;
        m.start();
        assert!(m.byte(0xA0) && m.byte(0x12) && m.byte(0x34));
        m.start();
        assert!(m.byte(0xA1));
        m.bus.timing = Default::default();
        let mut data = 0u8;
        for _ in 0..8 {
            m.set(true, true);
            data = (data << 1) | u8::from(m.bus.sda_out());
            m.set(false, true);
        }
        m.set(true, true); // NACK
        m.set(false, true);
        m.stop();
        assert_eq!(data, 0x5A);
        assert_eq!(m.setup(), None, "master stayed released for the read and NACK");
        assert_eq!(m.bus.dev.write_data_bytes, 0);
        assert_eq!(m.bus.dev.write_cycles, 0);
    }

    #[test]
    fn every_data_byte_counts_even_after_page_wrap_and_with_unchanged_memory() {
        let mut m = master(2.5e-6);
        m.start();
        assert!(m.byte(0xA0) && m.byte(0) && m.byte(0));
        for _ in 0..33 {
            assert!(m.byte(0xFF));
        }
        m.stop();
        assert_eq!(m.bus.dev.write_data_bytes, 33);
        assert_eq!(m.bus.dev.writes.len(), 32);
        assert_eq!(m.bus.dev.write_cycles, 1);
        assert!(m.bus.dev.mem.iter().all(|&b| b == 0xFF));
    }

    #[test]
    fn fast_clock_is_reported() {
        let mut m = master(0.25e-6); // 2 MHz-ish edges: below tLOW 1.3 µs and tHIGH 0.6 µs
        m.start();
        m.byte(0xA0);
        m.stop();
        let names: Vec<&str> = m.bus.timing.pending.iter().map(|p| p.0).collect();
        assert!(names.contains(&"tLOW") && names.contains(&"tHIGH"), "{names:?}");
    }
}
