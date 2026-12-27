// SPDX-License-Identifier: MIT OR Apache-2.0
//! Battery voltage over time for the ADC battery channel (8, P3.4; docs/hardware.md).
//! V_batt ≈ raw × 2.058 mV [inferred from the schematic's divider]. Ramps and the fixed `tx_sag` are scripted test inputs. `SagModel`
//! is a load model: TX current scales with APC duty, the drop is I × R_int (an instant ohmic
//! part plus a slow polarisation part). Figures: docs/accuracy.md.

/// One linear ramp: from `raw0` at `t0` to `raw1` at `t1`, holding `raw1` afterwards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ramp {
    pub t0: f64,
    pub t1: f64,
    pub raw0: u16,
    pub raw1: u16,
}

impl Ramp {
    /// `T0-T1:RAW0-RAW1` (raw decimal or 0x…), e.g. `10-70:3300-3000`.
    pub fn parse(s: &str) -> Result<Ramp, String> {
        let bad = || format!("battery ramp T0-T1:RAW0-RAW1, got {s}");
        let (t, r) = s.split_once(':').ok_or_else(bad)?;
        Self::parse_parts(t, r).ok_or_else(bad)
    }
    pub fn parse_parts(t: &str, r: &str) -> Option<Ramp> {
        let (t0, t1) = t.split_once('-')?;
        let (r0, r1) = r.split_once('-')?;
        let n = |x: &str| if let Some(h) = x.strip_prefix("0x") { u16::from_str_radix(h, 16).ok() } else { x.parse().ok() };
        Some(Ramp { t0: t0.parse().ok()?, t1: t1.parse().ok()?, raw0: n(r0)?, raw1: n(r1)? })
    }
}

/// TX load sag: `r_mohm` internal resistance, `i_ma` battery current at the
/// high-power duty `duty_hi` (linear in APC duty from 0 extra at duty 0). The drop ΔV = I × R splits into an ohmic
/// part that follows the APC duty at once (so it ramps with the APC ramp) and a slow polarisation part, `slow`
/// of ΔV, approached with `tau_up_s` while loaded and released with `tau_down_s`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SagModel {
    pub r_mohm: f64,
    pub i_ma: f64,
    pub duty_hi: f64,
    pub slow: f64,
    pub tau_up_s: f64,
    pub tau_down_s: f64,
}

/// All provisional [inferred] until somebody measures a radio: 0.25 Ω, 2.0 A at high power (taken
/// as full duty 200 until the cal table names the high duty), 20 % slow part, τ 5 s up / 10 s down.
pub const SAG_DEFAULT: SagModel = SagModel { r_mohm: 250.0, i_ma: 2000.0, duty_hi: 200.0, slow: 0.2, tau_up_s: 5.0, tau_down_s: 10.0 };
/// APC (PWM1) period: duty 200 = 100 %.
pub const APC_PERIOD: f64 = 200.0;
pub const MV_PER_COUNT: f64 = 2.058;

impl SagModel {
    /// `default` or `R_MOHM:I_MA[:DUTY_HI[:SLOW:TAU_UP_S:TAU_DOWN_S]]`, e.g. `250:2000:200:0.2:5:10`.
    pub fn parse(s: &str) -> Result<SagModel, String> {
        if s == "default" {
            return Ok(SAG_DEFAULT);
        }
        let bad = || format!("tx-sag-model default | R_MOHM:I_MA[:DUTY_HI[:SLOW:TAU_UP_S:TAU_DOWN_S]], got {s}");
        let v: Vec<f64> = s.split(':').map(|x| x.parse().map_err(|_| bad())).collect::<Result<_, _>>()?;
        let d = SAG_DEFAULT;
        let m = match v[..] {
            [r_mohm, i_ma] => SagModel { r_mohm, i_ma, slow: 0.0, ..d },
            [r_mohm, i_ma, duty_hi] => SagModel { r_mohm, i_ma, duty_hi, slow: 0.0, ..d },
            [r_mohm, i_ma, duty_hi, slow, tau_up_s, tau_down_s] => SagModel { r_mohm, i_ma, duty_hi, slow, tau_up_s, tau_down_s },
            _ => return Err(bad()),
        };
        if m.duty_hi <= 0.0 || !(0.0..=1.0).contains(&m.slow) || m.tau_up_s < 0.0 || m.tau_down_s < 0.0 {
            return Err(bad());
        }
        Ok(m)
    }
    /// Steady-state drop ΔV in raw counts at this APC duty while transmitting.
    pub fn target_counts(&self, duty: u16) -> f64 {
        let f = (duty as f64 / self.duty_hi).min(APC_PERIOD / self.duty_hi);
        self.i_ma * f * self.r_mohm / 1000.0 / MV_PER_COUNT
    }
}

#[derive(Default, Clone, Debug)]
pub struct BatteryModel {
    pub ramps: Vec<Ramp>,
    /// Raw counts subtracted while the BK4819 is in TX (REG_30 TX), modelling sag under load [scripted].
    pub tx_sag: u16,
    pub sag: Option<SagModel>,
    /// Current modelled drop (counts), when it was last advanced, and the load (TX, APC duty) since then.
    sag_now: f64,
    sag_slow: f64,
    sag_t: f64,
    sag_in: (bool, u16),
}

impl BatteryModel {
    /// Advance the load model to `now` under the load held since the last call, then record the new load
    /// (`tx`, APC `duty`). Call on every APC or TX change and before each battery sample.
    pub fn step(&mut self, now: f64, tx: bool, duty: u16) {
        let Some(m) = self.sag else { return };
        let dt = (now - self.sag_t).max(0.0);
        // Slow part under the load held since the last call, then the ohmic part for the new load.
        let slow_target = if self.sag_in.0 { m.slow * m.target_counts(self.sag_in.1) } else { 0.0 };
        let tau = if slow_target > self.sag_slow { m.tau_up_s } else { m.tau_down_s };
        self.sag_slow = if tau <= 0.0 { slow_target } else { slow_target + (self.sag_slow - slow_target) * (-dt / tau).exp() };
        let ohmic = if tx { (1.0 - m.slow) * m.target_counts(duty) } else { 0.0 };
        self.sag_now = ohmic + self.sag_slow;
        self.sag_t = now;
        self.sag_in = (tx, duty);
    }
    /// The load (TX, APC duty) the model last recorded.
    pub fn load(&self) -> (bool, u16) {
        self.sag_in
    }
    /// The modelled drop in counts after the last `step`.
    pub fn sag_counts(&self) -> f64 {
        self.sag_now
    }

    /// The battery reading at `now`: the latest ramp that has started (or `base` before any), minus the TX sag
    /// (fixed `tx_sag` and the load model's current drop).
    pub fn raw(&self, now: f64, base: u16, tx: bool) -> u16 {
        let mut v = base;
        for r in self.ramps.iter().filter(|r| now >= r.t0) {
            v = if now >= r.t1 || r.t1 <= r.t0 {
                r.raw1
            } else {
                let f = (now - r.t0) / (r.t1 - r.t0);
                (r.raw0 as f64 + (r.raw1 as f64 - r.raw0 as f64) * f).round() as u16
            };
        }
        let v = if tx { v.saturating_sub(self.tx_sag) } else { v };
        v.saturating_sub(self.sag_now.round() as u16)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ramp() {
        let m = BatteryModel { ramps: vec![Ramp::parse("10-20:3300-3100").unwrap()], tx_sag: 50, ..Default::default() };
        assert_eq!(m.raw(5.0, 3328, false), 3328);
        assert_eq!(m.raw(15.0, 3328, false), 3200);
        assert_eq!(m.raw(25.0, 3328, false), 3100);
        assert_eq!(m.raw(25.0, 3328, true), 3050);
    }
    #[test]
    fn sag_model() {
        let mut m = BatteryModel { sag: Some(SAG_DEFAULT), ..Default::default() };
        // High power: 2.0 A × 0.25 Ω = 500 mV = 243 counts.
        assert!((SAG_DEFAULT.target_counts(200) - 242.95).abs() < 0.1);
        m.step(0.0, true, 200); // key up: the ohmic 80 % at once
        assert!((m.sag_counts() - 194.4).abs() < 0.5);
        m.step(25.0, true, 200); // 5 τ_up later: the slow 20 % too
        assert!((m.sag_counts() - 242.6).abs() < 0.5);
        assert_eq!(m.raw(25.0, 3200, true), 3200 - 243);
        m.step(25.0, false, 0); // key down: ohmic gone, slow part left
        assert!((m.sag_counts() - 48.3).abs() < 0.5);
        m.step(35.0, false, 0); // one τ_down
        assert!((m.sag_counts() - 48.3 / std::f64::consts::E).abs() < 0.5);
        let p = SagModel::parse("100:1000").unwrap(); // purely ohmic
        assert_eq!(p.target_counts(100).round(), 24.0);
        assert!(SagModel::parse("1:2:3:4").is_err());
    }
}
