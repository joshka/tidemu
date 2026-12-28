// SPDX-License-Identifier: MIT OR Apache-2.0
//! The microcontroller's multiply/divide unit: MD0-MD5 and ARCON on SFR page 1 ([S17] chapter 16).
//!
//! The order in which the registers are written chooses the operation, and writing the last one starts it. It then runs
//! beside the CPU for the number of clocks in the manual.
//!
//! Measured on a TD-H3, once each: all five operations give the manual's results with 16 `NOP`s of waiting. The division
//! of 32 bits is right after 16 clocks and still wrong after 14. The multiplication is right after 8 and wrong after 5.
//! The division of 16 bits is wrong after 5, and the shift by 5 bits is wrong at once and right after 5. All of that fits
//! the manual's times, counted from the end of the last write to the start of the read.

/// Register numbers: 0 to 5 are MD0-MD5, 6 is ARCON.
pub const ARCON: usize = 6;
const MDEF: u8 = 0x80;
const MDOV: u8 = 0x40;
const SLR: u8 = 0x20;
const COUNT: u8 = 0x1F;

/// The documented orders of writing, for the three operations that writing MD5 starts.
const DIV32: &[u8] = &[0, 1, 2, 3, 4, 5];
const DIV16: &[u8] = &[0, 1, 4, 5];
const MUL16: &[u8] = &[0, 4, 1, 5];

#[derive(Default)]
pub struct Mdu {
    regs: [u8; 7],
    /// The registers written since MD0, in order, and how many. No operation takes more than six, so a seventh only counts.
    order: [u8; 6],
    written: usize,
    /// Clocks the operation needs, from the write that started it until that instruction ends.
    starting: Option<u64>,
    /// When the results are ready, and which registers hold one (bit n = register n).
    busy: Option<(u64, u8)>,
    results: u8,
}

impl Mdu {
    /// The instruction that was running has ended, at `now` clocks.
    pub fn instruction_done(&mut self, now: u64) {
        if let Some(clocks) = self.starting.take() {
            self.busy = Some((now + clocks, self.results));
        }
    }

    /// Clocks until the result is ready.
    fn wait(&mut self, now: u64) -> u64 {
        match self.busy {
            Some((ready, _)) if now < ready => ready - now,
            _ => {
                self.busy = None;
                0
            }
        }
    }

    /// Read register `r` in an instruction that starts at `now`. The second value is a note for the report.
    ///
    /// The chip shows a half-finished result while it's working. Which one isn't modelled: each result register reads as
    /// the opposite of what it will be, so that no firmware gets away with reading early. In ARCON only the count is a
    /// result. Its flags and the direction read as they are, and reading it clears MDEF at any time ([S17] §16.2.7).
    pub fn read(&mut self, r: usize, now: u64) -> (u8, Option<String>) {
        let wait = self.wait(now);
        let v = self.regs[r];
        if r == ARCON {
            self.regs[ARCON] &= !MDEF;
        }
        if wait > 0 && self.busy.is_some_and(|(_, results)| results >> r & 1 == 1) {
            let result = if r == ARCON { COUNT } else { 0xFF };
            return (v ^ result, Some("the multiply/divide unit was read before it had finished: the result is wrong".into()));
        }
        (v, None)
    }

    /// Write register `r` at `now`.
    pub fn write(&mut self, r: usize, v: u8, now: u64) -> Option<String> {
        let mut note = None;
        if self.wait(now) > 0 {
            // [S17] names the flag, for MD0 to MD5; that ARCON sets it too is inferred. What becomes of the operation is
            // unknown; here it's given up.
            self.busy = None;
            self.regs[ARCON] |= MDEF;
            note = Some("the multiply/divide unit was written before it had finished".into());
        }
        if r == ARCON {
            self.regs[ARCON] = self.regs[ARCON] & (MDEF | MDOV) | v & 0x3F;
            self.written = 0;
            self.shift();
            return note;
        }
        self.regs[r] = v;
        if r == 0 {
            self.written = 0;
            self.regs[ARCON] &= !MDOV;
        }
        if let Some(slot) = self.order.get_mut(self.written) {
            *slot = r as u8;
        }
        self.written = (self.written + 1).min(self.order.len() + 1);
        if r == 5 {
            let written = std::mem::take(&mut self.written);
            match self.order.get(..written).unwrap_or(&[]) {
                [] => note = Some("the multiply/divide unit got more than six bytes, which starts nothing the manual describes".into()),
                DIV32 => return self.divide(4, 16).or(note),
                DIV16 => return self.divide(2, 8).or(note),
                MUL16 => self.multiply(),
                order => note = Some(format!("the multiply/divide unit got MD{order:?} in that order, which starts nothing the manual describes")),
            }
        }
        note
    }

    fn start(&mut self, clocks: u64, results: u8) {
        self.starting = Some(clocks);
        self.results = results;
    }

    fn operand(&self) -> u32 {
        u32::from_le_bytes([self.regs[0], self.regs[1], self.regs[2], self.regs[3]])
    }

    /// The `n` low bytes from MD0 by MD5:MD4. Quotient in the same bytes, remainder in MD5:MD4. After a 16-bit division the
    /// chip leaves other values in MD2 and MD3; here they keep theirs.
    ///
    /// Dividing by zero sets MDOV. [S17] gives it no time of its own and says nothing of the result, so it takes as long as
    /// any other and the registers keep what was written.
    fn divide(&mut self, n: usize, clocks: u64) -> Option<String> {
        let dividend = if n == 4 { self.operand() } else { self.operand() & 0xFFFF };
        let divisor = u32::from(u16::from_le_bytes([self.regs[4], self.regs[5]]));
        self.start(clocks, if n == 4 { 0b11_1111 } else { 0b11_0011 });
        if divisor == 0 {
            self.regs[ARCON] |= MDOV;
            return Some("the multiply/divide unit divided by zero: only its time and the overflow flag are modelled".into());
        }
        self.regs[..n].copy_from_slice(&(dividend / divisor).to_le_bytes()[..n]);
        self.regs[4..6].copy_from_slice(&((dividend % divisor) as u16).to_le_bytes());
        None
    }

    /// MD1:MD0 by MD5:MD4, product in MD3-MD0. The second factor stays.
    fn multiply(&mut self) {
        let r = &mut self.regs;
        let p = u32::from(u16::from_le_bytes([r[0], r[1]])) * u32::from(u16::from_le_bytes([r[4], r[5]]));
        r[..4].copy_from_slice(&p.to_le_bytes());
        if p > 0xFFFF {
            r[ARCON] |= MDOV;
        }
        self.start(8, 0b1111);
    }

    /// Writing ARCON shifts MD3-MD0 by its low five bits, or with 0 there, left until the top bit is 1. It does so whatever
    /// was written before; [S17] only describes MD0 to MD3 in order, and says nothing of anything else.
    ///
    /// The count reads 0 after a shift, and the number of steps after the other (measured). The manual gives 2 to 17
    /// clocks for 1 to 31 bits, and 1 to 17 for the other. Two bits a clock is inferred from that.
    fn shift(&mut self) {
        let v = self.operand();
        let by = u32::from(self.regs[ARCON] & COUNT);
        let (out, clocks) = if by == 0 {
            if v >> 31 == 1 {
                self.regs[ARCON] |= MDOV;
            }
            let n = v.leading_zeros().min(31);
            self.regs[ARCON] = self.regs[ARCON] & !COUNT | n as u8;
            (v << n, 1 + n.div_ceil(2))
        } else {
            let right = self.regs[ARCON] & SLR != 0;
            self.regs[ARCON] &= !COUNT;
            (if right { v >> by } else { v << by }, 2 + by / 2)
        };
        self.regs[..4].copy_from_slice(&out.to_le_bytes());
        self.start(u64::from(clocks), 0b100_1111);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Write `writes` one after another, wait `clocks`, and read MD0-MD5 and ARCON without any more time passing.
    fn run(writes: &[(usize, u8)], clocks: u64) -> [u8; 7] {
        let mut m = Mdu::default();
        let mut now = 0;
        for &(r, v) in writes {
            assert_eq!(m.write(r, v, now), None);
            now += 4;
            m.instruction_done(now);
        }
        std::array::from_fn(|r| m.read(r, now + clocks).0)
    }
    fn div32(a: u32, b: u16) -> Vec<(usize, u8)> {
        a.to_le_bytes().into_iter().chain(b.to_le_bytes()).enumerate().collect()
    }
    fn div16(a: u16, b: u16) -> Vec<(usize, u8)> {
        let (a, b) = (a.to_le_bytes(), b.to_le_bytes());
        vec![(0, a[0]), (1, a[1]), (4, b[0]), (5, b[1])]
    }
    fn mul(a: u16, b: u16) -> Vec<(usize, u8)> {
        let (a, b) = (a.to_le_bytes(), b.to_le_bytes());
        vec![(0, a[0]), (4, b[0]), (1, a[1]), (5, b[1])]
    }
    fn shift(a: u32, arcon: u8) -> Vec<(usize, u8)> {
        a.to_le_bytes().into_iter().enumerate().chain([(ARCON, arcon)]).collect()
    }

    /// The sums that were tried on a radio, with what it answered.
    #[test]
    fn answers_seen_on_a_radio() {
        for (a, b, want) in [
            (0x87654321, 0x1234, [0x23, 0x70, 0x07, 0x00, 0x05, 0x06]),
            (0xFFFFFFFF, 1, [0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00]),
            (0x02DC6C00, 10, [0x00, 0x3E, 0x49, 0x00, 0x00, 0x00]),
            (0x80000001, 0xFFFF, [0x00, 0x80, 0x00, 0x00, 0x01, 0x80]),
        ] {
            assert_eq!(run(&div32(a, b), 16)[..6], want);
        }
        let d = run(&div16(0x4321, 0x1234), 32);
        assert_eq!([d[0], d[1], d[4], d[5]], [0x03, 0x00, 0x85, 0x0C]);
        let d = run(&div16(0xFFFF, 10), 32);
        assert_eq!([d[0], d[1], d[4], d[5]], [0x99, 0x19, 0x05, 0x00]);
        assert_eq!(run(&mul(0x8765, 0x1234), 8)[..6], [0x84, 0x9A, 0xA0, 0x09, 0x34, 0x12]);
        assert_eq!(run(&mul(0xFFFF, 0xFFFF), 32)[..6], [0x01, 0x00, 0xFE, 0xFF, 0xFF, 0xFF]);
        assert_eq!(run(&mul(3, 0x8000), 32)[..4], [0x00, 0x80, 0x01, 0x00]);
        for (a, arcon, want, after) in [
            (0x12345678, 0x25, [0xB3, 0xA2, 0x91, 0x00], 0x20),
            (0x12345678, 0x05, [0x00, 0xCF, 0x8A, 0x46], 0x00),
            (0x92345678, 0x3F, [0x01, 0x00, 0x00, 0x00], 0x20),
            (0x12345678, 0x00, [0xC0, 0xB3, 0xA2, 0x91], 0x03),
            (0x00000001, 0x00, [0x00, 0x00, 0x00, 0x80], 0x1F),
        ] {
            let got = run(&shift(a, arcon), 32);
            assert_eq!((&got[..4], got[ARCON]), (&want[..], after), "{a:#X} {arcon:#X}");
        }
    }

    /// Every result register, read a clock too early, holds something other than the result.
    #[test]
    fn reading_early_is_always_wrong() {
        for (writes, clocks, results) in [
            (div32(0x87654321, 0x1234), 16, &[0, 1, 2, 3, 4, 5][..]),
            (div16(0x4321, 0x1234), 8, &[0, 1, 4, 5]),
            (mul(0x8765, 0x1234), 8, &[0, 1, 2, 3]),
            (shift(0x12345678, 0x3F), 17, &[0, 1, 2, 3, ARCON]),
            (shift(0x12345678, 0x01), 2, &[0, 1, 2, 3, ARCON]),
            (shift(1, 0), 17, &[0, 1, 2, 3, ARCON]),
        ] {
            let (early, right) = (run(&writes, clocks - 1), run(&writes, clocks));
            for &r in results {
                assert_ne!(early[r], right[r], "register {r} after {} clocks", clocks - 1);
            }
        }
    }

    #[test]
    fn flags_and_wrong_use() {
        let mut m = Mdu::default();
        for (r, v) in [(0, 1), (1, 0), (4, 0)] {
            assert_eq!(m.write(r, v, 0), None);
        }
        assert!(m.write(5, 0, 0).unwrap().contains("zero"));
        m.instruction_done(4);
        assert_eq!(m.read(ARCON, 12).0, MDOV);
        assert_eq!(m.write(0, 0, 12), None);
        assert_eq!(m.read(ARCON, 12).0, 0, "writing MD0 clears MDOV");
        assert!(m.write(5, 1, 12).unwrap().contains("starts nothing"));

        let mut m = Mdu::default();

        for (r, v) in mul(2, 3) {
            assert_eq!(m.write(r, v, 0), None);
        }
        m.instruction_done(4);
        assert!(m.read(0, 11).1.is_some());
        assert_eq!(m.read(0, 12), (6, None));
        m.write(ARCON, 1, 12);
        m.instruction_done(16);
        assert!(m.write(0, 0, 17).unwrap().contains("written before"));
        assert_eq!(m.read(ARCON, 30).0 & MDEF, MDEF);
        assert_eq!(m.read(ARCON, 30).0 & MDEF, 0, "reading ARCON clears MDEF");
    }

    /// While a shift runs, reading ARCON early spoils the count and nothing else.
    #[test]
    fn arcon_read_early_keeps_its_flags() {
        for pending in [0, MDEF] {
            for direction in [0, SLR] {
                let mut m = Mdu::default();
                if pending != 0 {
                    // Writing into a running shift sets MDEF.
                    m.write(ARCON, 0x1F, 0);
                    m.instruction_done(4);
                    assert!(m.write(0, 0, 5).is_some());
                }
                for (r, v) in shift(0x12345678, direction | 0x1F) {
                    assert_eq!(m.write(r, v, 10), None);
                }
                m.instruction_done(14);
                let (early, note) = m.read(ARCON, 15);
                assert_eq!(early & !COUNT, pending | direction, "MDEF and SLR as they are, MDOV clear");
                assert_ne!(early & COUNT, 0, "the count isn't there yet");
                assert!(note.is_some());
                assert_eq!(m.read(ARCON, 16).0 & !COUNT, direction, "the early read cleared MDEF");
                assert_eq!(m.read(ARCON, 14 + 17), (direction, None));
            }
        }
        // MDOV: the top bit is 1 already. Writing MD0 clears it, reading doesn't.
        let mut m = Mdu::default();
        for (r, v) in shift(0x80000000, 0) {
            m.write(r, v, 0);
        }
        m.instruction_done(4);
        assert_eq!(m.read(ARCON, 4).0 & !COUNT, MDOV);
        assert_eq!(m.read(ARCON, 5), (MDOV, None));
    }

    /// It takes the usual time and sets MDOV. The bytes of the result aren't checked: nobody knows them.
    #[test]
    fn dividing_by_zero_takes_its_time() {
        for (writes, clocks) in [(div32(0x87654321, 0), 16), (div16(0x4321, 0), 8)] {
            let mut m = Mdu::default();
            let notes: Vec<_> = writes.iter().filter_map(|&(r, v)| m.write(r, v, 0)).collect();
            assert!(matches!(&notes[..], [n] if n.contains("zero")));
            m.instruction_done(4);
            assert!(m.read(0, 4 + clocks - 1).1.is_some(), "still busy");
            assert_eq!(m.read(0, 4 + clocks).1, None);
            assert_eq!(m.read(ARCON, 4 + clocks).0, MDOV);
        }
    }

    #[test]
    fn endless_writes_are_refused_in_one_short_note() {
        let mut m = Mdu::default();
        for i in 0..1000 {
            assert_eq!(m.write(1 + i % 4, 0, 0), None);
        }
        assert_eq!(m.written, 7);
        let note = m.write(5, 1, 0).unwrap();
        assert!(note.contains("more than six") && note.len() < 120);
        m.instruction_done(4);
        assert_eq!(m.read(0, 4).1, None, "nothing started");
        // The unit itself works again after MD0.
        for (r, v) in mul(2, 3) {
            assert_eq!(m.write(r, v, 4), None);
        }
        m.instruction_done(8);
        assert_eq!(m.read(0, 16), (6, None));
    }
}
