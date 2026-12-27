// SPDX-License-Identifier: MIT OR Apache-2.0
//! A rolling record of what you did, what the chip offered and what the firmware did.
use tidemu::board::Machine;
use std::collections::{HashMap, VecDeque};

/// Seconds of history kept.
pub const KEEP: f64 = 60.0;

/// The receiver as the model sees it, recorded when anything changes.
#[derive(Clone, Copy, PartialEq)]
pub struct Level {
    pub t: f64,
    pub hz: u64,
    /// Where the receiver really is, if a retune without restarting receive left it behind.
    pub stuck_hz: Option<u64>,
    /// Level the model settles to, before the settling delay.
    pub dbm: f64,
    pub injected: Option<f64>,
    pub squelch: bool,
    pub audio: bool,
}

#[derive(Clone, Copy)]
pub struct Access {
    pub t: f64,
    pub reg: u8,
    pub value: u16,
    pub read: bool,
}

/// A register value that differs from the last one seen in the same direction.
#[derive(Clone)]
pub struct Change {
    pub t: f64,
    pub reg: u8,
    pub value: u16,
    pub previous: Option<u16>,
    pub read: bool,
    /// Identical accesses that followed.
    pub repeats: u32,
    pub since_tune: Option<f64>,
}

pub struct KeySpan {
    pub label: &'static str,
    pub down: f64,
    pub up: Option<f64>,
}

#[derive(Default)]
pub struct Trace {
    pub now: f64,
    pub levels: VecDeque<Level>,
    pub accesses: VecDeque<Access>,
    pub changes: VecDeque<Change>,
    dropped: usize,
    latest: HashMap<(u8, bool), usize>,
    /// (time, pixels written in that millisecond)
    pub lcd: VecDeque<(f64, u32)>,
    pub keys: VecDeque<KeySpan>,
    pub tunes: VecDeque<f64>,
    lcd_pixels: Option<u64>,
}

impl Trace {
    /// Record one emulated millisecond, draining the model's access logs.
    pub fn sample(&mut self, m: &mut Machine, injected: Option<f64>) {
        let t = m.board.secs();
        self.now = t;
        let bk = &mut m.board.bk;
        bk.log.clear();
        let mut batch: Vec<Access> = Vec::new();
        for (read, list) in [(true, &mut bk.timed_reads), (false, &mut bk.timed_writes)] {
            batch.extend(list.drain(..).map(|(t, reg, value)| Access { t, reg, value, read }));
        }
        batch.sort_by(|a, b| a.t.total_cmp(&b.t));
        for access in batch {
            self.access(access);
        }
        let level = Level {
            t,
            hz: m.board.tuned_hz(),
            stuck_hz: Some(m.board.bk.receiver_hz()).filter(|&hz| m.board.bk.rx_on() && hz != m.board.tuned_hz() && self.tunes.back().is_some_and(|tune| t - tune > 0.02)),
            dbm: m.board.rf_dbm(),
            injected,
            squelch: m.board.bk.squelch_open(),
            audio: m.board.audio.audible(t),
        };
        let same = self
            .levels
            .back()
            .is_some_and(|last| Level { t, ..*last } == level);
        if !same {
            self.levels.push_back(level);
        }
        let pixels = m.board.lcd.pixels;
        if let Some(before) = self.lcd_pixels.replace(pixels)
            && pixels > before
        {
            self.lcd.push_back((t, (pixels - before) as u32));
        }
        self.trim(t - KEEP);
    }

    fn access(&mut self, a: Access) {
        if !a.read && matches!(a.reg, 0x38 | 0x39) {
            self.tunes.push_back(a.t);
        }
        self.accesses.push_back(a);
        let id = (a.reg, a.read);
        let seen = self.latest.get(&id).and_then(|i| i.checked_sub(self.dropped));
        let previous = match seen.and_then(|i| self.changes.get_mut(i)) {
            Some(change) if change.value == a.value => {
                change.repeats += 1;
                return;
            }
            Some(change) => Some(change.value),
            None => None,
        };
        self.latest.insert(id, self.dropped + self.changes.len());
        self.changes.push_back(Change {
            t: a.t,
            reg: a.reg,
            value: a.value,
            previous,
            read: a.read,
            repeats: 0,
            since_tune: self.tunes.back().map(|tune| a.t - tune),
        });
    }

    fn trim(&mut self, oldest: f64) {
        while self.accesses.front().is_some_and(|a| a.t < oldest) {
            self.accesses.pop_front();
        }
        while self.lcd.front().is_some_and(|l| l.0 < oldest) {
            self.lcd.pop_front();
        }
        while self.tunes.len() > 1 && self.tunes[1] < oldest {
            self.tunes.pop_front();
        }
        while self.levels.len() > 1 && self.levels[1].t < oldest {
            self.levels.pop_front();
        }
        while self.keys.front().is_some_and(|k| k.up.is_some_and(|up| up < oldest)) {
            self.keys.pop_front();
        }
        while self.changes.len() > 4000 {
            self.changes.pop_front();
            self.dropped += 1;
        }
    }

    pub fn key_down(&mut self, label: &'static str) {
        self.keys.push_back(KeySpan { label, down: self.now, up: None });
    }

    pub fn key_up(&mut self, label: &str) {
        let now = self.now;
        for key in self.keys.iter_mut().filter(|k| k.label == label && k.up.is_none()) {
            key.up = Some(now);
        }
    }

    /// The receiver state in force at `t`.
    pub fn level_at(&self, t: f64) -> Option<&Level> {
        self.levels.get(self.levels.partition_point(|l| l.t <= t).checked_sub(1)?)
    }

    /// Accesses in `[from, to]`.
    pub fn between(&self, from: f64, to: f64) -> impl Iterator<Item = &Access> {
        let a = self.accesses.partition_point(|x| x.t < from);
        let b = self.accesses.partition_point(|x| x.t <= to);
        self.accesses.range(a..b.max(a))
    }

    pub fn last_read(&self, reg: u8, t: f64) -> Option<&Access> {
        let end = self.accesses.partition_point(|x| x.t <= t);
        self.accesses.range(..end).rev().take(20_000).find(|a| a.reg == reg && a.read)
    }
}

/// REG_67 counts to dBm, from Beken's application note.
pub fn rssi_dbm(raw: u16) -> f64 {
    f64::from(raw & 0x1FF) / 2.0 - 160.0
}

pub fn dbm(level: f64) -> String {
    format!("{level:.0} dBm").replace('-', "−")
}

/// Short names for the registers whose purpose is known.
pub fn register_name(reg: u8) -> &'static str {
    match reg {
        0x00 => "Soft reset",
        0x02 => "Interrupt flags",
        0x07 | 0x08 => "CTCSS / DCS code",
        0x09 => "Tone coefficients",
        0x0B => "DTMF code",
        0x0C => "Status",
        0x0D | 0x0E => "Frequency counter",
        0x10..=0x14 => "RX gain table",
        0x24 => "DTMF detector",
        0x28 => "RX expander",
        0x29 => "TX compressor",
        0x30 => "Block enables",
        0x31 => "Compander / VOX",
        0x32 => "Frequency scan",
        0x33 => "GPIO outputs",
        0x34 | 0x35 => "GPIO types",
        0x36 => "PA bias",
        0x37 => "Supplies",
        0x38 => "Frequency, low",
        0x39 => "Frequency, high",
        0x3D => "IF select",
        0x3F => "Interrupt mask",
        0x40 => "TX deviation",
        0x43 => "Bandwidth",
        0x46 | 0x79 => "VOX threshold",
        0x47 => "Audio output",
        0x48 => "Audio level",
        0x49 => "AGC thresholds",
        0x4D | 0x4E => "Squelch, glitch",
        0x4F => "Squelch, noise",
        0x51 => "Sub-tone enable",
        0x52 => "CTCSS tail",
        0x58..=0x5F => "FSK modem",
        0x65 => "Noise",
        0x67 => "RSSI",
        0x68..=0x6A => "Sub-tone detect",
        0x70 => "Tone enable",
        0x71 | 0x72 => "Tone frequency",
        0x73 => "AFC",
        0x78 => "Squelch, RSSI",
        0x7B => "RSSI table",
        0x7D => "Mic gain",
        0x7E => "AGC / DC filters",
        _ => "",
    }
}

/// What a value means, where that's known.
pub fn meaning(reg: u8, value: u16, read: bool) -> String {
    match (reg, read) {
        (0x67, true) => dbm(rssi_dbm(value)),
        (0x65, true) => format!("{}", value & 0x7F),
        (0x0C, true) => {
            let squelch = if value & 2 != 0 { "Squelch open" } else { "Squelch closed" };
            if value & 1 != 0 { format!("{squelch}, IRQ") } else { squelch.into() }
        }
        (0x30, false) => match value {
            0 => "All off".into(),
            0xBFF1 => "Receive".into(),
            0xC1FE => "Transmit".into(),
            _ => String::new(),
        },
        (0x47, false) => match value >> 8 & 0xF {
            0 => "Mute".into(),
            1 => "FM".into(),
            3 => "Tone".into(),
            5 => "USB".into(),
            7 => "AM".into(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}
