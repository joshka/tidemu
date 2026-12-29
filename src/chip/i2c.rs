// SPDX-License-Identifier: MIT OR Apache-2.0
//! A bit-level I²C bus: the firmware wiggles SCL and SDA, a device answers, and edge times are checked
//! against datasheet limits.

use std::collections::BTreeMap;

/// What an I²C slave does with bytes. `addr` is the 8-bit bus address with R/W in bit 0.
pub trait I2cDevice {
    /// Return true to ACK an address byte.
    fn select(&mut self, addr: u8) -> bool;
    /// A byte written by the master after the address. Return true to ACK.
    fn write(&mut self, b: u8) -> bool;
    /// The next byte to send to the master.
    fn read(&mut self) -> u8;
    fn stop(&mut self) {}
    /// After a written byte's ACK clock, start transmitting (BK1080: R/W lives in the control byte, with no
    /// repeated START).
    fn read_after_write(&self) -> bool {
        false
    }
    /// Minimum setup time in seconds for data sent by the master, if documented.
    fn data_setup_min(&self) -> Option<f64> {
        None
    }
}

#[derive(PartialEq, Clone, Copy, Debug)]
enum I2cMode {
    Idle,
    Addr,
    Rx,
    Tx,
    /// Not addressed, or master NACKed: wait for stop/start.
    Wait,
}

/// Datasheet minimum bus timings in seconds, checked against the master's edges (`I2cBus::limits`).
#[derive(Clone, Copy, Debug)]
pub struct I2cLimits {
    pub t_low: f64,
    pub t_high: f64,
    pub t_su_sta: f64,
    pub t_hd_sta: f64,
    pub t_su_sto: f64,
    pub t_buf: f64,
    /// Source cited in the notes.
    pub source: &'static str,
}

/// Shortest interval of each kind seen on a bus, and how often each datasheet minimum was broken.
#[derive(Clone, Debug, Default)]
pub struct I2cTiming {
    /// (name, shortest seen in s, violations); names: tLOW tHIGH tSU.DAT tSU.STA tHD.STA tSU.STO tBUF.
    pub stats: Vec<(&'static str, f64, u64)>,
    /// New violations not yet reported (name, seen s, limit s); the board turns them into notes.
    pub pending: Vec<(&'static str, f64, f64)>,
}

/// Bus timings closer than this factor to a datasheet minimum are noted too. The instruction times are from one radio at
/// room temperature (`clocks.rs`), and slow edges aren't modelled.
pub const MARGIN: f64 = 2.0;

impl I2cTiming {
    fn check(&mut self, name: &'static str, dt: f64, limit: Option<f64>) {
        let e = match self.stats.iter_mut().find(|e| e.0 == name) {
            Some(e) => e,
            None => {
                self.stats.push((name, f64::INFINITY, 0));
                self.stats.last_mut().unwrap()
            }
        };
        let prev = e.1;
        if dt < e.1 {
            e.1 = dt;
        }
        if let Some(l) = limit {
            if dt >= l && dt < MARGIN * l && prev >= MARGIN * l {
                self.pending.push((name, dt, l));
            }
            if dt < l {
                if e.2 == 0 {
                    self.pending.push((name, dt, l));
                }
                e.2 += 1;
            }
        }
    }
}

/// Bit-level I²C slave state machine. Feed it SCL/SDA levels as the master's pins change.
pub struct I2cBus<D: I2cDevice> {
    pub dev: D,
    mode: I2cMode,
    bit: u8,
    shift: u8,
    scl: bool,
    sda: bool,
    /// Our open-drain output: true = pulling SDA low.
    pull: bool,
    ack_pending: bool,
    pub log: bool,
    pub name: &'static str,
    /// Emulated time in seconds, set by the board before each `update`.
    pub now: f64,
    /// Datasheet minimums to check, if the device has them.
    pub limits: Option<I2cLimits>,
    pub timing: I2cTiming,
    /// Time of the last SCL rise, SCL fall, START and STOP (None until seen).
    t_rise: Option<f64>,
    t_fall: Option<f64>,
    t_start: Option<f64>,
    t_stop: Option<f64>,
    /// Master SDA before this device's pull-down, its last change during SCL low,
    /// and a provisional setup interval for the current high phase.
    master_sda: bool,
    t_master_sda: Option<f64>,
    pending_setup: Option<f64>,
}

impl<D: I2cDevice> I2cBus<D> {
    pub fn new(name: &'static str, dev: D) -> Self {
        I2cBus {
            dev,
            mode: I2cMode::Idle,
            bit: 0,
            shift: 0,
            scl: true,
            sda: true,
            pull: false,
            ack_pending: false,
            log: false,
            name,
            now: 0.0,
            limits: None,
            timing: I2cTiming::default(),
            t_rise: None,
            t_fall: None,
            t_start: None,
            t_stop: None,
            master_sda: true,
            t_master_sda: None,
            pending_setup: None,
        }
    }

    /// Seed the idle level before power-on. A low initial SDA isn't a falling edge (START).
    pub(crate) fn set_initial_sda(&mut self, high: bool) {
        self.sda = high;
    }

    /// Our contribution to the wired-AND SDA line.
    pub fn sda_out(&self) -> bool {
        !self.pull
    }

    /// Check only master-driven bits. The rise before a repeated START or STOP looks
    /// like a data clock until SDA changes while SCL is high, so wait for the fall.
    fn data_setup(&mut self, scl: bool, sda_master: bool, start_or_stop: bool, min: f64) {
        if self.master_sda != sda_master && (!self.scl || !scl) {
            self.t_master_sda = Some(self.now); // simultaneous SDA change and SCL rise gives zero
        }
        self.master_sda = sda_master;
        if start_or_stop {
            self.pending_setup = None;
        } else if scl && !self.scl {
            let changed = self.t_master_sda.take();
            let master_bit = match self.mode {
                I2cMode::Addr | I2cMode::Rx => self.bit < 8, // address or data, excluding slave ACK
                I2cMode::Tx => self.bit == 8, // master ACK/NACK after reading a byte
                _ => false,
            };
            if master_bit {
                self.pending_setup = changed.map(|t| {
                    // Subtracting timestamps exactly on a threshold can round down.
                    [min, MARGIN * min].into_iter().find(|dt| self.now == t + dt).unwrap_or(self.now - t)
                });
            }
        } else if !scl && self.scl {
            if let Some(dt) = self.pending_setup.take() {
                self.timing.check("tSU.DAT", dt, self.limits.map(|_| min));
            }
        }
    }

    /// SDA includes the master, passive bias and other devices. Add this device's pull here.
    pub fn update(&mut self, scl: bool, sda_master: bool) {
        let sda = sda_master && !self.pull;
        let lim = self.limits;
        let since = |t: Option<f64>, now: f64| t.map(|t| now - t);
        let start_or_stop = scl && self.scl && sda != self.sda;
        if let Some(min) = self.dev.data_setup_min() {
            self.data_setup(scl, sda_master, start_or_stop, min);
        }
        if start_or_stop {
            // SDA change while SCL high: start or stop.
            if !sda {
                // START: SCL high since t_rise (tSU.STA for a repeated start), bus free since STOP (tBUF).
                if let Some(dt) = since(self.t_rise, self.now) {
                    if self.mode != I2cMode::Idle {
                        self.timing.check("tSU.STA", dt, lim.map(|l| l.t_su_sta));
                    }
                }
                if self.mode == I2cMode::Idle {
                    if let Some(dt) = since(self.t_stop, self.now) {
                        self.timing.check("tBUF", dt, lim.map(|l| l.t_buf));
                    }
                }
                self.t_start = Some(self.now);
                self.mode = I2cMode::Addr;
                self.bit = 0;
                self.shift = 0;
                self.pull = false;
                self.ack_pending = false;
            } else {
                if let Some(dt) = since(self.t_rise, self.now) {
                    self.timing.check("tSU.STO", dt, lim.map(|l| l.t_su_sto));
                }
                self.t_stop = Some(self.now);
                if self.mode != I2cMode::Idle {
                    self.dev.stop();
                }
                self.mode = I2cMode::Idle;
                self.pull = false;
            }
            self.sda = sda;
            self.scl = scl;
            return;
        }
        let rise = scl && !self.scl;
        let fall = !scl && self.scl;
        if rise {
            if let Some(dt) = since(self.t_fall, self.now) {
                self.timing.check("tLOW", dt, lim.map(|l| l.t_low));
            }
            self.t_rise = Some(self.now);
        } else if fall {
            // First fall after START: tHD.STA; otherwise the clock high time.
            match (self.t_start, self.t_rise) {
                (Some(ts), Some(tr)) if ts >= tr => self.timing.check("tHD.STA", self.now - ts, lim.map(|l| l.t_hd_sta)),
                (_, Some(tr)) => self.timing.check("tHIGH", self.now - tr, lim.map(|l| l.t_high)),
                _ => {}
            }
            self.t_fall = Some(self.now);
        }
        self.scl = scl;
        self.sda = sda;
        if rise {
            match self.mode {
                I2cMode::Addr | I2cMode::Rx if self.bit < 8 => {
                    self.shift = (self.shift << 1) | sda as u8;
                    self.bit += 1;
                }
                I2cMode::Tx if self.bit < 8 => self.bit += 1,
                I2cMode::Tx if self.bit == 8 => {
                    // Master's ACK (low) or NACK (high).
                    if sda_master {
                        self.mode = I2cMode::Wait;
                    }
                    self.bit = 9;
                }
                _ => {
                    if self.bit == 8 {
                        self.bit = 9; // ACK clock
                    }
                }
            }
        } else if fall {
            match self.mode {
                I2cMode::Addr | I2cMode::Rx if self.bit == 8 && !self.ack_pending => {
                    let b = self.shift;
                    let ack = if self.mode == I2cMode::Addr {
                        let ok = self.dev.select(b);
                        if self.log {
                            crate::diag!("[i2c {}] start addr {:#04X} {}", self.name, b, if ok { "ACK" } else { "NACK" });
                        }
                        ok
                    } else {
                        self.dev.write(b)
                    };
                    self.pull = ack;
                    self.ack_pending = true;
                    if !ack {
                        self.mode = I2cMode::Wait;
                    }
                }
                I2cMode::Addr | I2cMode::Rx if self.bit == 9 => {
                    self.pull = false;
                    self.ack_pending = false;
                    self.bit = 0;
                    let read = self.last_addr_read();
                    self.shift = 0;
                    if self.mode == I2cMode::Addr {
                        // R/W was the last address bit; select() already saw it.
                        self.mode = if read { I2cMode::Tx } else { I2cMode::Rx };
                        if self.mode == I2cMode::Tx {
                            self.load_tx();
                        }
                    } else if self.dev.read_after_write() {
                        self.mode = I2cMode::Tx;
                        self.load_tx();
                    }
                }
                I2cMode::Tx if self.bit < 8 => {
                    self.pull = self.shift & (0x80 >> self.bit) == 0;
                }
                I2cMode::Tx if self.bit == 9 => {
                    self.load_tx();
                }
                I2cMode::Tx if self.bit == 8 => {
                    self.pull = false; // release for master's ACK
                }
                I2cMode::Wait => self.pull = false,
                _ => {}
            }
        }
    }

    fn last_addr_read(&self) -> bool {
        self.shift & 1 != 0
    }

    fn load_tx(&mut self) {
        self.shift = self.dev.read();
        self.bit = 0;
        self.pull = self.shift & 0x80 == 0;
    }
}

/// Stand-in for devices we don't model (U4): ACKs the listed addresses, reads 0.
pub struct I2cStub {
    pub addrs: Vec<u8>,
    pub seen: BTreeMap<u8, u32>,
}
impl I2cDevice for I2cStub {
    fn select(&mut self, addr: u8) -> bool {
        *self.seen.entry(addr).or_default() += 1;
        self.addrs.contains(&(addr & 0xFE))
    }
    fn write(&mut self, _b: u8) -> bool {
        true
    }
    fn read(&mut self) -> u8 {
        0
    }
}
