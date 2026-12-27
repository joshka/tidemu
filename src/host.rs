// SPDX-License-Identifier: MIT OR Apache-2.0
//! Scripted host side of the bootloader protocol (docs/hardware.md), modelled on nicsure's
//! flasher2.js: send A0 on the first A5, start blocks after 400 ms with no bytes from the radio,
//! then send each 36-byte block and wait for A3.

use crate::board::{Board, FSYS};

pub struct FlashHost {
    frames: Vec<Vec<u8>>, // [0] = A0, then blocks
    next: usize,
    seen_tx: usize,
    last_rx_from_radio: u64,
    state: State,
    pub acks: usize,
    pub done: bool,
    pub log: Vec<String>,
}

#[derive(PartialEq, Debug)]
enum State {
    WaitBeacon,
    WaitQuiet,
    WaitAck,
}

fn frame(kind: u8, blk: u16, data: &[u8]) -> Vec<u8> {
    let sum = data.iter().fold(0u8, |a, &b| a.wrapping_add(b));
    let mut f = vec![kind, (blk >> 8) as u8, blk as u8, sum];
    f.extend_from_slice(data);
    f
}

impl FlashHost {
    pub fn new(image: &[u8]) -> Self {
        let mut img = image.to_vec();
        if !img.len().is_multiple_of(32) {
            img.resize(img.len() + 32 - img.len() % 32, 0);
        }
        let mut a0 = vec![0x07, 0x74];
        a0.extend([0x55; 30]);
        let mut frames = vec![frame(0xA0, 0xEE74, &a0)];
        let n = img.len() / 32;
        for i in 0..n {
            frames.push(frame(if i == n - 1 { 0xA2 } else { 0xA1 }, i as u16, &img[i * 32..i * 32 + 32]));
        }
        FlashHost { frames, next: 0, seen_tx: 0, last_rx_from_radio: 0, state: State::WaitBeacon, acks: 0, done: false, log: Vec::new() }
    }

    /// Ignore radio output before `n` bytes of `uart1.tx` (bytes from before the flash started).
    pub fn skip_tx(&mut self, n: usize) {
        self.seen_tx = n;
    }

    pub fn blocks(&self) -> usize {
        self.frames.len() - 1
    }

    pub fn poll(&mut self, b: &mut Board) {
        if self.done {
            return;
        }
        let now = b.tsys;
        let new: Vec<u8> = b.uart1.tx[self.seen_tx..].to_vec();
        self.seen_tx = b.uart1.tx.len();
        if !new.is_empty() {
            self.last_rx_from_radio = now;
        }
        match self.state {
            State::WaitBeacon => {
                if new.contains(&0xA5) {
                    b.uart1.rx.extend(&self.frames[0]);
                    self.next = 1;
                    self.state = State::WaitQuiet;
                    self.log.push(format!("{:.3}s A5 seen, A0 sent", b.secs()));
                }
            }
            State::WaitQuiet => {
                if now - self.last_rx_from_radio > FSYS * 400 / 1000 && b.uart1.rx.is_empty() {
                    self.log.push(format!("{:.3}s quiet, sending blocks", b.secs()));
                    self.send(b);
                }
            }
            State::WaitAck => {
                if new.contains(&0xA3) {
                    self.acks += 1;
                    if self.next >= self.frames.len() {
                        self.done = true;
                        self.log.push(format!("{:.3}s all {} blocks acked", b.secs(), self.acks));
                    } else {
                        self.send(b);
                    }
                } else if now - self.last_rx_from_radio > FSYS && b.uart1.rx.is_empty() {
                    self.log.push(format!("{:.3}s no A3 for block {} after 1 s; giving up", b.secs(), self.next - 1));
                    self.done = true;
                }
            }
        }
    }

    fn send(&mut self, b: &mut Board) {
        b.uart1.rx.extend(&self.frames[self.next]);
        self.next += 1;
        self.last_rx_from_radio = b.tsys;
        self.state = State::WaitAck;
    }
}
