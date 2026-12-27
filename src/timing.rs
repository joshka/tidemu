// SPDX-License-Identifier: MIT OR Apache-2.0
//! `--timing PC`: main-loop and interrupt timing from the per-step loop . Measured in
//! system clocks (board::FSYS), reported in µs.
//! Everything counts from the first time EA is set (boot runs with interrupts off).
//! - main-loop pass: gaps between hits of PC (the loop top), worst and mean;
//! - the longest window with EA (IE bit 7) clear outside interrupt handlers, and where it began;
//! - the longest run of each interrupt handler, from its vector to RETI;
//! - a latency bound for an interrupt: longest EA=0 window + longest handler + one instruction.

use std::collections::BTreeMap;

#[derive(Default)]
pub struct Timing {
    pub loop_pc: u16,
    last_hit: Option<u64>,
    passes: u64,
    sum: u64,
    worst: u64,
    worst_at: u64,
    ea_off_since: Option<(u64, u16)>,
    ea_worst: (u64, u16, u64), // length, PC, start time
    isr: Vec<(u16, u64)>, // vector, start time; nested handlers stack
    isr_worst: BTreeMap<u16, u64>,
    max_instr: u64,
    armed: bool, // statistics start once EA is first set (boot runs with EA=0)
    long: Vec<(u64, u64)>, // passes over 10 ms: end time, length (printed with TIDEMU_TIMING_LONG=1)
}

impl Timing {
    pub fn new(loop_pc: u16) -> Self {
        Timing { loop_pc, ..Default::default() }
    }

    /// Call after each step with the PC it started at, the clocks before and after, the PC it
    /// left, IE, and the interrupt nesting depth before and after.
    #[allow(clippy::too_many_arguments)]
    pub fn step(&mut self, pc: u16, t0: u64, t1: u64, next_pc: u16, ie: u8, depth0: usize, depth1: usize) {
        if !self.armed {
            if ie & 0x80 == 0 {
                return;
            }
            self.armed = true;
        }
        if depth1 == depth0 {
            self.max_instr = self.max_instr.max(t1 - t0);
        }
        if depth1 > depth0 {
            self.isr.push((next_pc, t1)); // vector taken: the next PC is the vector
        } else if depth1 < depth0 {
            if let Some((v, s)) = self.isr.pop() {
                let e = self.isr_worst.entry(v).or_default();
                *e = (*e).max(t1 - s);
            }
        }
        if depth1 == 0 {
            let ea = ie & 0x80 != 0;
            match (ea, self.ea_off_since) {
                (false, None) => self.ea_off_since = Some((t1, pc)),
                (true, Some((s, at))) => {
                    if t1 - s > self.ea_worst.0 {
                        self.ea_worst = (t1 - s, at, s);
                    }
                    self.ea_off_since = None;
                }
                _ => {}
            }
        }
        if next_pc == self.loop_pc && depth1 == 0 {
            if let Some(l) = self.last_hit {
                let g = t1 - l;
                self.passes += 1;
                self.sum += g;
                if g > crate::board::FSYS / 100 {
                    self.long.push((t1, g));
                }
                if g > self.worst {
                    self.worst = g;
                    self.worst_at = t1;
                }
            }
            self.last_hit = Some(t1);
        }
    }

    pub fn report(&self, fsys: u64) -> String {
        let us = |c: u64| c as f64 * 1e6 / fsys as f64;
        let mut s = String::new();
        if std::env::var_os("TIDEMU_TIMING_LONG").is_some() {
            for (end, g) in &self.long {
                s += &format!("timing: long pass {:.1} ms ending t={:.3} s\n", us(*g) / 1000.0, *end as f64 / fsys as f64);
            }
        }
        s += &format!(
            "timing: main-loop pass (PC {:04X}): {} passes, mean {:.1} us, worst {:.1} us at t={:.3} s\n",
            self.loop_pc,
            self.passes,
            self.sum.checked_div(self.passes).map_or(0.0, us),
            us(self.worst),
            self.worst_at as f64 / fsys as f64
        );
        s += &format!(
            "timing: longest EA=0 window outside handlers: {:.1} us, from PC {:04X} at t={:.3} s\n",
            us(self.ea_worst.0),
            self.ea_worst.1,
            self.ea_worst.2 as f64 / fsys as f64
        );
        let mut isr_max = 0;
        for (v, c) in &self.isr_worst {
            s += &format!("timing: handler {v:04X}: longest {:.1} us\n", us(*c));
            isr_max = isr_max.max(*c);
        }
        s += &format!(
            "timing: interrupt latency bound: {:.1} us (EA=0 window + longest handler + longest instruction {:.2} us)\n",
            us(self.ea_worst.0 + isr_max + self.max_instr),
            us(self.max_instr)
        );
        s
    }
}
