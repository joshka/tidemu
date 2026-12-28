// SPDX-License-Identifier: MIT OR Apache-2.0
//! How many system clocks each instruction takes, and which of those numbers were measured.
//!
//! The manual [S17] doesn't say. The measured ones come from one TD-H3 at 48 MHz: a probe ran 8 to 32 copies of an
//! instruction in a loop, 50 and 100 times, against a timer that counts every 4 clocks. All came out within 0.01 of a
//! whole number. Neither the address of the code nor the distance of a jump mattered.
//!
//! Two of the others were part of longer times that this table gets right. SDCC's 32-bit division runs `SUBB A,dir` 164
//! times and took as long. And each of the 384 counts had a `JMP @A+DPTR` and two unmatched `POP`s around the loop: with the
//! 13 clocks they have here the counts agree on average to within half a clock. That only checks the sum, and only if the
//! other instructions around the loop are right. It doesn't say how the 13 are divided.
//!
//! One register, one pin or one memory address was tried for each instruction. The table assumes that R0 to R7 are alike,
//! and that RAM and special function registers are, as they were wherever both were tried.

/// Where an instruction's time comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Timed on a radio.
    Measured,
    /// Timed on a radio, but only together with its partner: `LCALL` with `RET`, `PUSH` with `POP`. The sum is measured
    /// and the split is a guess.
    MeasuredAsPair,
    /// Not timed. Taken from the most similar instruction that was, by the rule beside it in [`clocks`].
    Inferred,
}

/// Clocks for an interrupt to push the PC and jump to its vector: taken to be those of the `LCALL` it stands for. Inferred.
pub const INTERRUPT_ENTRY: u32 = 8;

/// `(clocks, source)` of an opcode. A jump takes the same time whether it's taken or not. That was measured for `JZ`,
/// `CJNE A,#` and `DJNZ`. The other conditional jumps were measured one way only.
pub const fn clocks(op: u8) -> (u32, Source) {
    use Source::*;
    match op {
        // --- on A, C and DPTR alone
        0x00 => (2, Measured),                            // NOP
        0x04 | 0x33 | 0xC4 | 0xE4 => (2, Measured),       // INC A, RLC A, SWAP A, CLR A
        0x14 | 0x03 | 0x13 | 0x23 | 0xF4 | 0xD4 => (2, Inferred), // DEC A, RR, RRC, RL, CPL A, DA A: as INC A
        0xC3 => (2, Measured),                            // CLR C
        0xD3 | 0xB3 => (2, Inferred),                     // SETB C, CPL C: as CLR C
        0xA3 => (2, Measured),                            // INC DPTR
        0x90 => (6, Measured),                            // MOV DPTR,#
        0xA4 => (2, Measured),                            // MUL AB
        0x84 => (7, Measured),                            // DIV AB, the same for 255/1 and 0/255

        // --- moves
        0xE8..=0xEF | 0xF8..=0xFF => (2, Measured),       // MOV A,Rn; MOV Rn,A
        0xE5 | 0xF5 | 0x74 | 0x78..=0x7F => (4, Measured), // MOV A,dir; MOV dir,A; MOV A,#; MOV Rn,#
        0x75 | 0x85 => (6, Measured),                     // MOV dir,#; MOV dir,dir
        0xA8..=0xAF => (5, Measured),                     // MOV Rn,dir
        0x88..=0x8F => (4, Measured),                     // MOV dir,Rn
        0xE6 | 0xE7 | 0xF6 | 0xF7 => (3, Measured),       // MOV A,@Ri; MOV @Ri,A
        0x76 | 0x77 => (4, Measured),                     // MOV @Ri,#
        0x86 | 0x87 | 0xA6 | 0xA7 => (5, Measured),       // MOV dir,@Ri; MOV @Ri,dir
        0xC8..=0xCF => (3, Measured),                     // XCH A,Rn
        0xC5 => (5, Measured),                            // XCH A,dir
        0xC6 | 0xC7 | 0xD6 | 0xD7 => (4, Inferred),       // XCH A,@Ri; XCHD: XCH A,Rn and 1 for @Ri, as INC @Ri has
        0xC0 => (5, MeasuredAsPair),                      // PUSH and POP take 9 together. PUSH as MOV Rn,dir,
        0xD0 => (4, MeasuredAsPair),                      // POP as MOV dir,Rn
        0xE0 => (3, Measured),                            // MOVX A,@DPTR, the same for RAM and registers
        0xF0 => (5, Measured),                            // MOVX @DPTR,A
        0xE2 | 0xE3 => (3, Inferred),                     // MOVX A,@Ri: as MOVX A,@DPTR
        0xF2 | 0xF3 => (5, Inferred),                     // MOVX @Ri,A: as MOVX @DPTR,A
        0x93 => (5, Measured),                            // MOVC A,@A+DPTR
        0x83 => (6, Measured),                            // MOVC A,@A+PC

        // --- arithmetic and logic. Every kind of operand was timed with some of the operations.
        0x28..=0x2F | 0x68..=0x6F => (2, Measured),       // ADD, XRL A,Rn
        0x38..=0x3F | 0x48..=0x4F | 0x58..=0x5F | 0x98..=0x9F => (2, Inferred), // ADDC, ORL, ANL, SUBB A,Rn: as ADD
        0x25 | 0x35 => (4, Measured),                     // ADD, ADDC A,dir
        0x45 | 0x55 | 0x65 | 0x95 => (4, Inferred),       // ORL, ANL, XRL, SUBB A,dir: as ADD
        0x24 | 0x54 | 0x94 => (4, Measured),              // ADD, ANL, SUBB A,#
        0x34 | 0x44 | 0x64 => (4, Inferred),              // ADDC, ORL, XRL A,#: as ADD
        0x26 | 0x27 => (3, Measured),                     // ADD A,@Ri
        0x36 | 0x37 | 0x46 | 0x47 | 0x56 | 0x57 | 0x66 | 0x67 | 0x96 | 0x97 => (3, Inferred), // the others: as ADD
        0x08..=0x0F | 0x18..=0x1F => (3, Measured),       // INC Rn, DEC Rn
        0x05 => (5, Measured),                            // INC dir
        0x15 => (5, Inferred),                            // DEC dir: as INC
        0x06 | 0x07 => (4, Measured),                     // INC @Ri
        0x16 | 0x17 => (4, Inferred),                     // DEC @Ri: as INC
        0x42 => (5, Measured),                            // ORL dir,A
        0x52 | 0x62 => (5, Inferred),                     // ANL, XRL dir,A: as ORL
        0x43 => (6, Measured),                            // ORL dir,#
        0x53 | 0x63 => (6, Inferred),                     // ANL, XRL dir,#: as ORL

        // --- bits
        0xA2 | 0x82 => (4, Measured),                     // MOV C,bit; ANL C,bit
        0x72 | 0xA0 | 0xB0 => (4, Inferred),              // ORL C,bit; ORL C,/bit; ANL C,/bit: as ANL C,bit
        0x92 | 0xC2 | 0xD2 => (5, Measured),              // MOV bit,C; CLR bit; SETB bit
        0xB2 => (5, Inferred),                            // CPL bit: as SETB

        // --- jumps
        0x80 | 0x40 | 0x50 => (5, Measured),              // SJMP, JC, JNC
        0x60 | 0x70 => (6, Measured),                     // JZ, JNZ
        0x20 | 0x30 => (8, Measured),                     // JB, JNB
        0x10 => (9, Inferred),                            // JBC: JB and 1 for writing the bit, as SETB has over MOV C,bit
        0xB4 | 0xB8..=0xBF => (7, Measured),              // CJNE A,#; CJNE Rn,#
        0xB5 => (8, Measured),                            // CJNE A,dir
        0xB6 | 0xB7 => (8, Inferred),                     // CJNE @Ri,#: CJNE Rn,# and 1 for @Ri, as ADD has
        0xD8..=0xDF => (6, Measured),                     // DJNZ Rn
        0xD5 => (8, Measured),                            // DJNZ dir
        0x02 => (7, Measured),                            // LJMP
        0x01 | 0x21 | 0x41 | 0x61 | 0x81 | 0xA1 | 0xC1 | 0xE1 => (5, Inferred), // AJMP: LJMP with a byte (2 clocks) less
        0x73 => (5, Inferred),                            // JMP @A+DPTR: as MOVC A,@A+DPTR, which forms the same address
        0x12 => (8, MeasuredAsPair),                      // LCALL and RET take 13 together
        0x22 => (5, MeasuredAsPair),                      // RET
        0x11 | 0x31 | 0x51 | 0x71 | 0x91 | 0xB1 | 0xD1 | 0xF1 => (6, Inferred), // ACALL: LCALL with a byte less
        0x32 => (5, Inferred),                            // RETI: as RET

        0xA5 => (2, Inferred),                            // no such instruction: the emulator stops
    }
}

/// [`clocks`] without the source, as a table for the CPU loop.
pub const CLOCKS: [u8; 256] = {
    let mut t = [0; 256];
    let mut op = 0;
    while op < 256 {
        t[op] = clocks(op as u8).0 as u8;
        op += 1;
    }
    t
};

#[cfg(test)]
mod tests {
    use super::*;

    /// The sums the probe measured in one go, so that a changed split can't change them unnoticed.
    #[test]
    fn sums_measured_on_a_radio() {
        let sum = |ops: &[u8]| ops.iter().map(|&op| u32::from(CLOCKS[op as usize])).sum::<u32>();
        assert_eq!(sum(&[0x12, 0x22]), 13, "LCALL, RET");
        assert_eq!(sum(&[0xC0, 0xD0]), 9, "PUSH, POP");
        assert_eq!(sum(&[0x74, 0x75, 0x84]), 17, "MOV A,#; MOV B,#; DIV AB");
        assert_eq!(sum(&[0x7A]) + 20 * sum(&[0xDA]), 124, "MOV R2,#20; DJNZ R2,.");
        assert_eq!(sum(&[0x75]) + 20 * sum(&[0xD5]), 166, "MOV dir,#20; DJNZ dir,.");
        assert_eq!(sum(&[0x1F, 0xEF, 0x60, 0x00, 0x80]), 18, "a busy-wait loop: DEC, MOV, JZ, NOP, SJMP");
    }
}
