// SPDX-License-Identifier: MIT OR Apache-2.0
//! ST7735S display controller: commands in, pixels on the glass out.

pub const GRAM_W: usize = 132;
pub const GRAM_H: usize = 162;

/// ST7735S command decoder. `canvas` is the firmware's (column, page) address space (256 × 256,
/// for debugging); `gram` is the controller's 132 × 162 memory with MADCTL applied.
pub struct Lcd {
    /// Optional (byte count, hash) of command/data transfers for matched-work measurements.
    pub transfer: Option<(u64, u64)>,
    pub canvas: Vec<u16>, // 256 × 256
    pub gram: Vec<u16>,
    pub madctl: u8,
    pub colmod: u8,
    pub sleeping: bool,
    pub display_on: bool,
    pub inverted: bool,
    cmd: u8,
    args: Vec<u8>,
    xs: u16,
    xe: u16,
    ys: u16,
    ye: u16,
    cx: u16,
    cy: u16,
    hi: Option<u8>,
    pub pixels: u64,
    pub frames: u64,
    pub cmd_log: Vec<(u8, Vec<u8>)>,
    pub log_cmds: bool,
    pub bounds: (u16, u16, u16, u16),
    pub short_params: u64,
    pub offscreen: u64,
    /// Bumped on every pixel write, for redraw detection.
    pub gen: u64,
    /// Vertical scroll: top fixed area, scroll area, bottom fixed area, scroll start (native rows).
    pub tfa: u16,
    pub vsa: u16,
    pub bfa: u16,
    pub ssa: u16,
    pub scroll_on: bool,
    /// Which way the glass sits on GRAM: 0 = TD-H3, 1 = H8 (boards.rs `glass_mode`).
    pub glass_mode: u8,
}

impl Lcd {
    pub fn new() -> Self {
        Lcd {
            transfer: None,
            canvas: vec![0; 256 * 256],
            gram: vec![0; GRAM_W * GRAM_H],
            madctl: 0,
            colmod: 0x06,
            sleeping: true,
            display_on: false,
            inverted: false,
            cmd: 0,
            args: Vec::new(),
            xs: 0,
            xe: 131,
            ys: 0,
            ye: 161,
            cx: 0,
            cy: 0,
            hi: None,
            pixels: 0,
            frames: 0,
            cmd_log: Vec::new(),
            log_cmds: false,
            bounds: (u16::MAX, u16::MAX, 0, 0),
            short_params: 0,
            offscreen: 0,
            gen: 0,
            tfa: 0,
            vsa: GRAM_H as u16,
            bfa: 0,
            ssa: 0,
            scroll_on: false,
            glass_mode: 0,
        }
    }

    pub fn reset(&mut self) {
        let canvas = std::mem::take(&mut self.canvas);
        let gram = std::mem::take(&mut self.gram);
        let log = std::mem::take(&mut self.cmd_log);
        let lc = self.log_cmds;
        let transfer = self.transfer;
        *self = Lcd::new();
        self.canvas = canvas;
        self.gram = gram;
        self.cmd_log = log;
        self.log_cmds = lc;
        self.transfer = transfer;
    }

    pub fn byte(&mut self, dc: bool, b: u8) {
        if let Some((count, hash)) = self.transfer.as_mut() {
            *count += 1;
            for byte in [u8::from(dc), b] {
                *hash = (*hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
            }
        }
        if !dc {
            self.cmd = b;
            self.args.clear();
            self.hi = None;
            match b {
                0x11 => self.sleeping = false,
                0x10 => self.sleeping = true,
                0x29 => self.display_on = true,
                0x28 => self.display_on = false,
                0x20 => self.inverted = false,
                0x21 => self.inverted = true,
                0x13 => self.scroll_on = false, // NORON leaves scroll mode
                0x2C => {
                    self.cx = self.xs;
                    self.cy = self.ys;
                    self.frames += 1;
                }
                _ => {}
            }
            if self.log_cmds && b != 0x2C && b != 0x2A && b != 0x2B {
                self.cmd_log.push((b, Vec::new()));
            }
            return;
        }
        if self.cmd == 0x2C {
            match self.hi.take() {
                None => self.hi = Some(b),
                Some(h) => self.pixel(((h as u16) << 8) | b as u16),
            }
            return;
        }
        self.args.push(b);
        if self.log_cmds && self.cmd != 0x2A && self.cmd != 0x2B {
            if let Some(last) = self.cmd_log.last_mut() {
                last.1.push(b);
            }
        }
        let a = &self.args;
        // Parameters latch one byte at a time; the high bytes of the 16-bit addresses are
        // ignored. Stock draws single pixels with only 2 CASET/RASET bytes (240625),
        // which works only with this behaviour [inferred]. See docs/accuracy.md.
        let v = b as u16;
        match (self.cmd, a.len()) {
            (0x2A, 2) => self.xs = v,
            (0x2A, 4) => self.xe = v,
            (0x2B, 2) => self.ys = v,
            (0x2B, 4) => self.ye = v,
            (0x2A | 0x2B, n) if n > 4 => self.short_params += 1,
            (0x36, 1) => self.madctl = b,
            (0x3A, 1) => self.colmod = b,
            // VSCRDEF (0x33): TFA, VSA, BFA as 16-bit values; VSCRSADD (0x37): SSA. Both count native
            // GRAM rows; VSCRSADD enters scroll mode, NORON (0x13) leaves it (ST7735S §10.1.26/29).
            (0x33, 2) => self.tfa = (a[0] as u16) << 8 | v,
            (0x33, 4) => self.vsa = (a[2] as u16) << 8 | v,
            (0x33, 6) => self.bfa = (a[4] as u16) << 8 | v,
            (0x37, 2) => {
                self.ssa = (a[0] as u16) << 8 | v;
                self.scroll_on = true;
            }
            _ => {}
        }
    }

    fn pixel(&mut self, c: u16) {
        let (x, y) = (self.cx.min(255), self.cy.min(255));
        self.canvas[y as usize * 256 + x as usize] = c;
        // MADCTL: MV swaps column/page, MX mirrors columns, MY mirrors rows (ST7735S §10.1.27).
        let m = self.madctl;
        let (mut col, mut row) = if m & 0x20 != 0 { (self.cy as usize, self.cx as usize) } else { (self.cx as usize, self.cy as usize) };
        if m & 0x40 != 0 {
            col = (GRAM_W - 1).wrapping_sub(col);
        }
        if m & 0x80 != 0 {
            row = (GRAM_H - 1).wrapping_sub(row);
        }
        if col < GRAM_W && row < GRAM_H {
            self.gram[row * GRAM_W + col] = c;
        } else {
            self.offscreen += 1;
        }
        let b = &mut self.bounds;
        b.0 = b.0.min(x);
        b.1 = b.1.min(y);
        b.2 = b.2.max(x);
        b.3 = b.3.max(y);
        self.pixels += 1;
        self.gen = self.gen.wrapping_add(1);
        if self.cx >= self.xe {
            self.cx = self.xs;
            if self.cy >= self.ye {
                self.cy = self.ys;
            } else {
                self.cy += 1;
            }
        } else {
            self.cx += 1;
        }
    }

    /// GRAM row shown on native panel line `line`. In scroll mode, line i of the scroll area shows
    /// row TFA + ((i − TFA) + (SSA − TFA)) mod VSA; fixed areas are unaffected. MADCTL changes only
    /// how writes land in GRAM, not the scan, so the scroll axis is the same for every MADCTL.
    pub fn mem_row(&self, line: usize) -> usize {
        let (tfa, vsa) = (self.tfa as usize, self.vsa as usize);
        if !self.scroll_on || vsa == 0 || line < tfa || line >= tfa + vsa {
            return line;
        }
        let off = (self.ssa as usize).wrapping_sub(tfa) % vsa;
        tfa + (line - tfa + off) % vsa
    }

    /// The 128 × 128 glass as RGB888. Mapping fitted so stock 240625 renders upright:
    /// screen (x, y) = GRAM (col y, row 129 − x) [inferred].
    pub fn glass_rgb(&self) -> Vec<u8> {
        let (w, h) = self.glass_size();
        self.render(w, h, |x, y| self.glass_px(x, y))
    }

    /// Glass size in pixels: 128 × 128 on the TD-H3; 160 × 128 on the H8 (the firmware draws columns
    /// 0–160, pages 0–127 [found in emulation, 4829-250905 and 230923]).
    pub fn glass_size(&self) -> (usize, usize) {
        if self.glass_mode == 1 { (160, 128) } else { (128, 128) }
    }

    /// Glass pixel (x, y). Mode 0 (TD-H3) as above; mode 1 (H8, MADCTL 0x60) fitted by eye on stock
    /// 4829-250905 [inferred].
    pub fn glass_px(&self, x: usize, y: usize) -> u16 {
        let c = self.wire_px(x, y);
        // TD-H3 glass is wired blue-first. MADCTL bit 3 swaps the outside channels.
        if self.glass_mode == 0 && self.madctl & 8 == 0 {
            c << 11 | (c & 0x07E0) | c >> 11
        } else {
            c
        }
    }

    /// Visible pixel in controller order, for legacy wire-colour captures.
    pub(crate) fn wire_px(&self, x: usize, y: usize) -> u16 {
        match self.glass_mode {
            // MADCTL 0x60 (MV|MX): firmware (column x, page y) lands at GRAM row x, column 131 − y.
            1 => self.gram[self.mem_row(x) * GRAM_W + (GRAM_W - 1 - y)],
            _ => self.gram[self.mem_row(129 - x) * GRAM_W + y],
        }
    }

    /// The glass as RGB565 values, same mapping as `glass_rgb`.
    pub fn glass_565(&self) -> Vec<u16> {
        let (w, h) = self.glass_size();
        let mut v = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                v.push(self.glass_px(x, y));
            }
        }
        v
    }

    /// RGB888 pixels of the raw (column, page) canvas region.
    pub fn rgb(&self, x0: u16, y0: u16, w: u16, h: u16) -> Vec<u8> {
        self.render(w as usize, h as usize, |x, y| {
            self.canvas[((y0 as usize + y) & 255) * 256 + ((x0 as usize + x) & 255)]
        })
    }

    fn render(&self, w: usize, h: usize, px: impl Fn(usize, usize) -> u16) -> Vec<u8> {
        let mut out = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let c = px(x, y);
                let (r, g, b) = ((c >> 11) & 31, (c >> 5) & 63, c & 31);
                let mut px = [(r * 255 / 31) as u8, (g * 255 / 63) as u8, (b * 255 / 31) as u8];
                if self.inverted {
                    px = [!px[0], !px[1], !px[2]];
                }
                out.extend_from_slice(&px);
            }
        }
        out
    }
}

impl Default for Lcd {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod scroll_tests {
    use super::*;

    fn cmd(l: &mut Lcd, c: u8, args: &[u8]) {
        l.byte(false, c);
        for &a in args {
            l.byte(true, a);
        }
    }

    /// Where a single marker pixel shows up on the glass (x, y).
    fn find(l: &Lcd, colour: u16) -> Vec<(usize, usize)> {
        let g = l.glass_565();
        (0..128 * 128).filter(|&i| g[i] == colour).map(|i| (i % 128, i / 128)).collect()
    }

    fn marker(madctl: u8, x: u16, y: u16) -> Lcd {
        let mut l = Lcd::new();
        cmd(&mut l, 0x36, &[madctl]);
        // Firmware coordinates as each firmware uses them: stock (0xA0) adds 0x20 to x, NicFW (0x80) to y.
        let (cx, cy) = if madctl & 0x20 != 0 { (x + 0x20, y) } else { (x, y + 0x20) };
        cmd(&mut l, 0x2A, &[0, cx as u8, 0, cx as u8]);
        cmd(&mut l, 0x2B, &[0, cy as u8, 0, cy as u8]);
        cmd(&mut l, 0x2C, &[0xF8, 0x00]);
        l
    }

    #[test]
    fn h3_blue_is_in_the_high_bits_unless_madctl_swaps_it() {
        let mut lcd = marker(0xA0, 40, 70);
        assert_eq!(lcd.glass_px(40, 70), 0x001F);
        cmd(&mut lcd, 0x36, &[0xA8]);
        assert_eq!(lcd.glass_px(40, 70), 0xF800);
    }

    #[test]
    fn hardware_scroll_moves_content_horizontally_for_both_madctl() {
        for madctl in [0xA0u8, 0x80] {
            let mut l = marker(madctl, 40, 70);
            let before = find(&l, 0x001F);
            assert_eq!(before.len(), 1, "madctl {madctl:#04X}");
            // Whole panel scrolls; advance the start address by 5 lines.
            cmd(&mut l, 0x33, &[0, 0, 0, GRAM_H as u8, 0, 0]);
            cmd(&mut l, 0x37, &[0, 5]);
            let after = find(&l, 0x001F);
            assert_eq!(after.len(), 1);
            let (dx, dy) = (after[0].0 as i32 - before[0].0 as i32, after[0].1 as i32 - before[0].1 as i32);
            assert_eq!((dx, dy), (5, 0), "madctl {madctl:#04X}: SSA+5 moves content 5 px right, never vertically");
        }
    }

    #[test]
    fn fixed_areas_do_not_scroll() {
        let mut l = marker(0xA0, 2, 10); // screen x = 2 → native line 127, inside a bottom fixed area
        cmd(&mut l, 0x33, &[0, 0, 0, 100, 0, (GRAM_H - 100) as u8]);
        cmd(&mut l, 0x37, &[0, 7]);
        assert_eq!(find(&l, 0x001F), vec![(2, 10)]);
    }
}
