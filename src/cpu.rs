// SPDX-License-Identifier: MIT OR Apache-2.0
//! MCS-51 core with the Cmsemicon additions (CMS80F261x; same as the CMS8S family): dual DPTR selected by DPS (0x86) with
//! auto-increment/toggle (CMS8S6990C UM §1.6-1.7). Both were tried on a TD-H3 and work as here: MOVX @DPTR, INC DPTR and
//! MOV DPTR,# toggle, and MOVX and MOVC step. JMP @A+DPTR's toggling is from the manual only.
//!
//! Timing is approximate: one CPU cycle per instruction byte, plus one for a taken branch and
//! extra cycles for MUL/DIV/MOVX/MOVC. The board multiplies by `tsys_per_cycle`.

/// System clock, Hz. Emulated time is counted in these.
pub const FSYS: u64 = 48_000_000;

pub const ACC: u8 = 0xE0;
pub const B: u8 = 0xF0;
pub const PSW: u8 = 0xD0;
pub const SP: u8 = 0x81;
pub const DPL0: u8 = 0x82;
pub const DPH0: u8 = 0x83;
pub const DPL1: u8 = 0x84;
pub const DPH1: u8 = 0x85;
pub const DPS: u8 = 0x86;

const CY: u8 = 0x80;
const AC: u8 = 0x40;
const OV: u8 = 0x04;

/// What the core needs from the rest of the chip.
pub trait Bus {
    fn code(&self, a: u16) -> u8;
    /// Read a non-core SFR. `latch` is true for read-modify-write instructions, which read a
    /// port's output latch rather than its pins.
    fn sfr_read(&mut self, a: u8, latch: bool) -> u8;
    fn sfr_write(&mut self, a: u8, v: u8);
    fn xread(&mut self, a: u16) -> u8;
    fn xwrite(&mut self, a: u16, v: u8);
    /// Highest-priority pending enabled interrupt: (vector, priority 0/1). Honours EA.
    fn pending_irq(&mut self) -> Option<(u16, u8)>;
    /// Called when the core vectors to `vector` (clears auto-clearing flags such as TF0).
    fn irq_taken(&mut self, vector: u16);
    /// High address byte for MOVX @Ri, given the selected DPH. On a TD-H3, MOVX A,@R0 read page 0 for every P2, DPH0, DPH1
    /// and DPS tried, although the manual says DPH ([S17] §2.4). That @R1 and the writes do the same is inferred: nobody
    /// tried them, and the manual's example is a write. A board may override it to test other models.
    fn movx_ri_page(&mut self, _dph: u8) -> u8 {
        0
    }
}

pub struct Cpu {
    pub pc: u16,
    pub iram: [u8; 256],
    pub acc: u8,
    pub b: u8,
    pub psw: u8,
    pub sp: u8,
    pub dptr: [u16; 2],
    pub dps: u8,
    /// Interrupt levels currently in service (bit0 = low, bit1 = high).
    pub in_service: u8,
    /// Stack of in-service levels for RETI.
    isr_stack: Vec<u8>,
    pub cycles: u64,
    pub instructions: u64,
    /// Set by an illegal opcode (0xA5).
    pub fault: Option<String>,
}

impl Default for Cpu {
    fn default() -> Self {
        Self::new()
    }
}

impl Cpu {
    pub fn new() -> Self {
        Cpu {
            pc: 0,
            iram: [0; 256],
            acc: 0,
            b: 0,
            psw: 0,
            sp: 7,
            dptr: [0; 2],
            dps: 0,
            in_service: 0,
            isr_stack: Vec::new(),
            cycles: 0,
            instructions: 0,
            fault: None,
        }
    }

    pub fn reset(&mut self) {
        let iram = self.iram;
        *self = Cpu::new();
        self.iram = iram; // IRAM survives a reset; Keil startup clears it anyway
    }

    /// Interrupt nesting depth.
    pub fn isr_depth(&self) -> usize {
        self.isr_stack.len()
    }

    fn sel(&self) -> usize {
        (self.dps & 1) as usize
    }
    pub fn dptr(&self) -> u16 {
        self.dptr[self.sel()]
    }
    fn set_dptr(&mut self, v: u16) {
        let s = self.sel();
        self.dptr[s] = v;
    }

    /// DPS side effects after a MOVX/MOVC @DPTR (AU, ID1:0) and any DPTR instruction (TSL).
    fn dptr_post(&mut self, data_access: bool) {
        let s = self.sel();
        if data_access && self.dps & 0x10 != 0 {
            let dec = if s == 0 { self.dps & 0x40 != 0 } else { self.dps & 0x80 != 0 };
            self.dptr[s] = if dec { self.dptr[s].wrapping_sub(1) } else { self.dptr[s].wrapping_add(1) };
        }
        if self.dps & 0x20 != 0 {
            self.dps ^= 1;
        }
    }

    fn psw_value(&self) -> u8 {
        (self.psw & !1) | (self.acc.count_ones() as u8 & 1)
    }
    fn cy(&self) -> bool {
        self.psw & CY != 0
    }
    fn set_cy(&mut self, c: bool) {
        if c { self.psw |= CY } else { self.psw &= !CY }
    }
    fn bank(&self) -> u8 {
        self.psw & 0x18
    }
    fn reg(&self, n: u8) -> u8 {
        self.iram[(self.bank() + n) as usize]
    }
    fn set_reg(&mut self, n: u8, v: u8) {
        self.iram[(self.bank() + n) as usize] = v;
    }

    // ---- direct and bit addressing ----

    fn rd_direct<B_: Bus>(&mut self, bus: &mut B_, a: u8, latch: bool) -> u8 {
        if a < 0x80 {
            return self.iram[a as usize];
        }
        match a {
            ACC => self.acc,
            B => self.b,
            PSW => self.psw_value(),
            SP => self.sp,
            DPL0 => self.dptr[0] as u8,
            DPH0 => (self.dptr[0] >> 8) as u8,
            DPL1 => self.dptr[1] as u8,
            DPH1 => (self.dptr[1] >> 8) as u8,
            DPS => self.dps,
            _ => bus.sfr_read(a, latch),
        }
    }

    fn wr_direct<B_: Bus>(&mut self, bus: &mut B_, a: u8, v: u8) {
        if a < 0x80 {
            self.iram[a as usize] = v;
            return;
        }
        match a {
            ACC => self.acc = v,
            B => self.b = v,
            PSW => self.psw = v,
            SP => self.sp = v,
            DPL0 => self.dptr[0] = (self.dptr[0] & 0xFF00) | v as u16,
            DPH0 => self.dptr[0] = (self.dptr[0] & 0x00FF) | (v as u16) << 8,
            DPL1 => self.dptr[1] = (self.dptr[1] & 0xFF00) | v as u16,
            DPH1 => self.dptr[1] = (self.dptr[1] & 0x00FF) | (v as u16) << 8,
            DPS => self.dps = v,
            _ => bus.sfr_write(a, v),
        }
    }

    fn bit_addr(bit: u8) -> (u8, u8) {
        if bit < 0x80 {
            (0x20 + (bit >> 3), 1 << (bit & 7))
        } else {
            (bit & 0xF8, 1 << (bit & 7))
        }
    }
    fn rd_bit<B_: Bus>(&mut self, bus: &mut B_, bit: u8, latch: bool) -> bool {
        let (a, m) = Self::bit_addr(bit);
        self.rd_direct(bus, a, latch) & m != 0
    }
    fn wr_bit<B_: Bus>(&mut self, bus: &mut B_, bit: u8, v: bool) {
        let (a, m) = Self::bit_addr(bit);
        let old = self.rd_direct(bus, a, true);
        let new = if v { old | m } else { old & !m };
        self.wr_direct(bus, a, new);
    }

    fn ind(&self, i: u8) -> u8 {
        self.reg(i)
    }

    fn push(&mut self, v: u8) {
        self.sp = self.sp.wrapping_add(1);
        self.iram[self.sp as usize] = v;
    }
    fn pop(&mut self) -> u8 {
        let v = self.iram[self.sp as usize];
        self.sp = self.sp.wrapping_sub(1);
        v
    }
    fn push_pc(&mut self, pc: u16) {
        self.push(pc as u8);
        self.push((pc >> 8) as u8);
    }
    fn pop_pc(&mut self) -> u16 {
        let h = self.pop() as u16;
        let l = self.pop() as u16;
        (h << 8) | l
    }

    // ---- ALU ----

    fn add(&mut self, v: u8, c: bool) {
        let a = self.acc;
        let ci = c as u16;
        let r = a as u16 + v as u16 + ci;
        let ac = (a & 0xF) + (v & 0xF) + ci as u8 > 0xF;
        let c6 = (a & 0x7F) as u16 + (v & 0x7F) as u16 + ci > 0x7F;
        let c7 = r > 0xFF;
        self.psw &= !(CY | AC | OV);
        if c7 { self.psw |= CY }
        if ac { self.psw |= AC }
        if c6 != c7 { self.psw |= OV }
        self.acc = r as u8;
    }
    fn subb(&mut self, v: u8) {
        let a = self.acc;
        let ci = self.cy() as i16;
        let r = a as i16 - v as i16 - ci;
        let ac = ((a & 0xF) as i16 - (v & 0xF) as i16 - ci) < 0;
        let b6 = ((a & 0x7F) as i16 - (v & 0x7F) as i16 - ci) < 0;
        let b7 = r < 0;
        self.psw &= !(CY | AC | OV);
        if b7 { self.psw |= CY }
        if ac { self.psw |= AC }
        if b6 != b7 { self.psw |= OV }
        self.acc = r as u8;
    }

    fn fetch<B_: Bus>(&mut self, bus: &B_) -> u8 {
        let v = bus.code(self.pc);
        self.pc = self.pc.wrapping_add(1);
        v
    }

    fn rel(pc: u16, r: u8) -> u16 {
        pc.wrapping_add(r as i8 as i16 as u16)
    }

    /// Take a pending interrupt if its priority beats what's in service.
    pub fn check_irq<B_: Bus>(&mut self, bus: &mut B_) -> bool {
        if let Some((vec, prio)) = bus.pending_irq() {
            let level_bit = 1u8 << prio;
            // A request is taken only if no same-or-higher level is in service.
            if self.in_service >= level_bit {
                return false;
            }
            bus.irq_taken(vec);
            self.push_pc(self.pc);
            self.isr_stack.push(self.in_service);
            self.in_service |= level_bit;
            self.pc = vec;
            self.cycles += 4;
            return true;
        }
        false
    }

    /// Execute one instruction (or take an interrupt). Returns CPU cycles used.
    pub fn step<B_: Bus>(&mut self, bus: &mut B_) -> u32 {
        let c0 = self.cycles;
        if self.check_irq(bus) {
            return (self.cycles - c0) as u32;
        }
        let op = self.fetch(bus);
        let mut cyc: u32 = 1;
        self.instructions += 1;
        let lo = op & 0x0F;
        // Operand helper for the regular columns 0x?5..0x?F: direct, @R0, @R1, R0..R7.
        macro_rules! src {
            () => {{
                match lo {
                    5 => { let a = self.fetch(bus); cyc += 1; self.rd_direct(bus, a, false) }
                    6 | 7 => { let a = self.ind(lo & 1); self.iram[a as usize] }
                    _ => self.reg(lo - 8),
                }
            }};
        }
        match op {
            0x00 => {}
            // AJMP / ACALL
            o if o & 0x1F == 0x01 => {
                let a = self.fetch(bus);
                let tgt = (self.pc & 0xF800) | ((o as u16 >> 5) << 8) | a as u16;
                self.pc = tgt;
                cyc += 1;
            }
            o if o & 0x1F == 0x11 => {
                let a = self.fetch(bus);
                let tgt = (self.pc & 0xF800) | ((o as u16 >> 5) << 8) | a as u16;
                self.push_pc(self.pc);
                self.pc = tgt;
                cyc += 1;
            }
            0x02 => {
                let h = self.fetch(bus) as u16;
                let l = self.fetch(bus) as u16;
                self.pc = (h << 8) | l;
                cyc += 2;
            }
            0x12 => {
                let h = self.fetch(bus) as u16;
                let l = self.fetch(bus) as u16;
                self.push_pc(self.pc);
                self.pc = (h << 8) | l;
                cyc += 2;
            }
            0x22 => {
                self.pc = self.pop_pc();
                cyc += 1;
            }
            0x32 => {
                self.pc = self.pop_pc();
                self.in_service = self.isr_stack.pop().unwrap_or(0);
                cyc += 1;
            }
            0x03 => self.acc = self.acc.rotate_right(1),
            0x13 => {
                let c = self.cy();
                self.set_cy(self.acc & 1 != 0);
                self.acc = (self.acc >> 1) | if c { 0x80 } else { 0 };
            }
            0x23 => self.acc = self.acc.rotate_left(1),
            0x33 => {
                let c = self.cy();
                self.set_cy(self.acc & 0x80 != 0);
                self.acc = (self.acc << 1) | c as u8;
            }
            0x04 => self.acc = self.acc.wrapping_add(1),
            0x14 => self.acc = self.acc.wrapping_sub(1),
            0x05 | 0x15 => {
                let a = self.fetch(bus);
                let v = self.rd_direct(bus, a, true);
                let v = if op == 0x05 { v.wrapping_add(1) } else { v.wrapping_sub(1) };
                self.wr_direct(bus, a, v);
                cyc += 1;
            }
            0x06 | 0x07 | 0x16 | 0x17 => {
                let a = self.ind(op & 1) as usize;
                self.iram[a] = if op < 0x10 { self.iram[a].wrapping_add(1) } else { self.iram[a].wrapping_sub(1) };
            }
            0x08..=0x0F => { let n = op - 8; let v = self.reg(n).wrapping_add(1); self.set_reg(n, v) }
            0x18..=0x1F => { let n = op - 0x18; let v = self.reg(n).wrapping_sub(1); self.set_reg(n, v) }
            // JBC / JB / JNB
            0x10 | 0x20 | 0x30 => {
                let bit = self.fetch(bus);
                let r = self.fetch(bus);
                let v = self.rd_bit(bus, bit, op == 0x10);
                let jump = if op == 0x30 { !v } else { v };
                if op == 0x10 && v {
                    self.wr_bit(bus, bit, false);
                }
                if jump {
                    self.pc = Self::rel(self.pc, r);
                    cyc += 1;
                }
                cyc += 2;
            }
            // JC JNC JZ JNZ SJMP
            0x40 | 0x50 | 0x60 | 0x70 | 0x80 => {
                let r = self.fetch(bus);
                let jump = match op {
                    0x40 => self.cy(),
                    0x50 => !self.cy(),
                    0x60 => self.acc == 0,
                    0x70 => self.acc != 0,
                    _ => true,
                };
                if jump {
                    self.pc = Self::rel(self.pc, r);
                    cyc += 1;
                }
                cyc += 1;
            }
            // ADD ADDC SUBB ORL ANL XRL A,src
            0x24 | 0x34 | 0x44 | 0x54 | 0x64 | 0x94 => {
                let v = self.fetch(bus);
                cyc += 1;
                self.alu(op >> 4, v);
            }
            o if (0x25..=0x2F).contains(&o) || (0x35..=0x3F).contains(&o) || (0x45..=0x4F).contains(&o)
                || (0x55..=0x5F).contains(&o) || (0x65..=0x6F).contains(&o) || (0x95..=0x9F).contains(&o) =>
            {
                let v = src!();
                self.alu(o >> 4, v);
            }
            // ORL/ANL/XRL direct,A and direct,#data
            0x42 | 0x52 | 0x62 => {
                let a = self.fetch(bus);
                let v = self.rd_direct(bus, a, true);
                let r = match op { 0x42 => v | self.acc, 0x52 => v & self.acc, _ => v ^ self.acc };
                self.wr_direct(bus, a, r);
                cyc += 1;
            }
            0x43 | 0x53 | 0x63 => {
                let a = self.fetch(bus);
                let d = self.fetch(bus);
                let v = self.rd_direct(bus, a, true);
                let r = match op { 0x43 => v | d, 0x53 => v & d, _ => v ^ d };
                self.wr_direct(bus, a, r);
                cyc += 2;
            }
            0x72 | 0xA0 | 0x82 | 0xB0 => {
                let bit = self.fetch(bus);
                let v = self.rd_bit(bus, bit, false);
                let c = self.cy();
                self.set_cy(match op { 0x72 => c | v, 0xA0 => c | !v, 0x82 => c & v, _ => c & !v });
                cyc += 1;
            }
            0x73 => {
                self.pc = (self.acc as u16).wrapping_add(self.dptr());
                if self.dps & 0x20 != 0 { self.dps ^= 1 }
                cyc += 1;
            }
            0x74 => { self.acc = self.fetch(bus); cyc += 1 }
            0x75 => {
                let a = self.fetch(bus);
                let d = self.fetch(bus);
                self.wr_direct(bus, a, d);
                cyc += 2;
            }
            0x76 | 0x77 => { let d = self.fetch(bus); let a = self.ind(op & 1); self.iram[a as usize] = d; cyc += 1 }
            0x78..=0x7F => { let d = self.fetch(bus); self.set_reg(op - 0x78, d); cyc += 1 }
            0x83 => {
                let a = self.acc as u16;
                let pc = self.pc;
                self.acc = bus.code(pc.wrapping_add(a));
                cyc += 2;
            }
            0x84 => {
                if self.b == 0 {
                    self.psw |= OV;
                    self.set_cy(false);
                } else {
                    let (q, r) = (self.acc / self.b, self.acc % self.b);
                    self.acc = q;
                    self.b = r;
                    self.psw &= !(OV | CY);
                }
                cyc += 3;
            }
            0x85 => {
                let s = self.fetch(bus);
                let d = self.fetch(bus);
                let v = self.rd_direct(bus, s, false);
                self.wr_direct(bus, d, v);
                cyc += 2;
            }
            0x86 | 0x87 => {
                let d = self.fetch(bus);
                let v = self.iram[self.ind(op & 1) as usize];
                self.wr_direct(bus, d, v);
                cyc += 1;
            }
            0x88..=0x8F => {
                let d = self.fetch(bus);
                let v = self.reg(op - 0x88);
                self.wr_direct(bus, d, v);
                cyc += 1;
            }
            0x90 => {
                let h = self.fetch(bus) as u16;
                let l = self.fetch(bus) as u16;
                self.set_dptr((h << 8) | l);
                if self.dps & 0x20 != 0 { self.dps ^= 1 }
                cyc += 2;
            }
            0x92 => {
                let bit = self.fetch(bus);
                let c = self.cy();
                self.wr_bit(bus, bit, c);
                cyc += 1;
            }
            0x93 => {
                let a = self.dptr().wrapping_add(self.acc as u16);
                self.acc = bus.code(a);
                self.dptr_post(true);
                cyc += 2;
            }
            0xA2 => {
                let bit = self.fetch(bus);
                let v = self.rd_bit(bus, bit, false);
                self.set_cy(v);
                cyc += 1;
            }
            0xA3 => {
                let v = self.dptr().wrapping_add(1);
                self.set_dptr(v);
                if self.dps & 0x20 != 0 { self.dps ^= 1 }
            }
            0xA4 => {
                let r = self.acc as u16 * self.b as u16;
                self.acc = r as u8;
                self.b = (r >> 8) as u8;
                self.psw &= !(OV | CY);
                if r > 0xFF { self.psw |= OV }
                cyc += 3;
            }
            0xA5 => {
                self.fault = Some(format!("illegal opcode 0xA5 at {:#06X}", self.pc.wrapping_sub(1)));
            }
            0xA6 | 0xA7 => {
                let s = self.fetch(bus);
                let v = self.rd_direct(bus, s, false);
                let a = self.ind(op & 1);
                self.iram[a as usize] = v;
                cyc += 1;
            }
            0xA8..=0xAF => {
                let s = self.fetch(bus);
                let v = self.rd_direct(bus, s, false);
                self.set_reg(op - 0xA8, v);
                cyc += 1;
            }
            0xB2 => {
                let bit = self.fetch(bus);
                let v = self.rd_bit(bus, bit, true);
                self.wr_bit(bus, bit, !v);
                cyc += 1;
            }
            0xB3 => { let c = self.cy(); self.set_cy(!c) }
            // CJNE
            0xB4..=0xBF => {
                let (lhs, rhs) = match op {
                    0xB4 => { let d = self.fetch(bus); (self.acc, d) }
                    0xB5 => { let a = self.fetch(bus); (self.acc, self.rd_direct(bus, a, false)) }
                    0xB6 | 0xB7 => { let d = self.fetch(bus); (self.iram[self.ind(op & 1) as usize], d) }
                    _ => { let d = self.fetch(bus); (self.reg(op - 0xB8), d) }
                };
                let r = self.fetch(bus);
                self.set_cy(lhs < rhs);
                if lhs != rhs {
                    self.pc = Self::rel(self.pc, r);
                    cyc += 1;
                }
                cyc += 2;
            }
            0xC0 => {
                let a = self.fetch(bus);
                let v = self.rd_direct(bus, a, false);
                self.push(v);
                cyc += 1;
            }
            0xD0 => {
                let a = self.fetch(bus);
                let v = self.pop();
                self.wr_direct(bus, a, v);
                cyc += 1;
            }
            0xC2 | 0xD2 => {
                let bit = self.fetch(bus);
                self.wr_bit(bus, bit, op == 0xD2);
                cyc += 1;
            }
            0xC3 => self.set_cy(false),
            0xD3 => self.set_cy(true),
            0xC4 => self.acc = self.acc.rotate_left(4),
            0xC5 => {
                let a = self.fetch(bus);
                let v = self.rd_direct(bus, a, true);
                let acc = self.acc;
                self.wr_direct(bus, a, acc);
                self.acc = v;
                cyc += 1;
            }
            0xC6 | 0xC7 => {
                let a = self.ind(op & 1) as usize;
                std::mem::swap(&mut self.iram[a], &mut self.acc);
            }
            0xC8..=0xCF => {
                let n = op - 0xC8;
                let v = self.reg(n);
                let acc = self.acc;
                self.set_reg(n, acc);
                self.acc = v;
            }
            0xD4 => {
                let mut a = self.acc as u16;
                if a & 0xF > 9 || self.psw & AC != 0 { a += 6 }
                if a > 0xFF { self.set_cy(true) }
                if (a & 0x1F0) > 0x90 || self.cy() { a += 0x60 }
                if a > 0xFF { self.set_cy(true) }
                self.acc = a as u8;
            }
            0xD5 => {
                let a = self.fetch(bus);
                let r = self.fetch(bus);
                let v = self.rd_direct(bus, a, true).wrapping_sub(1);
                self.wr_direct(bus, a, v);
                if v != 0 {
                    self.pc = Self::rel(self.pc, r);
                    cyc += 1;
                }
                cyc += 2;
            }
            0xD6 | 0xD7 => {
                let a = self.ind(op & 1) as usize;
                let m = self.iram[a];
                self.iram[a] = (m & 0xF0) | (self.acc & 0x0F);
                self.acc = (self.acc & 0xF0) | (m & 0x0F);
            }
            0xD8..=0xDF => {
                let r = self.fetch(bus);
                let n = op - 0xD8;
                let v = self.reg(n).wrapping_sub(1);
                self.set_reg(n, v);
                if v != 0 {
                    self.pc = Self::rel(self.pc, r);
                    cyc += 1;
                }
                cyc += 1;
            }
            0xE0 => {
                let a = self.dptr();
                self.acc = bus.xread(a);
                self.dptr_post(true);
                cyc += 1;
            }
            0xE2 | 0xE3 => {
                let a = self.xaddr_ri(bus, op & 1);
                self.acc = bus.xread(a);
                cyc += 1;
            }
            0xF0 => {
                let a = self.dptr();
                let v = self.acc;
                bus.xwrite(a, v);
                self.dptr_post(true);
                cyc += 1;
            }
            0xF2 | 0xF3 => {
                let a = self.xaddr_ri(bus, op & 1);
                let v = self.acc;
                bus.xwrite(a, v);
                cyc += 1;
            }
            0xE4 => self.acc = 0,
            0xE5 => {
                let a = self.fetch(bus);
                self.acc = self.rd_direct(bus, a, false);
                cyc += 1;
            }
            0xE6 | 0xE7 => self.acc = self.iram[self.ind(op & 1) as usize],
            0xE8..=0xEF => self.acc = self.reg(op - 0xE8),
            0xF4 => self.acc = !self.acc,
            0xF5 => {
                let a = self.fetch(bus);
                let v = self.acc;
                self.wr_direct(bus, a, v);
                cyc += 1;
            }
            0xF6 | 0xF7 => { let a = self.ind(op & 1); self.iram[a as usize] = self.acc }
            0xF8..=0xFF => { let v = self.acc; self.set_reg(op - 0xF8, v) }
            _ => unreachable!("opcode {op:#04X}"),
        }
        self.cycles += cyc as u64;
        cyc
    }

    /// MOVX @Ri address. The high byte is the bus's choice ([`Bus::movx_ri_page`]).
    fn xaddr_ri<B_: Bus>(&self, bus: &mut B_, i: u8) -> u16 {
        let hi = bus.movx_ri_page((self.dptr() >> 8) as u8);
        (hi as u16) << 8 | self.ind(i) as u16
    }

    fn alu(&mut self, kind: u8, v: u8) {
        match kind {
            2 => self.add(v, false),
            3 => { let c = self.cy(); self.add(v, c) }
            4 => self.acc |= v,
            5 => self.acc &= v,
            6 => self.acc ^= v,
            9 => self.subb(v),
            _ => unreachable!(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rom(Vec<u8>, [u8; 128], Vec<u8>);
    impl Bus for Rom {
        fn code(&self, a: u16) -> u8 {
            *self.0.get(a as usize).unwrap_or(&0)
        }
        fn sfr_read(&mut self, a: u8, _latch: bool) -> u8 {
            self.1[(a - 0x80) as usize]
        }
        fn sfr_write(&mut self, a: u8, v: u8) {
            self.1[(a - 0x80) as usize] = v;
        }
        fn xread(&mut self, a: u16) -> u8 {
            self.2[a as usize]
        }
        fn xwrite(&mut self, a: u16, v: u8) {
            self.2[a as usize] = v;
        }
        fn pending_irq(&mut self) -> Option<(u16, u8)> {
            None
        }
        fn irq_taken(&mut self, _v: u16) {}
    }

    fn run(code: &[u8], steps: usize) -> (Cpu, Rom) {
        let mut bus = Rom(code.to_vec(), [0; 128], vec![0; 0x10000]);
        let mut cpu = Cpu::new();
        for _ in 0..steps {
            cpu.step(&mut bus);
        }
        (cpu, bus)
    }

    #[test]
    fn add_flags_and_da() {
        // MOV A,#0x59; ADD A,#0x38; DA A  -> 0x97 BCD
        let (c, _) = run(&[0x74, 0x59, 0x24, 0x38, 0xD4], 3);
        assert_eq!(c.acc, 0x97);
        // MOV A,#0x80; ADD A,#0x80 -> 0, CY and OV set
        let (c, _) = run(&[0x74, 0x80, 0x24, 0x80], 2);
        assert_eq!((c.acc, c.psw & (CY | OV)), (0, CY | OV));
    }

    #[test]
    fn subb_borrow() {
        // SETB C; MOV A,#0x10; SUBB A,#0x01 -> 0x0E, AC set, no CY
        let (c, _) = run(&[0xD3, 0x74, 0x10, 0x94, 0x01], 3);
        assert_eq!(c.acc, 0x0E);
        assert_eq!(c.psw & (CY | AC), AC);
    }

    #[test]
    fn dual_dptr_and_movx_ri_page() {
        // MOV DPTR,#0x1234; MOV DPS,#1; MOV DPTR,#0x0F00; MOV R0,#0x05; MOV A,#0xAB; MOVX @R0,A
        let code = [0x90, 0x12, 0x34, 0x75, 0x86, 0x01, 0x90, 0x0F, 0x00, 0x78, 0x05, 0x74, 0xAB, 0xF2];
        let (c, bus) = run(&code, 6);
        assert_eq!(c.dptr, [0x1234, 0x0F00]);
        assert_eq!(bus.2[0x0005], 0xAB, "MOVX @Ri always uses page 0");
    }

    #[test]
    fn call_ret_and_cjne() {
        // LCALL 0x0010 ... at 0x10: MOV R7,#3; DJNZ R7,$; RET
        let mut code = vec![0x12, 0x00, 0x10, 0x00];
        code.resize(0x10, 0);
        code.extend([0x7F, 0x03, 0xDF, 0xFE, 0x22]);
        let (c, _) = run(&code, 1 + 1 + 3 + 1);
        assert_eq!((c.pc, c.sp, c.reg(7)), (3, 7, 0));
    }
}
