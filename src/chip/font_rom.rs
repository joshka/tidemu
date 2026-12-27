// SPDX-License-Identifier: MIT OR Apache-2.0
//! GT21L16S2Y font ROM: the glyphs stock firmware draws with.

/// GT21L16S2Y serial font ROM: READ (0x03) and FAST_READ (0x0B, one dummy byte).
pub struct FontRom {
    pub data: Vec<u8>,
    cs: bool,
    sclk: bool,
    shift: u32,
    bits: u32,
    cmd: u8,
    addr: u32,
    out_bit: u32,
    pub so: bool,
    pub reads: u64,
    pub last_addr: u32,
}

impl FontRom {
    /// Load nicsure's dump: `rom[a] = dump[a - 1]`, rom[0] missing.
    pub fn from_nicsure_dump(dump: &[u8]) -> Vec<u8> {
        let mut rom = vec![0u8; 0x80000];
        let n = dump.len().min(0x80000 - 1);
        rom[1..1 + n].copy_from_slice(&dump[..n]);
        rom
    }

    pub fn new(data: Vec<u8>) -> Self {
        FontRom { data, cs: true, sclk: false, shift: 0, bits: 0, cmd: 0, addr: 0, out_bit: 0, so: true, reads: 0, last_addr: 0 }
    }
    fn header_bits(&self) -> u32 {
        if self.cmd == 0x0B { 40 } else { 32 }
    }
    fn data_bit(&self) -> bool {
        let n = self.out_bit;
        // The ROM is 512 KB; higher addresses alias.
        let a = (self.addr.wrapping_add(n / 8) & 0x7FFFF) as usize;
        let b = self.data.get(a).copied().unwrap_or(0xFF);
        b & (0x80 >> (n % 8)) != 0
    }
    pub fn update(&mut self, cs: bool, sclk: bool, si: bool) {
        if cs {
            self.cs = true;
            self.sclk = sclk;
            return;
        }
        if self.cs {
            // CS# fell: new transaction.
            self.cs = false;
            self.bits = 0;
            self.shift = 0;
            self.cmd = 0;
            self.out_bit = 0;
        }
        let rise = sclk && !self.sclk;
        let fall = !sclk && self.sclk;
        self.sclk = sclk;
        let hb = self.header_bits();
        if rise {
            if self.bits < hb {
                self.shift = (self.shift << 1) | si as u32;
                self.bits += 1;
                if self.bits == 8 {
                    self.cmd = self.shift as u8;
                }
                if self.bits == 32 {
                    self.addr = self.shift & 0xFF_FFFF;
                    self.last_addr = self.addr;
                    self.reads += 1;
                    if self.data.is_empty() && self.reads == 1 {
                        // Every glyph reads 0xFF: ROM-font images then draw blank and ~7x slower (rust51, O22).
                        crate::diag!("tidemu: the firmware reads the font ROM but no dump was given (--font / `font`); glyphs read 0xFF");
                    }
                }
            } else {
                self.out_bit += 1;
            }
        } else if fall && self.bits >= self.header_bits() {
            self.so = self.data_bit();
        }
    }
}
