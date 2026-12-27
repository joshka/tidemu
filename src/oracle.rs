// SPDX-License-Identifier: MIT OR Apache-2.0
//! NicFW remote-mode oracle: turn remote mode on over
//! UART1, parse the mirrored draw records, and check each filled rectangle against the
//! emulated glass a few ms after it arrives.

use crate::board::{Board, FSYS};

#[derive(Debug, Clone)]
pub enum Record {
    Text { font: u8, x: u8, y: u8, fg: [u8; 2], bg: [u8; 2], text: String },
    Fill { x: u8, y: u8, w: u8, h: u8, c: [u8; 2] },
    Symbol { id: u8, x: u8, y: u8, fg: [u8; 2], bg: [u8; 2] },
    SMeter { y: u8 },
    Led(u8),
    Ack(u8),
    Unknown(u8),
}

pub struct Oracle {
    start: f64,
    started: bool,
    last_keepalive: f64,
    pos: usize,
    pending: Vec<(u64, Record)>,
    pub records: Vec<Record>,
    /// Per fill: pixels matching with colour bytes read hi-lo, lo-hi, and total.
    pub fill_px: [u64; 3],
    pub fills_ok: [u32; 2],
    pub fills: u32,
    pub mismatches: Vec<String>,
}

impl Oracle {
    pub fn new(start: f64) -> Self {
        Oracle { start, started: false, last_keepalive: 0.0, pos: 0, pending: Vec::new(), records: Vec::new(), fill_px: [0; 3], fills_ok: [0; 2], fills: 0, mismatches: Vec::new() }
    }

    pub fn poll(&mut self, b: &mut Board) {
        let t = b.secs();
        if !self.started {
            if t >= self.start {
                b.uart1.rx.push_back(0x4A);
                self.started = true;
                self.last_keepalive = t;
                self.pos = b.uart1.tx.len();
            }
            return;
        }
        // Remote mode expires 10 s after 4A or the last key; re-send 4A every 5 s.
        if t - self.last_keepalive > 5.0 {
            b.uart1.rx.push_back(0x4A);
            self.last_keepalive = t;
        }
        // A fill is checked when the next draw record starts: NicFW sends each record before
        // drawing it, so by then the fill is on the glass and nothing has overwritten it yet.
        while let Some((rec, n)) = parse(&b.uart1.tx[self.pos..]) {
            self.pos += n;
            let draw = matches!(rec, Record::Fill { .. } | Record::Text { .. } | Record::Symbol { .. });
            if draw {
                for (_, r) in std::mem::take(&mut self.pending) {
                    self.check(b, &r);
                }
            }
            if let Record::Fill { .. } = rec {
                self.pending.push((b.tsys, rec.clone()));
            }
            self.records.push(rec);
        }
        // Or after 50 ms with no further record.
        if self.pending.first().is_some_and(|p| b.tsys - p.0 > FSYS / 20) {
            for (_, r) in std::mem::take(&mut self.pending) {
                self.check(b, &r);
            }
        }
    }

    fn check(&mut self, b: &Board, r: &Record) {
        let Record::Fill { x, y, w, h, c } = *r else { return };
        let glass = b.lcd.glass_565();
        let want = [u16::from_be_bytes(c), u16::from_le_bytes(c)];
        let mut hit = [0u64; 2];
        let mut n = 0u64;
        for yy in y as usize..(y as usize + h as usize).min(128) {
            for xx in x as usize..(x as usize + w as usize).min(128) {
                let px = glass[yy * 128 + xx];
                n += 1;
                for k in 0..2 {
                    if px == want[k] {
                        hit[k] += 1;
                    }
                }
            }
        }
        self.fills += 1;
        self.fill_px[0] += hit[0];
        self.fill_px[1] += hit[1];
        self.fill_px[2] += n;
        for k in 0..2 {
            if n > 0 && hit[k] * 10 >= n * 9 {
                self.fills_ok[k] += 1;
            }
        }
        if n > 0 && hit[1] * 10 < n * 9 && self.mismatches.len() < 20 {
            self.mismatches.push(format!("t={:.3}s fill x={x} y={y} w={w} h={h} c={:04X} (LSB first): {}/{} px match", b.secs(), want[1], hit[1], n));
        }
    }
}

/// Parse one record (plus its trailing 00) from the radio's byte stream.
pub fn parse(s: &[u8]) -> Option<(Record, usize)> {
    let first = *s.first()?;
    let need = |n: usize| if s.len() >= n { Some(()) } else { None };
    Some(match first {
        0x64 => {
            need(8)?;
            let end = s[8..].iter().position(|&c| c == 0)? + 8;
            need(end + 2)?;
            let text = String::from_utf8_lossy(&s[8..end]).into_owned();
            (Record::Text { font: s[1], x: s[2], y: s[3], fg: [s[4], s[5]], bg: [s[6], s[7]], text }, end + 2)
        }
        0x65 => {
            need(8)?;
            (Record::Fill { x: s[1], y: s[2], w: s[3], h: s[4], c: [s[5], s[6]] }, 8)
        }
        0x66 => {
            need(9)?;
            (Record::Symbol { id: s[1], x: s[2], y: s[3], fg: [s[4], s[5]], bg: [s[6], s[7]] }, 9)
        }
        0x69 => {
            need(3)?;
            (Record::SMeter { y: s[1] }, 3)
        }
        0x70..=0x7F => {
            need(2)?;
            (Record::Led(first & 0x0F), 2)
        }
        0x4A | 0x4B | 0x00 => (Record::Ack(first), 1),
        _ => (Record::Unknown(first), 1),
    })
}
