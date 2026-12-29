// SPDX-License-Identifier: MIT OR Apache-2.0
//! TD-H3 I²C1 at the MCU pins. No direct calls to the FM chip's register interface.

use super::{Board, Machine, P3, P3TRIS, P4, P4TRIS};
use crate::cpu::Bus;

const SDA: u8 = 0x40;
const SCL: u8 = 0x80;

struct Master {
    board: Board,
    drive_ones: bool,
}

impl Master {
    fn new(released_low: bool, drive_ones: bool) -> Self {
        let mut b = Board::new(&[0xA2, 0xB6], Vec::new(), Vec::new()); // MOV C,P3.6
        b.fm_sda_low = released_low;
        let mut board = Machine::new(b).board;
        board.sfr_write(P3, 0);
        board.sfr_write(P3TRIS, SCL | SDA);
        Self { board, drive_ones }
    }

    fn clock(&mut self, high: bool) {
        let data = self.board.latch[3] & SDA;
        self.board.sfr_write(P3, data | if high { SCL } else { 0 });
    }

    fn data(&mut self, high: bool) {
        if high && !self.drive_ones {
            self.release();
        } else {
            let clock = self.board.latch[3] & SCL;
            self.board.sfr_write(P3, clock | if high { SDA } else { 0 });
            self.board.sfr_write(P3TRIS, SCL | SDA);
        }
    }

    fn release(&mut self) {
        self.board.sfr_write(P3TRIS, SCL);
    }

    fn start(&mut self) {
        self.data(true);
        self.clock(true);
        self.data(false);
        self.clock(false);
    }

    fn stop(&mut self) {
        self.data(false);
        self.clock(true);
        self.data(true);
        self.clock(false);
        self.data(false);
    }

    fn sample(&mut self) -> bool {
        self.board.sfr_read(P3, false) & SDA != 0
    }

    /// Return the chip's ACK separately from what the MCU samples as an ACK.
    fn send(&mut self, byte: u8) -> (bool, bool) {
        for i in (0..8).rev() {
            self.data(byte & (1 << i) != 0);
            self.clock(true);
            self.clock(false);
        }
        self.release();
        self.clock(true);
        let ack = (!self.board.i2c1.sda_out(), !self.sample());
        self.clock(false);
        ack
    }

    /// A 1 from the receiver means it has released SDA. Sample the pin independently.
    fn receive(&mut self, last: bool) -> (u8, u8) {
        self.release();
        let (mut chip, mut pin) = (0, 0);
        for _ in 0..8 {
            self.clock(true);
            chip = chip << 1 | self.board.i2c1.sda_out() as u8;
            pin = pin << 1 | self.sample() as u8;
            self.clock(false);
        }
        self.data(last);
        self.clock(true);
        self.clock(false);
        self.release();
        (chip, pin)
    }
}

#[test]
fn a_released_one_needs_a_pull_up_even_to_start() {
    for low in [false, true] {
        for drive in [false, true] {
            let mut m = Master::new(low, drive);
            m.start();
            let arrives = drive || !low;
            for byte in [0x20, 0xD2, 0xE1, 0x20, 0x58] {
                assert_eq!(m.send(byte), (arrives, true), "low={low}, drive={drive}");
            }
            m.stop();
            let chip = &m.board.i2c1.dev;
            if !arrives {
                assert!(chip.seen.is_empty(), "no START, got {:?}", chip.seen);
                assert!(chip.log.is_empty());
                continue;
            }
            assert_eq!(chip.log.len(), 2);
            assert!(chip.audible());
            assert_eq!(chip.tuned_khz(), 88_900);
            m.board.tick(3_000_000); // tune finished
            m.start();
            assert_eq!(m.send(0x21), (true, true));
            for (expected, last) in [(0x40, false), (0x81, true)] {
                // STC + channel 129
                let (chip, pin) = m.receive(last);
                assert_eq!(chip, expected);
                assert_eq!(pin, if low { 0 } else { chip });
            }
            m.stop();
        }
    }
}

#[test]
fn a_released_nack_can_be_seen_as_an_ack() {
    for low in [false, true] {
        for drive in [false, true] {
            let mut m = Master::new(low, true);
            m.start();
            assert_eq!(m.send(0x21), (true, true));
            m.drive_ones = drive;
            m.receive(true);
            // If the chip heard an ACK it is sending the next byte's first bit (zero).
            assert_eq!(m.board.i2c1.sda_out(), drive || !low);
        }
    }
}

#[test]
fn a_driven_address_does_not_make_released_payload_bits_high() {
    let mut m = Master::new(true, true);
    m.start();
    assert_eq!(m.send(0x20), (true, true));
    m.drive_ones = false;
    assert_eq!(m.send(0xD2), (true, true));
    assert_eq!(m.send(0xE1), (true, true));
    // The chip ACKed the bytes it actually got.
    assert_eq!(m.board.i2c1.dev.log, [(0.0, 0x02, 0)]);
}

#[test]
fn a_device_low_is_visible_on_the_wire_even_against_a_high_latch() {
    for low in [false, true] {
        let mut m = Master::new(low, true);
        m.start();
        assert_eq!(m.send(0x21), (true, true));
        assert!(!m.board.i2c1.sda_out()); // REG_0A bit 15 is zero.
        m.data(true);
        assert!(m.sample()); // Output reads the latch.
        assert_eq!(m.board.pins_in[3] & SDA, 0);
        m.release();
        assert!(!m.sample()); // Input reads the wire.
    }
}

#[test]
fn u4_and_the_cpu_see_the_same_wire_even_if_the_latch_is_high() {
    for low in [false, true] {
        let mut m = Master::new(low, true);
        m.board.trace_u4 = true;
        m.board.sfr_write(P4, 0);
        m.board.sfr_write(P4TRIS, 4);
        m.data(true);
        m.board.sfr_write(P4, 4);
        assert!(m.sample());
        assert!(m.board.u4_edges.last().unwrap().2);
        m.board.sfr_write(P4, 0);
        m.release();
        m.board.sfr_write(P4, 4);
        assert_ne!(m.board.sfr_read(P3, true) & SDA, 0);
        assert_eq!(m.sample(), !low);
        assert_eq!(m.board.u4_edges.last().unwrap().2, !low);
        let assumption = if low { "fm-sda-low" } else { "fm-sda-readback" };
        assert_eq!(m.board.assumptions[assumption].1, 1);
    }
}

#[test]
fn the_low_wire_option_is_specific_to_the_h3() {
    for cfg in crate::boards::BOARDS {
        if cfg.name == "td-h3" {
            continue;
        }
        let mut b = Board::with_config(&[0], Vec::new(), Vec::new(), cfg);
        b.fm_sda_low = true;
        let b = Machine::new(b).board;
        assert!(b.lv((3, 6)) && b.lv(cfg.i2c1.1), "{}", cfg.name);
    }
}

#[test]
fn power_cycling_does_not_create_a_start_on_the_low_wire() {
    let mut b = Board::new(&[0], Vec::new(), Vec::new());
    b.fm_sda_low = true;
    b.tsys = 48_000_000; // Power cycling preserves scenario time.
    let mut b = Machine::new(b).board;
    // Font traffic on P3.7 with SDA left alone must not look like an address.
    b.sfr_write(P3TRIS, SCL);
    for _ in 0..9 {
        b.sfr_write(P3, 0);
        b.sfr_write(P3, SCL);
    }
    assert!(b.i2c1.dev.seen.is_empty());
}
