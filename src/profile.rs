// SPDX-License-Identifier: MIT OR Apache-2.0
//! Opt-in scenario measurements. Clock attribution is exclusive; interrupt dispatch and simulated
//! holds have separate buckets. Timing uses the same observer as the headless `--timing` route.
use crate::board::{Machine, FSYS};
use crate::timing::Timing;
use std::collections::BTreeMap;
use std::path::Path;

pub struct Profile {
    clocks: Vec<(u64, u64)>,
    timing: Timing,
    peak_sp: u8,
    lcd_transfer: (u64, u64),
    scopes: Option<CallScopes>,
}

impl Profile {
    pub fn new(loop_pc: u16) -> Self {
        Self {
            clocks: vec![(0, 0); 0x10002],
            timing: Timing::new(loop_pc),
            peak_sp: 0,
            lcd_transfer: (0, 0xcbf29ce484222325),
            scopes: std::env::var("TIDEMU_PROFILE_SCOPE")
                .ok()
                .map(|pc| CallScopes {
                    entry: u16::from_str_radix(pc.trim_start_matches("0x"), 16)
                        .expect("TIDEMU_PROFILE_SCOPE must be a hexadecimal function address"),
                    calls: Vec::new(),
                }),
        }
    }

    pub fn run_until(&mut self, m: &mut Machine, seconds: f64) -> Result<(), String> {
        m.board.lcd.transfer.get_or_insert(self.lcd_transfer);
        let end = (seconds * FSYS as f64) as u64;
        while m.board.tsys < end {
            let (pc, t0, depth, instructions) = (
                m.cpu.pc,
                m.board.tsys,
                m.cpu.isr_depth(),
                m.cpu.instructions,
            );
            if let Some(scopes) = &mut self.scopes {
                scopes.enter(m);
            }
            m.step();
            let next_depth = m.cpu.isr_depth();
            let bucket = if next_depth > depth {
                0x10001
            } else if instructions == m.cpu.instructions {
                0x10000
            } else {
                u32::from(pc)
            };
            if let Some(scopes) = &mut self.scopes {
                scopes.account(m, bucket, m.board.tsys - t0, depth, next_depth);
            }
            let entry = &mut self.clocks[bucket as usize];
            entry.0 += m.board.tsys - t0;
            entry.1 += 1;
            self.peak_sp = self.peak_sp.max(m.cpu.sp);
            self.timing.step(
                pc,
                t0,
                m.board.tsys,
                m.cpu.pc,
                m.board.sfr[0x28],
                depth,
                next_depth,
            );
            if let Some(f) = m.cpu.fault.take() {
                return Err(f);
            }
        }
        self.lcd_transfer = m.board.lcd.transfer.unwrap();
        Ok(())
    }

    pub fn write(&self, m: &Machine, path: &Path) -> Result<(), String> {
        let mut out = self.timing.report(FSYS);
        out += &format!(
            "peak-sp: {}\nstack-free: {}\nresets: {}\n",
            self.peak_sp,
            255 - self.peak_sp,
            m.resets.len()
        );
        // Compare observable settled state, never compiler-specific RAM layouts or program counters.
        let lcd = m.board.lcd.glass_565();
        let pixels: Vec<u8> = lcd.iter().flat_map(|p| p.to_le_bytes()).collect();
        out += &format!(
            "end-state: lcd={:016x},eeprom={:016x},hz={},latch={:02x?},tris={:02x?}\n",
            hash(&pixels),
            hash(&m.board.eeprom.dev.mem),
            m.board.tuned_hz(),
            m.board.latch,
            m.board.tris
        );
        out += &format!(
            "lcd-transfer: {} {:016x}\nlcd-pixels: {}\nlcd-frames: {}\n",
            self.lcd_transfer.0, self.lcd_transfer.1, m.board.lcd.pixels, m.board.lcd.frames
        );
        if let Some(scopes) = &self.scopes {
            for (index, call) in scopes.calls.iter().enumerate() {
                out += &format!(
                    "scope {index} entry={:04X} return={:04X} sp={:02X} complete={} irq={} regs={:02X?} dptr={:04X} stack={:02X?}\n",
                    scopes.entry, call.return_pc, call.sp, call.complete, call.irq,
                    call.regs, call.dptr, call.stack
                );
                for (pc, (clocks, hits)) in &call.clocks {
                    out += &format!("scope-pc {index} {pc:05X} {clocks} {hits}\n");
                }
            }
        }
        for (pc, (clocks, hits)) in self.clocks.iter().enumerate() {
            if *clocks == 0 {
                continue;
            }
            out += &format!("pc {pc:05X} {clocks}\nhits {pc:05X} {hits}\n");
        }
        std::fs::write(path, out).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// Nonrecursive foreground function scopes. Return-address/SP matching includes tail calls.
/// IRQ execution is separate; foreground PC buckets sum to the inclusive foreground cost.
struct CallScopes {
    entry: u16,
    calls: Vec<CallScope>,
}

struct CallScope {
    return_pc: u16,
    sp: u8,
    regs: [u8; 8],
    dptr: u16,
    stack: Vec<u8>,
    clocks: BTreeMap<u32, (u64, u64)>,
    irq: u64,
    complete: bool,
}

impl CallScopes {
    fn enter(&mut self, m: &Machine) {
        if m.cpu.pc != self.entry || m.cpu.isr_depth() != 0 {
            return;
        }
        if let Some(call) = self.calls.last().filter(|call| !call.complete) {
            // An IRQ may vector before the entry instruction, then return to that same PC.
            // A tail jump back to the entry is also part of the existing invocation.
            assert_eq!(
                call.sp, m.cpu.sp,
                "recursive TIDEMU_PROFILE_SCOPE is unsupported"
            );
            return;
        }
        let sp = m.cpu.sp;
        let bank = usize::from(m.cpu.psw & 0x18);
        self.calls.push(CallScope {
            return_pc: u16::from_le_bytes([
                m.cpu.iram[usize::from(sp.wrapping_sub(1))],
                m.cpu.iram[usize::from(sp)],
            ]),
            sp,
            regs: m.cpu.iram[bank..bank + 8].try_into().unwrap(),
            dptr: m.cpu.dptr[usize::from(m.cpu.dps & 1)],
            stack: (0..8)
                .map(|i| m.cpu.iram[usize::from(sp.wrapping_sub(i))])
                .collect(),
            clocks: BTreeMap::new(),
            irq: 0,
            complete: false,
        });
    }

    fn account(&mut self, m: &Machine, pc: u32, clocks: u64, depth: usize, next_depth: usize) {
        let Some(call) = self.calls.last_mut().filter(|call| !call.complete) else {
            return;
        };
        if depth != 0 || next_depth != 0 {
            call.irq += clocks;
        } else {
            let entry = call.clocks.entry(pc).or_default();
            entry.0 += clocks;
            entry.1 += 1;
        }
        call.complete =
            next_depth == 0 && m.cpu.pc == call.return_pc && m.cpu.sp == call.sp.wrapping_sub(2);
    }
}

fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Board;

    #[test]
    fn scopes_include_tail_calls_and_exclude_caller() {
        // MOV SP,#7F; LCALL 0009; SJMP $; NOP; INC A; LJMP 000D; NOP; RET.
        let app = [
            0x75, 0x81, 0x7f, 0x12, 0, 9, 0x80, 0xfe, 0, 0x04, 0x02, 0, 0x0d, 0, 0x22,
        ];
        let mut m = Machine::new(Board::new(&app, Vec::new(), Vec::new()));
        let mut p = Profile::new(6);
        p.scopes = Some(CallScopes {
            entry: 9,
            calls: Vec::new(),
        });
        p.run_until(&mut m, 0.001).unwrap();
        let calls = &p.scopes.as_ref().unwrap().calls;
        assert_eq!(calls.len(), 1);
        let call = &calls[0];
        assert!(call.complete);
        assert_eq!((call.return_pc, call.sp, call.irq), (6, 0x81, 0));
        assert_eq!(
            call.clocks.keys().copied().collect::<Vec<_>>(),
            [9, 10, 13, 14]
        );
        for (pc, cost) in &call.clocks {
            assert_eq!(*cost, p.clocks[*pc as usize]);
        }
    }

    #[test]
    fn scope_separates_irq_dispatch_body_and_reti() {
        let mut m = Machine::new(Board::new(&[0], Vec::new(), Vec::new()));
        m.cpu.sp = 0x81;
        m.cpu.iram[0x80] = 0x20;
        let mut scopes = CallScopes {
            entry: 0,
            calls: Vec::new(),
        };
        scopes.enter(&m);
        scopes.account(&m, 0x10001, 4, 0, 1);
        scopes.account(&m, 0x0b, 8, 1, 1);
        scopes.account(&m, 0x0c, 4, 1, 0);
        scopes.enter(&m); // RETI resumes entry without creating a second invocation.
        assert_eq!(scopes.calls.len(), 1);
        m.cpu.pc = 0x20;
        m.cpu.sp = 0x7f;
        scopes.account(&m, 0x10, 4, 0, 0);
        let call = &scopes.calls[0];
        assert!(call.complete);
        assert_eq!(call.irq, 16);
        assert_eq!(call.clocks.get(&0x10), Some(&(4, 1)));
        assert_eq!(call.clocks.len(), 1);
    }

    #[test]
    fn observer_preserves_execution_and_accounts_for_every_clock() {
        // MOV SP,#7F; INC A; SJMP back to INC A.
        let app = [0x75, 0x81, 0x7f, 0x04, 0x80, 0xfd];
        let mut plain = Machine::new(Board::new(&app, Vec::new(), Vec::new()));
        let mut measured = Machine::new(Board::new(&app, Vec::new(), Vec::new()));
        let mut p = Profile::new(3);
        plain.run_until(0.001).unwrap();
        p.run_until(&mut measured, 0.001).unwrap();
        assert_eq!(plain.cpu.pc, measured.cpu.pc);
        assert_eq!(plain.cpu.acc, measured.cpu.acc);
        assert_eq!(plain.cpu.instructions, measured.cpu.instructions);
        assert_eq!(plain.board.tsys, measured.board.tsys);
        assert_eq!(
            p.clocks.iter().map(|v| v.0).sum::<u64>(),
            measured.board.tsys
        );
        assert_eq!(p.peak_sp, 0x7f);
    }
}
