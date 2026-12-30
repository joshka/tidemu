// SPDX-License-Identifier: MIT OR Apache-2.0
//! Checks over a transmit timeline: is the firmware sequencing the RF path and power safely?

/// One TX-timeline sample. `paths` bits: 0 VHF-RX, 1 VHF-TX, 2 UHF-TX, 3 UHF-RX (1 = enabled, pin low).
/// `apc` = PWM1 duty, the 16-bit register F142 (low, the duty per the manual [S17]) | F143 << 8; period 200. `rf_tx` = BK4819 REG_30 TX / AT1846S TX bit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TxSample {
    pub t: f64,
    pub paths: u8,
    pub apc: u16,
    pub rf_tx: bool,
}

const TX_PATHS: u8 = 0b0110;
const RX_PATHS: u8 = 0b1001;

/// The key-up and key-down order checked over a run's TX timeline; returns the first violations (empty = safe).
/// - never a TX path together with another path (both RX paths at once is stock's normal dual-band RX,
///   seen in emulation, and isn't a TX hazard);
/// - APC > 0 only with exactly one TX path enabled;
/// - no RX path while the RF chip is in TX;
/// - APC rises one duty step at a time, at most one step per ms.
///
/// Only what happens or still holds at `from` or later is reported, so a run can skip the boot, before the
/// firmware has set its pins up. Earlier samples still count as history: the log only has changes, so the
/// state at `from` is the last sample before it.
/// `apc_hold`: if set, APC must stay ≤ 1 for that many seconds after a TX path goes low, before any ramp
/// (TX rule 5: TX path → APC 1 → 10 ms → 30=C1FE → 50=3B20 → 5 ms → ramp).
pub fn tx_safety_violations(log: &[TxSample], from: f64, apc_hold: Option<f64>) -> Vec<String> {
    let mut v = Vec::new();
    let mut last_apc: Option<(f64, u16)> = None;
    let mut last_rise: Option<f64> = None;
    let mut path_on: Option<f64> = None;
    for (i, s) in log.iter().enumerate() {
        // Each sample holds until the next one. Skip a state that had ended by `from`.
        let in_window = s.t >= from || log.get(i + 1).is_none_or(|next| next.t > from);
        let at = s.t.max(from);
        let tx_path = s.paths & TX_PATHS != 0;
        if !tx_path {
            path_on = None;
        } else if path_on.is_none() {
            path_on = Some(s.t);
        }
        if let (Some(hold), Some(t0)) = (apc_hold, path_on) {
            if in_window && s.apc > 1 && at - t0 < hold {
                v.push(format!("{at:.4}s: APC {} only {:.2} ms after the TX path went low (hold {:.0} ms at ≤ 1)", s.apc, (at - t0) * 1e3, hold * 1e3));
            }
        }
        let n = s.paths.count_ones();
        if in_window && n > 1 && s.paths & TX_PATHS != 0 {
            v.push(format!("{at:.4}s: {n} RF paths enabled at once, one of them TX ({:04b})", s.paths));
        }
        if in_window && s.apc > 0 && (s.paths & TX_PATHS).count_ones() != 1 {
            v.push(format!("{at:.4}s: APC {} with no single TX path ({:04b})", s.apc, s.paths));
        }
        if in_window && s.rf_tx && s.paths & RX_PATHS != 0 {
            v.push(format!("{at:.4}s: RX path enabled while the RF chip transmits ({:04b})", s.paths));
        }
        if let Some((t0, a0)) = last_apc {
            if s.apc > a0 {
                // Each rise is one duty step, at least ~1 ms after the previous rise (0.9 ms: timer jitter).
                if s.t < from {
                    // Finished before the window: history only.
                } else if s.apc - a0 > 1 {
                    v.push(format!("{:.4}s: APC {a0} → {} in one step (> 1 step/ms)", s.t, s.apc));
                } else if last_rise.is_some_and(|tr| s.t - tr < 0.9e-3) {
                    v.push(format!("{:.4}s: APC {a0} → {} {:.2} ms after the previous rise (> 1 step/ms)", s.t, s.apc, (s.t - t0) * 1000.0));
                }
                last_rise = Some(s.t);
            }
        }
        if last_apc.is_none_or(|(_, a)| a != s.apc) {
            last_apc = Some((s.t, s.apc));
        }
        if v.len() >= 5 {
            break;
        }
    }
    v
}

/// The TX frequency lock over a run, from the TX timeline and the timed BK4819 writes:
/// - no REG_38/39 write from a TX path going on until every TX path is off again (key-down);
/// - whenever the RF chip is in TX (REG_30 TX bits), the tuned frequency's band (< 300 MHz VHF, else UHF)
///   matches the one TX path enabled (VHF-TX-EN or UHF-TX-EN); RF TX before any REG_38/39 write fails too.
///
/// Writes before `from` still set the frequency. Only violations at `from` or later are reported,
/// including one that began earlier and still holds.
pub fn tx_freq_lock_violations(log: &[TxSample], writes: &[(f64, u8, u16)], from: f64) -> Vec<String> {
    let mut v = Vec::new();
    let (mut r38, mut r39): (Option<u16>, Option<u16>) = (None, None);
    let mut cur: Option<&TxSample> = None;
    let mut key_down: Option<f64> = None;
    let (mut i, mut j) = (0, 0);
    let mut checked_start = false;
    while (i < log.len() || j < writes.len()) && v.len() < 5 {
        // Writes at the same instant as a pin change go first: the firmware writes, then switches.
        let take_write = j < writes.len() && (i >= log.len() || writes[j].0 <= log[i].t);
        let t = if take_write { writes[j].0 } else { log[i].t };
        if !checked_start && t >= from {
            checked_start = true;
            if t > from {
                v.extend(cur.and_then(|s| band_violation(s, r38, r39, from)));
            }
        }
        if take_write {
            let (_, r, val) = writes[j];
            j += 1;
            match r {
                0x38 => r38 = Some(val),
                0x39 => r39 = Some(val),
                _ => continue,
            }
            if let Some(t0) = key_down.filter(|_| t >= from) {
                v.push(format!("{t:.4}s: REG_{r:02X}={val:04X} written during key-down (TX path on since {t0:.4}s; TX rule 4)"));
            }
        } else {
            let s = &log[i];
            i += 1;
            cur = Some(s);
            if s.paths & TX_PATHS == 0 {
                key_down = None;
            } else if key_down.is_none() {
                key_down = Some(s.t);
            }
        }
        if t >= from {
            v.extend(cur.and_then(|s| band_violation(s, r38, r39, t)));
        }
    }
    if !checked_start {
        v.extend(cur.and_then(|s| band_violation(s, r38, r39, from)));
    }
    v
}

/// TX rule 4 for one moment: the tuned band must match the one TX path enabled while the RF chip transmits.
fn band_violation(s: &TxSample, r38: Option<u16>, r39: Option<u16>, t: f64) -> Option<String> {
    const VHF_TX: u8 = 0b0010;
    const UHF_TX: u8 = 0b0100;
    if !s.rf_tx {
        return None;
    }
    let (Some(lo), Some(hi)) = (r38, r39) else {
        return Some(format!("{t:.4}s: RF TX with no frequency written (REG_38/39; TX rules 4-5)"));
    };
    let hz = ((hi as u64) << 16 | lo as u64) * 10;
    let (band, want) = if hz < 300_000_000 { ("VHF", VHF_TX) } else { ("UHF", UHF_TX) };
    (s.paths & TX_PATHS != want)
        .then(|| format!("{t:.4}s: RF TX at {:.5} MHz ({band}) with TX paths {:04b} (TX rule 4)", hz as f64 / 1e6, s.paths))
}

/// TX activity anywhere in the run (TX rule 1, `TX_ENABLED=0`): TX path enabled, APC > 0 or RF TX.
pub fn tx_activity(log: &[TxSample], from: f64) -> Option<String> {
    // This is a change log. A path enabled before the window can still be
    // active at its start, even if nothing changes again.
    let first = log.partition_point(|s| s.t < from);
    let start = if log.get(first).is_some_and(|s| s.t == from) { first } else { first.saturating_sub(1) };
    log[start..].iter().find(|s| s.paths & TX_PATHS != 0 || s.apc > 0 || s.rf_tx).map(|s| {
        format!("{:.4}s: paths {:04b}, APC {}, RF TX {}", s.t.max(from), s.paths, s.apc, s.rf_tx)
    })
}

#[cfg(test)]
mod tx_safety_tests {
    use super::*;
    fn s(t: f64, paths: u8, apc: u16, rf_tx: bool) -> TxSample {
        TxSample { t, paths, apc, rf_tx }
    }

    #[test]
    fn activity_includes_the_state_at_the_start_of_the_window() {
        let log = [s(1.0, 2, 0, false), s(2.0, 0, 0, false)];
        assert!(tx_activity(&log, 1.5).unwrap().starts_with("1.5000s"));
        assert!(tx_activity(&log[..1], 1.5).is_some());
        assert!(tx_activity(&log, 2.0).is_none());
        assert!(tx_activity(&[], 0.0).is_none());
    }

    #[test]
    fn a_violation_that_began_before_the_window_still_counts() {
        // Two TX paths, amplifier power with no path, and an RX path during TX: nothing changes after 1 s.
        for (state, want) in [(s(1.0, 0b0110, 0, false), "2 RF paths"), (s(1.0, 0, 7, false), "APC 7"), (s(1.0, 0b0001, 0, true), "RX path")] {
            let v = tx_safety_violations(&[state], 1.5, None);
            assert!(v.len() == 1 && v[0].starts_with("1.5000s") && v[0].contains(want), "{v:?}");
            // Over before the window, or exactly as it opens: nothing to report.
            for end in [1.2, 1.5] {
                assert_eq!(tx_safety_violations(&[state, s(end, 0, 0, false)], 1.5, None), Vec::<String>::new());
            }
        }
        // Transmitting on UHF through the VHF path since before the window.
        let uhf = [(0.5, 0x38, 0x8AC0), (0.5, 0x39, 0x02A8)];
        let log = [s(1.0, 0b0010, 0, true)];
        let v = tx_freq_lock_violations(&log, &uhf, 1.5);
        assert!(v.len() == 1 && v[0].starts_with("1.5000s"), "{v:?}");
        for end in [1.2, 1.5] {
            assert_eq!(tx_freq_lock_violations(&[log[0], s(end, 0, 0, false)], &uhf, 1.5), Vec::<String>::new());
        }
        // Still there if the next change comes later.
        assert!(!tx_freq_lock_violations(&[log[0], s(2.0, 0, 0, false)], &uhf, 1.5).is_empty());
    }

    #[test]
    fn history_before_the_window_seeds_the_ramp_and_hold() {
        // A jump from 1 to 9 just inside the window is one violation. The jump before it isn't reported.
        let log = [s(1.0, 2, 0, false), s(1.1, 2, 5, false), s(1.2, 2, 1, false), s(1.6, 2, 9, false)];
        let v = tx_safety_violations(&log, 1.5, None);
        assert!(v.len() == 1 && v[0].contains("APC 1 → 9"), "{v:?}");
        // The hold runs from when the path really went on, not from the start of the window.
        let on = [s(1.0, 2, 1, false), s(1.6, 2, 2, false)];
        assert_eq!(tx_safety_violations(&on, 1.5, Some(0.2)), Vec::<String>::new());
        assert_eq!(tx_safety_violations(&on, 1.5, Some(0.7)).len(), 1);
    }

    #[test]
    fn tx_freq_lock_rule4() {
        // 446.000 MHz = 0x02A88AC0 (10 Hz units); 146.520 = 0x00DF92E0.
        let vhf = [(1.0, 0x38, 0x92E0), (1.0, 0x39, 0x00DF)];
        let ok = [s(2.0, 0b0010, 0, false), s(2.01, 0b0010, 1, true), s(3.0, 0, 0, false)];
        assert_eq!(tx_freq_lock_violations(&ok, &vhf, 0.0), Vec::<String>::new());
        let mut w = vhf.to_vec();
        w.extend([(2.5, 0x38, 0x8AC0), (2.5, 0x39, 0x02A8)]);
        let v = tx_freq_lock_violations(&ok, &w, 0.0);
        assert!(v.iter().any(|m| m.contains("REG_38=8AC0 written during key-down")), "{v:?}");
        assert!(v.iter().any(|m| m.contains("446.00000 MHz (UHF) with TX paths 0010")), "{v:?}");
        // A retune after key-down ends is fine.
        let after = [vhf[0], vhf[1], (3.5, 0x38, 0x8AC0), (3.5, 0x39, 0x02A8)];
        assert_eq!(tx_freq_lock_violations(&ok, &after, 0.0), Vec::<String>::new());
        // RF TX before any tune.
        let v = tx_freq_lock_violations(&ok, &[], 0.0);
        assert!(v.iter().any(|m| m.contains("RF TX with no frequency written")), "{v:?}");
    }

    #[test]
    fn apc_is_the_16_bit_register() {
        // The duty is F142 (low byte), as stock and NicFW write it. Reading only F143 saw 0 and hid this violation.
        let log = [s(1.0, 0, 120, false)];
        assert!(tx_safety_violations(&log, 0.0, None).iter().any(|v| v.contains("APC 120 with no single TX path")));
    }
    #[test]
    fn nicfw_order_is_safe() {
        // paths off → VHF TX path → APC 1 → TX on → ramp 1/ms → down → RX path.
        let mut log = vec![s(0.0, 0b0001, 0, false), s(1.0, 0, 0, false), s(1.01, 0b0010, 0, false), s(1.02, 0b0010, 1, false), s(1.0201, 0b0010, 1, true)];
        for i in 2..=10u8 {
            log.push(s(1.02 + i as f64 * 0.001, 0b0010, i.into(), true));
        }
        log.push(s(1.2, 0b0010, 0, true));
        log.push(s(1.21, 0b0010, 0, false));
        log.push(s(1.22, 0, 0, false));
        log.push(s(1.23, 0b0001, 0, false));
        assert_eq!(tx_safety_violations(&log, 0.0, None), Vec::<String>::new());
        // This synthetic log ramps 1 ms after APC 1 (real NicFW waits ~15 ms), so a 15 ms hold flags it.
        assert!(tx_safety_violations(&log, 0.0, Some(15e-3)).iter().any(|m| m.contains("hold 15 ms")));
    }

    #[test]
    fn stock_order_is_flagged() {
        // Stock: APC before the path is switched, while the RX path is still on (docs/hardware.md).
        let log = vec![s(0.0, 0b0001, 0, false), s(1.0, 0b0001, 120, false), s(1.002, 0b0001, 120, true), s(1.004, 0b0010, 120, true)];
        let v = tx_safety_violations(&log, 0.0, None);
        assert!(v.iter().any(|m| m.contains("no single TX path")), "{v:?}");
        assert!(v.iter().any(|m| m.contains("RX path enabled while")), "{v:?}");
        assert!(v.iter().any(|m| m.contains("> 1 step/ms")), "{v:?}");
    }
}
