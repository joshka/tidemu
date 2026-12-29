// SPDX-License-Identifier: MIT OR Apache-2.0
//! The CMS80F261x SPI master driving the LCD ([S17] §21.4–5).

use super::{Board, SPCR, SPDR, SPSR};

const SPISIF: u8 = 0x80;
const WCOL: u8 = 0x40;
const SSCEN: u8 = 1;

/// At Fsys/4 a byte takes 35–38 system clocks from the end of the write to a read seeing SPISIF.
/// Waiting for the next bus clock edge, eight bits and three more clocks fits the TD-H3 screen
/// fills within 0.1%. How the clocks divide inside the chip is inferred (docs/accuracy.md).
const FLAG_DELAY: u64 = 3;

struct Transfer {
    /// The bus edge that selects the display. The first bit follows one system clock later.
    edge: u64,
    end: u64,
    dc: bool,
}

#[derive(Default)]
pub(super) struct Spi {
    /// D/C and data written by the running instruction. The write takes effect at its end.
    write: Option<(bool, u8)>,
    transfer: Option<Transfer>,
    flag_at: Option<u64>,
    seen: u8,
}

impl Board {
    pub(super) fn spi_status(&mut self) -> u8 {
        let status = self.s(SPSR);
        self.spi.seen = status & (SPISIF | WCOL);
        status
    }

    pub(super) fn spi_set_status(&mut self, value: u8) {
        // Only SSCEN is writable. We store it without modelling the NSS pins.
        *self.s_mut(SPSR) = self.s(SPSR) & (SPISIF | WCOL) | value & SSCEN;
    }

    /// A read of SPSR followed by either access to SPDR clears the flags [S17] §21.4.4.
    /// Assume a flag that arrived after the read survives.
    pub(super) fn spi_access(&mut self) {
        let seen = std::mem::take(&mut self.spi.seen);
        *self.s_mut(SPSR) &= !seen;
    }

    pub(super) fn spi_write(&mut self, value: u8) {
        self.spi_access();
        if self.s(SPCR) & 0x40 == 0 {
            self.note("SPDR write with SPI disabled".into());
            return;
        }
        self.spi.write = Some((self.lv(self.cfg.lcd_dc), value));
    }

    pub(super) fn spi_tick(&mut self) {
        // A new transfer can begin in the few clocks between the last bit and SPISIF.
        // Honour the previous flag first, even if this tick also finishes the new byte.
        if self.spi.flag_at.is_some_and(|t| self.tsys >= t) {
            *self.s_mut(SPSR) |= SPISIF;
            self.spi.flag_at = None;
        }
        if let Some(tx) = &self.spi.transfer {
            if self.tsys >= tx.end {
                self.lcd.byte(tx.dc, self.s(SPDR));
                let ready = tx.end + FLAG_DELAY;
                self.spi.transfer = None;
                if self.tsys >= ready {
                    *self.s_mut(SPSR) |= SPISIF;
                } else {
                    self.spi.flag_at = Some(ready);
                }
            }
        }

        let Some((dc, value)) = self.spi.write.take() else {
            return;
        };
        if let Some(tx) = &mut self.spi.transfer {
            // [S17] §21.5.1: before the first bit the last write wins. During the byte
            // the new write is lost, and the original transfer continues on schedule.
            if self.tsys > tx.edge {
                *self.s_mut(SPSR) |= WCOL;
                self.note("SPI write collision (WCOL): LCD byte dropped".into());
                return;
            }
            tx.dc = dc;
        } else {
            let control = self.s(SPCR);
            // SPR2, SPR1, SPR0 select Fsys/4 through Fsys/512 [S17] §21.4.1.
            let period = 4u64 << ((control >> 3 & 4) | (control & 3));
            let edge = self.tsys.next_multiple_of(period);
            self.spi.transfer = Some(Transfer {
                edge,
                end: edge + 8 * period,
                dc,
            });
        }
        // The screen has no return wire. Keep the last accepted byte for SPDR reads.
        *self.s_mut(SPDR) = value;
    }
}

#[cfg(test)]
mod tests {
    use crate::board::{Board, Machine, P0, P0TRIS, SPCR, SPDR, SPSR};
    use crate::cpu::Bus;

    fn display(code: &[u8]) -> Machine {
        let mut m = Machine::new(Board::new(code, Vec::new(), Vec::new()));
        let b = &mut m.board;
        b.sfr_write(SPCR, 0x50);
        b.sfr_write(P0, 0xBF);
        b.sfr_write(P0TRIS, 0x40); // LCD D/C low
        b.lcd.transfer = Some((0, 0));
        m
    }

    #[test]
    fn consecutive_writes_raise_wcol_and_only_send_the_first_command() {
        // Same pair of MOV SPDR,#imm instructions as the TD-H3 probe. Use opposite LCD commands to
        // tell them apart. The radio returned C0 after the first byte had finished.
        let code = [0x75, SPDR, 0x11, 0x75, SPDR, 0x10]; // wake, sleep
        let mut m = display(&code);
        m.step();
        m.step();
        let b = &mut m.board;
        assert_eq!(b.tsys, 12);
        assert_eq!(b.sfr_read(SPSR, false), 0x40);
        // First write at 6, next bus edge at 8, done flag at 8 + 32 + 3. No delay from the second write.
        b.tick(30);
        assert_eq!(b.sfr_read(SPSR, false), 0x40);
        b.tick(1);
        assert_eq!(b.sfr_read(SPSR, false), 0xC0);
        assert_eq!(b.lcd.transfer.unwrap().0, 1);
        assert!(!b.lcd.sleeping);
        assert!(b.notes.iter().any(|s| s.contains("WCOL")));
        b.sfr_write(SPDR, 0x10); // the status read and this write clear both flags
        b.tick(6);
        assert_eq!(b.sfr_read(SPSR, false), 0);
        b.tick(40);
        assert_eq!(b.sfr_read(SPSR, false), 0x80);
        assert!(b.lcd.sleeping);
    }

    #[test]
    fn status_flags_are_read_only_and_need_both_accesses_to_clear() {
        let mut b = display(&[]).board;
        b.sfr_write(SPSR, 0xFF);
        assert_eq!(b.sfr_read(SPSR, false), 1, "only SSCEN is writable");
        b.sfr_write(SPDR, 0x11);
        b.tick(6);
        b.tick(40);
        b.sfr_write(SPSR, 0);
        b.sfr_read(SPDR, false); // no status read since the write
        assert_eq!(b.sfr_read(SPSR, false), 0x80);
        assert_eq!(b.sfr_read(SPSR, false), 0x80);
        b.sfr_read(SPDR, false);
        assert_eq!(b.sfr_read(SPSR, false), 0);
    }

    #[test]
    fn the_last_write_before_the_first_bit_wins() {
        let mut b = display(&[]).board;
        b.sfr_write(SPDR, 0x10);
        b.tick(1);
        b.sfr_write(SPDR, 0x11);
        b.tick(3); // the bus clock edge at 4, before the first bit
        assert_eq!(b.lcd.transfer.unwrap().0, 0);
        b.tick(35);
        assert_eq!(b.sfr_read(SPSR, false), 0x80);
        assert_eq!(b.lcd.transfer.unwrap().0, 1);
        assert!(!b.lcd.sleeping);
    }

    #[test]
    fn a_write_at_the_first_bit_collides_and_reading_wcol_preserves_a_later_spisif() {
        let mut b = display(&[]).board;
        b.sfr_write(SPDR, 0x11);
        b.tick(1);
        b.sfr_write(SPDR, 0x10);
        b.tick(4); // this write ends one clock after the bus edge
        assert_eq!(b.sfr_read(SPSR, false), 0x40);
        b.tick(34);
        b.sfr_read(SPDR, false);
        assert_eq!(b.sfr_read(SPSR, false), 0x80);
        assert!(!b.lcd.sleeping);
    }

    #[test]
    fn a_new_byte_does_not_cancel_the_previous_completion_flag() {
        let mut b = display(&[]).board;
        b.sfr_write(SPDR, 0x11);
        b.tick(4);
        b.sfr_write(SPDR, 0x10);
        b.tick(32); // wake just left, its flag will be visible at clock 39
        assert!(!b.lcd.sleeping);
        assert_eq!(b.sfr_read(SPSR, false), 0);
        b.tick(32); // sleep has also left and its flag will be visible at 71
        assert!(b.lcd.sleeping);
        assert_eq!(b.sfr_read(SPSR, false), 0x80);
        b.sfr_read(SPDR, false);
        assert_eq!(b.sfr_read(SPSR, false), 0);
        b.tick(3);
        assert_eq!(b.sfr_read(SPSR, false), 0x80);
    }

    #[test]
    fn polling_with_and_without_a_status_write_matches_the_timed_screen_fills() {
        // Short and clear loops in docs/accuracy.md. Exercise the CPU, bus clock and flags
        // together, including the phase changes from the two nested DJNZs.
        for (clear, radio_us) in [(false, 39_630), (true, 43_730)] {
            // R4:R5 hold one pixel, R6:R7 count 64 blocks of 256 pixels.
            let mut code = vec![0x7C, 0x12, 0x7D, 0x34, 0x7E, 64, 0x7F, 0];
            let wait = [0xE5, SPSR, 0x30, 0xE7, 0xFB]; // MOV A,SPSR then JNB ACC.7 back to MOV
            let top = code.len();
            for op in [0x8C, 0x8D] {
                code.extend(wait);
                if clear {
                    code.extend([0x75, SPSR, 0]);
                }
                code.extend([op, SPDR]); // MOV SPDR,R4 or R5
            }
            for djnz in [0xDF, 0xDE] {
                let offset = top as i8 - (code.len() + 2) as i8;
                code.extend([djnz, offset as u8]);
            }
            code.extend(wait);

            let mut m = display(&code);
            m.board.sfr_write(SPDR, 0x2C); // RAMWR, then let it finish
            m.board.tick(6);
            m.board.tick(40);
            m.board.sfr_write(P0, 0xFF); // D/C high for pixels
            let start = m.board.tsys;
            while (m.cpu.pc as usize) < code.len() {
                assert!(m.board.tsys < crate::cpu::FSYS / 20, "still waiting after 50 ms");
                m.step();
            }
            assert!(m.board.notes.is_empty());
            assert_eq!(m.board.lcd.pixels, 128 * 128);
            // The probe also timed setting the window and entering and leaving the loop.
            let us = (m.board.tsys - start) * 1_000_000 / crate::cpu::FSYS;
            assert!(
                us.abs_diff(radio_us) <= 50,
                "clear={clear}, {us} us, expected about {radio_us}"
            );
        }
    }

    #[test]
    fn spi_rate_selects_the_clock_edge_and_the_duration_of_eight_bits() {
        for (bits, period) in [
            (0, 4),
            (1, 8),
            (2, 16),
            (3, 32),
            (0x20, 64),
            (0x21, 128),
            (0x22, 256),
            (0x23, 512),
        ] {
            let mut b = display(&[]).board;
            b.sfr_write(SPCR, 0x50 | bits);
            b.sfr_write(SPDR, 0x11);
            b.tick(1);
            // Wait until the first edge, then for all but one clock of the byte.
            b.tick(9 * period - 2);
            assert!(b.lcd.sleeping);
            b.tick(1);
            assert!(!b.lcd.sleeping);
            b.tick(2);
            assert_eq!(b.sfr_read(SPSR, false), 0);
            b.tick(1);
            assert_eq!(b.sfr_read(SPSR, false), 0x80);
        }
    }
}
