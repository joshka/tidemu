// SPDX-License-Identifier: MIT OR Apache-2.0
//! Audio path observer: which sources feed the AUDIO net, whether the amp is on,
//! and the P4.6 BEEP square wave. Nothing here produces sound; it derives state for Status, the report
//! and scenarios.
//!
//! Sources [schematic]: BK4819 EARO, RDA5807 LOUT, U4 voice,
//! MCU P4.6 BEEP, all into one net, then the volume pot, then the TDA2822L amp powered by P4.3.
//! - BK4819 AF out: REG_30 bit 9 (AF DAC enable) [C4 eg bk4819-regs.h:233] and REG_47[11:8] AF type ≠ 0
//!   (0 = mute) [C4 eg bk4819.h:25–42, bk4819.c:783 `BK4819_SetAF`].
//! - RDA5807 out: ENABLE ∧ DHIZ ∧ DMUTE (rda5807.rs, [S5]).
//! - BEEP: P4.6 toggling within the last BEEP_GAP_SECS.
//!
//! "Speaker audible" = amp on ∧ at least one source active [inferred: the amp is the only path to the speaker].
//! U4 voice output isn't modelled as a source (no busy line).

/// A P4.6 burst ends after this long without an edge [our default; stock's key beep half-period is ~0.4 ms].
pub const BEEP_GAP_SECS: f64 = 0.005;

#[derive(Clone, Debug, PartialEq)]
pub struct Beep {
    pub t: f64,
    pub secs: f64,
    /// Full cycles per second: edges / 2 / duration.
    pub hz: f64,
    pub edges: u32,
}

#[derive(Default, Clone, Copy, PartialEq, Debug)]
pub struct AudioInputs {
    pub amp: bool,
    pub beep_pin: bool,
    pub bk47: u16,
    pub bk30: u16,
    pub rda_audible: bool,
}

impl AudioInputs {
    pub fn bk_af(&self) -> bool {
        self.bk30 & 0x0200 != 0 && (self.bk47 >> 8) & 0x0F != 0
    }
}

#[derive(Default)]
pub struct AudioMonitor {
    /// Print each change (`--trace-audio`).
    pub trace: bool,
    last: Option<AudioInputs>,
    /// Ordered log of changes: (time, text). Kept always; small.
    pub log: Vec<(f64, String)>,
    pub beeps: Vec<Beep>,
    burst: Option<(f64, f64, u32)>, // start, last edge, edges
    last_edge: f64,
}

impl AudioMonitor {
    pub fn beeping(&self, now: f64) -> bool {
        self.burst.is_some() && now - self.last_edge < BEEP_GAP_SECS
    }

    /// Speaker audible right now.
    pub fn audible(&self, now: f64) -> bool {
        let Some(i) = self.last else { return false };
        i.amp && (i.bk_af() || i.rda_audible || self.beeping(now))
    }

    /// Active sources by name ("bk4819", "rda5807", "beep").
    pub fn sources(&self, now: f64) -> Vec<&'static str> {
        let Some(i) = self.last else { return Vec::new() };
        let mut v = Vec::new();
        if i.bk_af() {
            v.push("bk4819");
        }
        if i.rda_audible {
            v.push("rda5807");
        }
        if self.beeping(now) {
            v.push("beep");
        }
        v
    }

    fn close_burst(&mut self) {
        if let Some((t0, t1, n)) = self.burst.take() {
            if n < 4 {
                return; // port initialisation, not a beep
            }
            let secs = t1 - t0;
            let hz = if secs > 0.0 { (n as f64 - 1.0) / 2.0 / secs } else { 0.0 };
            let b = Beep { t: t0, secs, hz, edges: n };
            if self.trace {
                crate::diag!("[audio] t={t0:.4} beep {:.1} ms, {hz:.0} Hz, {n} edges", secs * 1e3);
            }
            self.log.push((t0, format!("beep {:.1} ms {hz:.0} Hz", secs * 1e3)));
            self.beeps.push(b);
        }
    }

    /// Call after every pin/bus update.
    pub fn sample(&mut self, now: f64, i: AudioInputs) {
        if self.burst.is_some() && now - self.last_edge >= BEEP_GAP_SECS {
            self.close_burst();
        }
        let prev = self.last;
        if prev.map(|p| p.beep_pin) != Some(i.beep_pin) && prev.is_some() {
            self.last_edge = now;
            match &mut self.burst {
                Some(b) => {
                    b.1 = now;
                    b.2 += 1;
                }
                None => self.burst = Some((now, now, 1)),
            }
        }
        if prev.map(|p| (p.amp, p.bk47, p.bk30 & 0x0200, p.rda_audible)) != Some((i.amp, i.bk47, i.bk30 & 0x0200, i.rda_audible)) {
            let mut what = Vec::new();
            let p = prev.unwrap_or_default();
            if prev.is_none() || p.amp != i.amp {
                what.push(format!("AMP={}", i.amp as u8));
            }
            if prev.is_none() || p.bk47 != i.bk47 {
                what.push(format!("47={:04X}", i.bk47));
            }
            if prev.is_none() || p.bk30 & 0x0200 != i.bk30 & 0x0200 {
                what.push(format!("AF-DAC={}", (i.bk30 >> 9) & 1));
            }
            if prev.is_none() || p.rda_audible != i.rda_audible {
                what.push(format!("FM={}", if i.rda_audible { "unmuted" } else { "muted" }));
            }
            let line = format!("{} → BK/FM audio at speaker {}", what.join(" "), if i.amp && (i.bk_af() || i.rda_audible) { "on" } else { "off" });
            if self.trace {
                crate::diag!("[audio] t={now:.4} {line}");
            }
            self.log.push((now, line));
        }
        self.last = Some(i);
    }

    /// Flush an open burst (end of run).
    pub fn finish(&mut self) {
        self.close_burst();
    }
}
