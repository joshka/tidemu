// SPDX-License-Identifier: MIT OR Apache-2.0
//! Decoder for the U4 voice-prompt chip's one-way serial protocol.

/// Decode U4 traffic from P4.2 edges: a low pulse ≥ 2 ms is a start pulse; then bits are sampled on
/// rising edges until a gap ≥ 2 ms. Returns (start time, low ms, following high ms, bits).
pub fn decode_u4(edges: &[(f64, bool, bool)]) -> Vec<(f64, f64, f64, Vec<bool>)> {
    let mut out: Vec<(f64, f64, f64, Vec<bool>)> = Vec::new();
    let mut i = 0;
    while i + 1 < edges.len() {
        let (t0, lvl, _) = edges[i];
        let t1 = edges[i + 1].0;
        if !lvl && t1 - t0 >= 0.002 {
            // Start pulse: low from t0 to t1; then high until the next fall.
            let high = edges.get(i + 2).map(|e| e.0 - t1).unwrap_or(0.0);
            let mut bits = Vec::new();
            let mut j = i + 1;
            let mut last = t1;
            while j < edges.len() {
                let (t, l, d) = edges[j];
                if t - last >= 0.002 && j > i + 2 {
                    break;
                }
                if l && j > i + 1 {
                    bits.push(d);
                }
                last = t;
                j += 1;
            }
            out.push((t0, (t1 - t0) * 1e3, high * 1e3, bits));
            i = j.saturating_sub(1).max(i + 1);
        } else {
            i += 1;
        }
    }
    out
}
