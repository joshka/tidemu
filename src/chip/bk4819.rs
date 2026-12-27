// SPDX-License-Identifier: MIT OR Apache-2.0
//! BK4819 radio chip: tuning, signal strength, squelch, sub-tones, DTMF, FSK and transmit state.
//!
//! Register names and event behaviour are cross-checked against egzumer's uv-k5-firmware-custom [C4]
//! (Apache-2.0); see THIRD-PARTY.md.

use super::i2c::MARGIN;

/// A scripted on-air signal for the BK4819 model.
#[derive(Clone, Debug)]
pub struct Signal {
    pub t_on: f64,
    pub t_off: f64,
    /// Carrier frequency in Hz.
    pub freq: u64,
    /// Received level in dBm.
    pub dbm: f64,
    /// CTCSS tone in Hz, if any.
    pub ctcss: Option<f64>,
    /// DCS code as its octal value (D023 → 0o23), if any.
    pub dcs: Option<u16>,
    /// DCS sent inverted (D023I).
    pub dcs_inv: bool,
    /// The receiver hears it when tuned within ± this many Hz.
    pub width: u64,
}

impl Signal {
    /// `T0-T1:MHZ:DBM[:ctcss=HZ|:dcs=NNN][:width=HZ]`, e.g. `2-6:144.000:-70:ctcss=88.5`.
    pub fn parse(s: &str) -> Result<Signal, String> {
        let mut it = s.split(':');
        let span = it.next().ok_or("signal: missing T0-T1")?;
        let (a, b) = span.split_once('-').ok_or("signal: want T0-T1")?;
        let num = |x: &str| x.parse::<f64>().map_err(|_| format!("signal: bad number {x}"));
        let mhz = num(it.next().ok_or("signal: missing MHz")?)?;
        let dbm = num(it.next().ok_or("signal: missing dBm")?)?;
        let mut sig = Signal { t_on: num(a)?, t_off: if b.is_empty() { f64::MAX } else { num(b)? }, freq: (mhz * 1e6).round() as u64, dbm, ctcss: None, dcs: None, dcs_inv: false, width: 5000 };
        for kv in it {
            match kv.split_once('=') {
                Some(("ctcss", v)) => sig.ctcss = Some(num(v)?),
                Some(("dcs", v)) => {
                    sig.dcs_inv = v.ends_with(['I', 'i']);
                    let digits = v.trim_start_matches(['D', 'd']).trim_end_matches(['N', 'I', 'n', 'i']);
                    sig.dcs = Some(u16::from_str_radix(digits, 8).map_err(|_| format!("signal: bad dcs {v} (octal, e.g. 023 or D023I)"))?);
                }
                Some(("width", v)) => sig.width = num(v)? as u64,
                _ => return Err(format!("signal: unknown option {kv}")),
            }
        }
        Ok(sig)
    }
}

// REG_02 interrupt flags [community: UV-K5 firmware bk4819-regs.h, same chip].
pub const IRQ_SQUELCH_LOST: u16 = 1 << 2;
pub const IRQ_SQUELCH_FOUND: u16 = 1 << 3;
pub const IRQ_CTCSS_LOST: u16 = 1 << 6;
pub const IRQ_CTCSS_FOUND: u16 = 1 << 7;
pub const IRQ_CDCSS_LOST: u16 = 1 << 8;
pub const IRQ_CDCSS_FOUND: u16 = 1 << 9;
/// REG_02/REG_3F bit 10 CxCSS tail, bit 11 DTMF/5-tone found [C4 eg bk4819-regs.h:153–154, 281–282].
/// REG_65 noise / REG_63 glitch for a carrier `snr_db` over the floor (None: no carrier): `none` at 0 dB, `clean`
/// from 25 dB, linear between [our default].
pub fn noise_glitch(snr_db: Option<f64>, none: u16, clean: u16) -> u16 {
    let Some(snr) = snr_db else { return none };
    let k = (snr / 25.0).clamp(0.0, 1.0);
    (none as f64 - k * (none - clean) as f64).round() as u16
}

pub const IRQ_CXCSS_TAIL: u16 = 1 << 10;
pub const IRQ_DTMF: u16 = 1 << 11;
/// FSK IRQ flags (REG_02/3F) [C4 eg bk4819-regs.h:149–163]: TX finished, RX FIFO almost full, RX finished, RX sync.
pub const IRQ_FSK_TX_DONE: u16 = 1 << 15;
pub const IRQ_FSK_RX_DONE: u16 = 1 << 13;
pub const IRQ_FSK_ALMOST_FULL: u16 = 1 << 12;
pub const IRQ_FSK_SYNC: u16 = 1 << 1;
/// FIFO sizes in 16-bit words: TX 128, RX 8 [S54 §7, REG_5E]. Words past them are dropped [inferred; the
/// note doesn't say what the chip does].
pub const FSK_TX_FIFO_WORDS: usize = 128;
pub const FSK_RX_FIFO_WORDS: usize = 8;
/// FSK bit rate of the model: AFSK 1200 (REG_72 = 12389 in the messenger, kamilsss655 app/messenger.c
/// MSG_ConfigureFSK) [community]; 450/700 Bd aren't modelled.
pub const FSK_BAUD: f64 = 1200.0;
/// DTMF code order: REG_0B[11:8] = index into this. Reading: [C4 eg bk4819.c:1621 BK4819_GetDTMF_5TONE_Code].
/// Order 0–9 A–D * # [confirmed in emulation: NicFW shows "123A" for codes 1 2 3 10].
pub const DTMF_CODES: &str = "0123456789ABCD*#";
/// How the receiver behaves after a retune.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Settle {
    /// As measured on a TD-H3 [limehawk td-h3-fw, 2026-11-30: fw/scan.c RISE, fw/bk4819.c bk_dbm_at,
    /// fw/test_fw.py SCOPE_RISE]: REG_67 climbs along `RSSI_RISE` for ~20 ms, the glitch count reads 255
    /// and squelch stays closed for the first ~11 ms, and a new REG_38/39 takes effect only when REG_30
    /// turns RX off and on.
    Measured,
    /// The earlier simple model: REG_67 holds the noise floor this many seconds after a REG_38/39 write,
    /// then steps to the level. Squelch and the new frequency are immediate. `--settle-us` / `settle-us`.
    Step(f64),
}

/// (ms since the retune began, dB REG_67 still reads under the final level). Each time is when the
/// register read ended. Averages of 33 retunes on a −84 dBm station; −94 dBm noise agreed within 1–2 dB
/// at 7.5 ms, with a 2–4 dB spread.
pub const RSSI_RISE: [(f64, f64); 19] = [
    (1.6, 72.0), (2.3, 66.0), (3.0, 57.0), (3.7, 47.0), (4.5, 37.0), (5.5, 28.0), (6.5, 23.0), (7.5, 19.0), (8.5, 15.0), (9.5, 12.0),
    (10.5, 10.0), (11.5, 8.0), (12.5, 6.0), (13.5, 5.0), (14.5, 4.0), (15.5, 3.0), (16.5, 2.0), (18.5, 1.0), (20.5, 0.0),
];
/// Their retune (REG_39, 38, then REG_30 off and on) took 0.98 ms, so RX turns on this long after it began.
pub const RETUNE_MS: f64 = 0.98;
/// A register read took ~0.25 ms; its value is latched after 8 of 24 clocks, so this much before the end.
const READ_TAIL_MS: f64 = 0.17;
/// Glitch count (REG_63) settling, from RX on. On the radio the count dropped under 200 at the 41st read,
/// ~11.2 ms after the retune began. The BK4829 register table calls REG_63 a total "within about 10ms".
pub const GLITCH_SETTLE_MS: f64 = 11.2 - RETUNE_MS;

/// dB still to come `ms` after RX turned on.
pub fn rssi_rise(ms: f64) -> f64 {
    let t = ms + RETUNE_MS + READ_TAIL_MS;
    if t <= RSSI_RISE[0].0 {
        return RSSI_RISE[0].1;
    }
    RSSI_RISE.windows(2).find(|w| t <= w[1].0).map_or(0.0, |w| {
        let ((a, da), (b, db)) = (w[0], w[1]);
        da + (db - da) * (t - a) / (b - a)
    })
}

/// Scripted DTMF digit timing: on, then off, per digit [our default; stock sends 80–150 ms].
pub const DTMF_ON_SECS: f64 = 0.1;
pub const DTMF_OFF_SECS: f64 = 0.1;

/// BK4819: 3-wire bus (SCN low, 8-bit register with bit 7 = read, 16 data bits, MSB first)
/// plus a behavioural receiver driven by scripted `Signal`s. Register meanings that
/// Beken doesn't document are [community]: the UV-K5 firmware drives the same chip.
/// BK4819 tNXT: ≥ 1 µs from the last address clock to the next SCK↑ on a read (datasheet §2.6).
pub const BK4819_TNXT: f64 = 1e-6;

pub struct Bk4819 {
    /// Time of the 8th (last address) SCK↑ of the current frame.
    t_addr_clk: f64,
    /// Shortest read tNXT seen (s), and a new violation or near-miss for the board to note: (seen, limit).
    pub t_nxt_min: f64,
    pub t_nxt_pending: Option<(f64, f64)>,
    pub regs: [u16; 128],
    scn: bool,
    sck: bool,
    bits: u32,
    shift: u32,
    reg: u8,
    read: bool,
    pub sdio_out: bool,
    pub log: Vec<(u8, u16, bool)>,
    pub trace: bool,
    pub writes: u64,
    pub reads: [u64; 128],
    // Receiver model
    pub signals: Vec<Signal>,
    /// Current time in seconds (set by the board before each bus update).
    pub now: f64,
    pub noise_floor_dbm: f64,
    /// What the receiver does after a retune.
    pub settle: Settle,
    /// When REG_30 last turned RX on, and the frequency it took (`Settle::Measured`).
    rx_since: Option<(f64, u64)>,
    /// RSSI, squelch or glitch reads made while still settling, and while tuned registers and receiver
    /// disagreed because RX wasn't restarted.
    pub settling_reads: u64,
    pub stale_reads: u64,
    /// Writes to the squelch thresholds (REG_4D, 4E, 4F, 78).
    pub squelch_writes: u64,
    /// When the receiver last started on a frequency: REG_38/39, or REG_30 switching it on.
    rx_from_t: f64,
    /// `tone-ms`: how long the CTCSS/CDCSS detector takes to answer (seconds). Datasheet V1.01 table 4,
    /// CTCSS response time: 75 ms typical, 125 ms at most.
    pub tone_s: f64,
    tone_set_t: f64,
    /// ±dB of RSSI jitter hashed from the tuned frequency and the sweep count (0 = off).
    pub jitter_db: f64,
    /// REG_67 uses the REG_43 skirt instead of the ±width box (`--skirt` / `skirt`).
    pub skirt: bool,
    /// Print each REG_67 read with the time since the last retune (`--log-rssi`).
    pub diagnostic: Option<crate::capture::Capture>,
    pub log_rssi: bool,
    last_tune_t: f64,
    /// Frequency tuned before the retune that started the current settle window (`settle-stale`).
    stale_hz: u64,
    /// `settle-stale`: while settling, REG_67 reads the level at the frequency tuned before the retune
    /// (a stale measurement) instead of the floor.
    pub settle_stale: bool,
    last_tune_hz: u64,
    /// Sweeps seen: incremented when a retune goes down in frequency (a new pass).
    sweeps: u32,
    flags: u16,
    sq_open: bool,
    tone_on: bool,
    /// REG_02 as read: the flags latched by the last acknowledge write.
    irq_latched: u16,
    dcs_on: bool,
    tone_bits: u16,
    cdcss_lo: u16,
    cdcss_hi: u16,
    /// Last REG_07 word written in CTC1 mode (bits 15:13 = 0), and in CTC2 mode.
    pub ctc1: Option<u16>,
    pub ctc2: Option<u16>,
    /// Opt-in model switch: CDCSS decode needs CTC1 ≈ 134.4 Hz (2775 = 134.4 × 20.64888), the
    /// CDCSS bit clock [unconfirmed].
    pub cdcss_needs_ctc1: bool,
    /// When the frequency counter was started (REG_32 bit 0 set).
    fc_start: Option<f64>,
    /// Antenna paths on now [VHF, UHF]: the counter hears a carrier only through its own path.
    pub fc_paths: Option<[bool; 2]>,
    /// Ignore `fc_paths` (`fc-any-path`).
    pub fc_any_path: bool,
    /// Minimum level the frequency counter locks onto [our default].
    pub fc_min_dbm: f64,
    pub events: Vec<(f64, String)>,
    /// Scripted DTMF digits on the air: (start time, code 0–15), one per digit (see `add_dtmf`).
    pub dtmf: Vec<(f64, u8)>,
    dtmf_next: usize,
    /// REG_0B[11:8]: last detected DTMF code.
    dtmf_code: u8,
    /// Scripted single tones on the air: (start, Hz, seconds), see `tone_selcall_hit`.
    pub tones: Vec<(f64, f64, f64)>,
    tone_next: usize,
    /// REG_09 detector coefficient slots: a write (i << 12) | coeff sets slot i [C4 eg bk4819.c BK4819_EnableDTMF loop].
    dtmf_slots: [u8; 16],
    /// Scripted voice amplitude windows for REG_64: (t0, t1, value).
    pub voice: Vec<(f64, f64, u16)>,
    /// Scripted 55 Hz tail (STE) windows: REG_0C bit 11 while inside, IRQ bit 10 at the start.
    pub ste: Vec<(f64, f64)>,
    ste_on: bool,
    /// When set, every write is also kept with its time in `timed_writes` (scenarios).
    pub log_times: bool,
    pub timed_writes: Vec<(f64, u8, u16)>,
    pub timed_reads: Vec<(f64, u8, u16)>,
    // FSK modem model: REG_5F is the FIFO in both directions.
    fsk_tx_fifo: Vec<u16>,
    fsk_tx_end: Option<f64>,
    /// Frames sent: (time TX finished, bytes; REG_5D[15:8] long).
    pub fsk_sent: Vec<(f64, Vec<u8>)>,
    /// Scripted frames on the air: (sync time, bytes), sorted.
    pub fsk_air: Vec<(f64, Vec<u8>)>,
    fsk_air_next: usize,
    /// Frame being received: (sync time, words to deliver, words delivered).
    fsk_rx_cur: Option<(f64, Vec<u16>, usize)>,
    fsk_rx_fifo: std::collections::VecDeque<u16>,
}

impl Bk4819 {
    /// Queue DTMF `digits` (0–9 A–D * #) starting at `t`, DTMF_ON_SECS on and DTMF_OFF_SECS off each.
    pub fn add_dtmf(&mut self, t: f64, digits: &str) -> Result<(), String> {
        for (i, c) in digits.chars().enumerate() {
            let code = DTMF_CODES.find(c.to_ascii_uppercase()).ok_or(format!("bad DTMF digit {c}"))? as u8;
            self.dtmf.push((t + i as f64 * (DTMF_ON_SECS + DTMF_OFF_SECS), code));
        }
        self.dtmf.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        Ok(())
    }

    /// DTMF detector enabled: REG_24 bit 5 [C4 eg bk4819-regs.h:214 REG_24_SHIFT_ENABLE, bk4819.c:938
    /// BK4819_EnableDTMF]; stock and NicFW both write 24=8C7E in RX and 0000 in TX. Needs RX on [inferred].
    fn dtmf_enabled(&self) -> bool {
        self.rx_on() && self.regs[0x24] & 0x0020 != 0
    }

    /// SelCall single-tone detect [inferred]: RX on, REG_24 bit 5 = 1 and bit 4 = 0 (single tone, not DTMF pairs), and
    /// some REG_09 slot's coefficient within ±2 of round(128·cos(2π·hz/8450)) (fit to egzumer's DTMF table; 1050 Hz → 91).
    fn tone_selcall_hit(&self, hz: f64) -> bool {
        let want = (128.0 * (2.0 * std::f64::consts::PI * hz / 8450.0).cos()).round() as i32;
        self.rx_on()
            && self.regs[0x24] & 0x0030 == 0x0020
            && self.dtmf_slots.iter().any(|&c| (c as i32 - want).abs() <= 2)
    }

    fn ste_now(&self) -> bool {
        self.rx_on() && self.ste.iter().any(|&(a, b)| self.now >= a && self.now < b)
    }

    /// REG_64 voice amplitude [C4 eg bk4819.c:1467 BK4819_GetVoiceAmplitudeOut; bk4819.c:1791 masks 0x7FFF]:
    /// the scripted level, else 0 [our default: no mic noise].
    fn voice_amp(&self) -> u16 {
        self.voice.iter().filter(|v| self.now >= v.0 && self.now < v.1).map(|v| v.2).max().unwrap_or(0)
    }

    pub fn new() -> Self {
        Bk4819 {
            regs: [0u16; 128],
            scn: true,
            sck: false,
            bits: 0,
            shift: 0,
            reg: 0,
            read: false,
            sdio_out: true,
            log: Vec::new(),
            trace: false,
            writes: 0,
            reads: [0; 128],
            signals: Vec::new(),
            now: 0.0,
            noise_floor_dbm: -125.0,
            settle: Settle::Measured,
            rx_since: None,
            settling_reads: 0,
            stale_reads: 0,
            squelch_writes: 0,
            rx_from_t: f64::MIN,
            tone_s: 0.0,
            tone_set_t: f64::MIN,
            jitter_db: 0.0,
            skirt: false,
            diagnostic: None,
            log_rssi: false,
            last_tune_t: f64::MIN,
            stale_hz: 0,
            settle_stale: false,
            last_tune_hz: 0,
            sweeps: 0,
            flags: 0,
            sq_open: false,
            tone_on: false,
            irq_latched: 0,
            dcs_on: false,
            tone_bits: 0,
            cdcss_lo: 0,
            cdcss_hi: 0,
            ctc1: None,
            ctc2: None,
            cdcss_needs_ctc1: false,
            fc_start: None,
            fc_paths: None,
            fc_any_path: false,
            fc_min_dbm: -100.0,
            events: Vec::new(),
            dtmf: Vec::new(),
            dtmf_next: 0,
            dtmf_code: 0,
            tones: Vec::new(),
            tone_next: 0,
            dtmf_slots: [0; 16],
            voice: Vec::new(),
            ste: Vec::new(),
            ste_on: false,
            log_times: false,
            t_addr_clk: 0.0,
            t_nxt_min: f64::INFINITY,
            t_nxt_pending: None,
            timed_writes: Vec::new(),
            timed_reads: Vec::new(),
            fsk_tx_fifo: Vec::new(),
            fsk_tx_end: None,
            fsk_sent: Vec::new(),
            fsk_air: Vec::new(),
            fsk_air_next: 0,
            fsk_rx_cur: None,
            fsk_rx_fifo: Default::default(),
        }
    }

    /// Tuned frequency in Hz: REG_39:REG_38 in 10 Hz units [community].
    pub fn tuned_hz(&self) -> u64 {
        ((self.regs[0x39] as u64) << 16 | self.regs[0x38] as u64) * 10
    }
    /// REG_30 bit 0 = RX DSP enable, bit 1 = TX DSP enable [community; values BFF1/C1FE/0000 as stock and NicFW write them].
    pub fn rx_on(&self) -> bool {
        self.regs[0x30] & 0x0001 != 0
    }
    pub fn tx_on(&self) -> bool {
        self.regs[0x30] & 0x0002 != 0 && !self.rx_on()
    }

    /// The frequency the receiver is really on. Measured on a radio: writing REG_38/39 with RX on keeps the
    /// old one (they watched for 20 ms), as does toggling only the VCO calibration bit.
    pub fn receiver_hz(&self) -> u64 {
        match (self.settle, self.rx_since) {
            (Settle::Measured, Some((_, hz))) => hz,
            _ => self.tuned_hz(),
        }
    }
    /// Milliseconds since RX turned on, for the measured model.
    fn rx_ms(&self) -> Option<f64> {
        match (self.settle, self.rx_since) {
            (Settle::Measured, Some((t, _))) => Some((self.now - t) * 1e3),
            _ => None,
        }
    }
    /// dB REG_67 reads under the settled level right now (measured model).
    pub fn rise_db(&self) -> f64 {
        self.rx_ms().map_or(0.0, rssi_rise)
    }
    /// The glitch count is still full, so the squelch can't open.
    pub fn glitch_settling(&self) -> bool {
        self.rx_ms().is_some_and(|ms| ms < GLITCH_SETTLE_MS)
    }
    /// Whether REG_78 and friends would open the squelch now.
    pub fn squelch_open(&self) -> bool {
        self.rx_on() && self.squelch()
    }

    /// The strongest signal the receiver hears right now.
    pub fn heard(&self) -> Option<&Signal> {
        if !self.rx_on() {
            return None;
        }
        let f = self.receiver_hz();
        self.signals
            .iter()
            .filter(|s| self.now >= s.t_on && self.now < s.t_off && s.freq.abs_diff(f) <= s.width)
            .max_by(|a, b| a.dbm.partial_cmp(&b.dbm).unwrap())
    }

    pub fn dbm(&self) -> f64 {
        self.heard().map(|s| s.dbm.max(self.noise_floor_dbm)).unwrap_or(self.noise_floor_dbm)
    }

    /// REG_13, the front-end gain, against the usual 0x03BE: five rows of OneOfEleven's am_fix.c gain_table (measured on
    /// a UV-K5, the same chip) as limehawk lists them. Other words read as 0x03BE does.
    fn gain_db(r13: u16) -> f64 {
        match r13 {
            0x03FF => 7.0,
            0x035E => -10.0,
            0x00FF => -21.0,
            0x001F => -45.0,
            _ => 0.0,
        }
    }

    /// REG_67 level: each signal with a skirt keyed on REG_43 (passband ±6.25 kHz narrow, ±12.5 kHz wide, then
    /// −6 dB per further passband width), at least the noise floor, plus the jitter; the floor alone while the
    /// synthesizer settles after a retune. Squelch and tone decode keep the ±width box (`heard`).
    fn rssi_dbm(&self) -> f64 {
        let settling = matches!(self.settle, Settle::Step(s) if self.now - self.last_tune_t < s);
        let f = if settling && self.settle_stale { self.stale_hz } else { self.receiver_hz() };
        let mut d = self.noise_floor_dbm;
        if self.rx_on() && (!settling || self.settle_stale) {
            let pb: f64 = if self.regs[0x43] & 0x0040 != 0 { 6250.0 } else { 12500.0 };
            for s in self.signals.iter().filter(|s| self.now >= s.t_on && self.now < s.t_off) {
                let off = s.freq.abs_diff(f) as f64;
                let pb = pb.max(s.width as f64);
                let lvl = if !self.skirt {
                    if off <= s.width as f64 { s.dbm } else { continue }
                } else if off <= pb {
                    s.dbm
                } else {
                    s.dbm - 6.0 * (off - pb) / pb
                };
                d = d.max(lvl);
            }
        }
        if self.jitter_db > 0.0 {
            let mut h = (f ^ (self.sweeps as u64) << 40).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            h ^= h >> 29;
            d += self.jitter_db * ((h % 2001) as f64 / 1000.0 - 1.0);
        }
        d - self.rise_db() + Self::gain_db(self.regs[0x13])
    }

    /// Squelch: open when RSSI ≥ the open threshold in REG_78[15:8] (RSSI units), or, if the
    /// firmware never set REG_78, when any signal is heard [community; default ours].
    fn squelch(&self) -> bool {
        if self.glitch_settling() {
            return false;
        }
        let raw = rssi_raw(self.dbm() - self.rise_db());
        let open = self.regs[0x78] >> 8;
        if open != 0 { raw >= open } else { self.heard().is_some() }
    }

    /// Re-evaluate squelch/tone state and latch REG_02 events.
    fn evaluate(&mut self) {
        let sq = self.squelch();
        if sq != self.sq_open {
            self.sq_open = sq;
            self.flags |= if sq { IRQ_SQUELCH_FOUND } else { IRQ_SQUELCH_LOST };
            self.events.push((self.now, format!("squelch {} at {:.5} MHz", if sq { "open" } else { "closed" }, self.tuned_hz() as f64 / 1e6)));
        }
        let t = self.tone_detected();
        let (ctc, cdc) = (t & 0x0C00 != 0, t & 0xC000 != 0);
        if ctc != self.tone_on {
            self.tone_on = ctc;
            self.flags |= if ctc { IRQ_CTCSS_FOUND } else { IRQ_CTCSS_LOST };
        }
        if cdc != self.dcs_on {
            self.dcs_on = cdc;
            self.flags |= if cdc { IRQ_CDCSS_FOUND } else { IRQ_CDCSS_LOST };
        }
        if t != self.tone_bits {
            self.tone_bits = t;
            self.events.push((self.now, format!("sub-tone match bits {:04X}", t)));
        }
        // DTMF: each digit that has started is detected once, if the detector is on at that moment.
        while self.dtmf_next < self.dtmf.len() && self.dtmf[self.dtmf_next].0 <= self.now {
            let (_, code) = self.dtmf[self.dtmf_next];
            self.dtmf_next += 1;
            if self.dtmf_enabled() {
                self.dtmf_code = code;
                self.flags |= IRQ_DTMF;
                self.events.push((self.now, format!("DTMF {}", DTMF_CODES.as_bytes()[code as usize] as char)));
            } else {
                self.events.push((self.now, format!("DTMF {} missed (detector off)", DTMF_CODES.as_bytes()[code as usize] as char)));
            }
        }
        // Single tones: one IRQ at the tone's start if the SelCall detector matches then.
        while self.tone_next < self.tones.len() && self.tones[self.tone_next].0 <= self.now {
            let (_, hz, _) = self.tones[self.tone_next];
            self.tone_next += 1;
            if self.tone_selcall_hit(hz) {
                self.flags |= IRQ_DTMF;
                self.events.push((self.now, format!("tone {hz} Hz detected")));
            } else {
                self.events.push((self.now, format!("tone {hz} Hz missed")));
            }
        }
        let ste = self.ste_now();
        if ste != self.ste_on {
            self.ste_on = ste;
            if ste {
                self.flags |= IRQ_CXCSS_TAIL;
            }
            self.events.push((self.now, format!("55 Hz tail {}", if ste { "on" } else { "off" })));
        }
        self.fsk_evaluate();
    }

    /// FSK frame length: REG_5D[7:5]:[15:8] is an 11-bit "bytes − 1" field, so 0x0F00 = 16 bytes [S54 §7];
    /// egzumer's 0x4700 = "72 bytes" agrees [C4 eg bk4819.c:1068].
    fn fsk_len(&self) -> usize {
        let r = self.regs[0x5D] as usize;
        ((r >> 8) | (r >> 5 & 7) << 8) + 1
    }

    /// RX listening: FSK enabled (REG_58 bit 0), RX enabled (REG_59 bit 12) [kamilsss655 driver/bk4819.c
    /// BK4819_FskEnableRx], receiver on (REG_30).
    fn fsk_rx_enabled(&self) -> bool {
        self.rx_on() && self.regs[0x58] & 1 != 0 && self.regs[0x59] & 0x1000 != 0
    }

    /// TX finish, and RX words arriving at FSK_BAUD after a scripted frame's sync. Each word sets
    /// "almost full" when the FIFO holds REG_5E[2:0] words or more; the last sets "RX finished". The
    /// RX FIFO holds 8 words [S54 §7]; a word arriving when it is full is dropped (noted). No CRC check.
    fn fsk_evaluate(&mut self) {
        if let Some(t) = self.fsk_tx_end {
            if self.now >= t {
                self.fsk_tx_end = None;
                self.flags |= IRQ_FSK_TX_DONE;
            }
        }
        while self.fsk_air_next < self.fsk_air.len() && self.fsk_air[self.fsk_air_next].0 <= self.now {
            let (t, bytes) = self.fsk_air[self.fsk_air_next].clone();
            self.fsk_air_next += 1;
            if self.fsk_rx_enabled() && self.fsk_rx_cur.is_none() {
                let n = self.fsk_len().max(1);
                let mut b = bytes.clone();
                b.resize((n + 1) & !1, 0);
                let words = b.chunks(2).map(|c| c[0] as u16 | (c[1] as u16) << 8).collect();
                self.fsk_rx_cur = Some((t, words, 0));
                self.flags |= IRQ_FSK_SYNC;
                self.events.push((self.now, format!("FSK RX sync ({} bytes)", bytes.len())));
            } else {
                self.events.push((self.now, "FSK frame missed (RX off or busy)".into()));
            }
        }
        if let Some((t, words, given)) = self.fsk_rx_cur.as_mut() {
            let due = (((self.now - *t) * FSK_BAUD / 16.0) as usize).min(words.len());
            let thr = (self.regs[0x5E] & 7).max(1) as usize;
            while *given < due {
                if self.fsk_rx_fifo.len() < FSK_RX_FIFO_WORDS {
                    self.fsk_rx_fifo.push_back(words[*given]);
                } else {
                    self.events.push((self.now, "FSK RX FIFO overflow (word dropped)".into()));
                }
                *given += 1;
                if self.fsk_rx_fifo.len() >= thr {
                    self.flags |= IRQ_FSK_ALMOST_FULL;
                }
            }
            if *given == words.len() {
                self.fsk_rx_cur = None;
                self.flags |= IRQ_FSK_RX_DONE;
            }
        }
    }

    /// The frequency counter's reading (10 Hz units) if it has finished and found a carrier.
    pub fn fc_result(&mut self) -> Option<u32> {
        let start = self.fc_start?;
        let t = [0.2, 0.4, 0.8, 1.6][(self.regs[0x32] >> 14) as usize];
        if self.now - start < t {
            return None;
        }
        let s = self
            .signals
            .iter()
            .filter(|s| self.now >= s.t_on && self.now < s.t_off && s.dbm >= self.fc_min_dbm
                && (self.fc_any_path || self.fc_paths.is_none_or(|p| p[(s.freq >= 300_000_000) as usize])))
            .max_by(|a, b| a.dbm.partial_cmp(&b.dbm).unwrap())?;
        Some((s.freq / 10) as u32)
    }

    /// The CDCSS codeword the firmware configured: REG_08 is written twice, bit 15 = 0 for
    /// codeword bits 11:0 and bit 15 = 1 for bits 23:12 [C4 bk4819.c BK4819_SetCDCSSCodeWord].
    pub fn cdcss_codeword(&self) -> u32 {
        (self.cdcss_hi as u32) << 12 | self.cdcss_lo as u32
    }

    /// REG_0C sub-tone match bits [C4 bk4819.c BK4819_GetCDCSSCodeType/GetCTCType: field positions]: bits 15:14
    /// CDCSS: 01 = CDCSS_POSITIVE_CODE, 10 = CDCSS_NEGATIVE_CODE ([C4] dcs.h:33–34), relative to the
    /// programmed REG_08 word: received word equal to it → 01, equal to its complement → 10 ([C4]
    /// radio.c:647–648 + app/app.c:201–202; NicFW subtone.c stGetGolay + bk4819.c:335), bits 11:10 CTC type (01 = CTC1
    /// matches). The configured tone is REG_51 bit 12 (1 = CTCSS, 0 = CDCSS) with REG_07 (CTC1
    /// word = Hz × 20.64888, mode bits 15:13 = 0) or the REG_08 codeword. A CTCSS tone matches
    /// within ±1.5% [our default]. NicFW tests 0x44 of the high byte, i.e. bits 14 and 10.
    /// REG_51 bit 10 = 1050 Hz detection, with CTC1 set to 1050/4 Hz (application note v1.0 §4, REG_51<10>): then a
    /// scripted `tone` of four times CTC1 matches.
    pub fn tone_detected(&self) -> u16 {
        let Some(sig) = self.heard() else { return 0 };
        let r51 = self.regs[0x51];
        let mut bits = 0;
        let mut from = sig.t_on.max(self.rx_from_t).max(self.tone_set_t);
        if r51 & (3 << 11 | 1 << 10) == 1 << 12 | 1 << 10 {
            let want = self.ctc1.unwrap_or(0) as f64;
            if let Some(t) = self.tones.iter().find(|t| {
                self.now >= t.0 && self.now < t.0 + t.2 && (t.1 / 4.0 * 20.64888 - want).abs() <= want * 0.015
            }) {
                from = from.max(t.0);
                bits |= 1 << 10;
            }
        } else if r51 & (1 << 12) != 0 {
            let r07 = self.regs[0x07];
            if let (0, Some(hz)) = (r07 >> 13, sig.ctcss) {
                let want = (r07 & 0x1FFF) as f64;
                let got = hz * 20.64888;
                if want > 0.0 && (got - want).abs() <= want * 0.015 {
                    bits |= 1 << 10;
                }
            }
        } else if let (Some(code), true) = (sig.dcs, !self.cdcss_needs_ctc1 || self.ctc1.is_some_and(|w| (w as f64 - 2775.0).abs() <= 2775.0 * 0.015)) {
            let mut cw = golay(code as u32 + 0x800);
            if sig.dcs_inv {
                cw ^= 0x7F_FFFF;
            }
            let want = self.cdcss_codeword() & 0x7F_FFFF;
            if cw == want {
                bits |= 1 << 14;
            } else if cw ^ 0x7F_FFFF == want {
                bits |= 1 << 15;
            }
        }
        if self.now - from < self.tone_s {
            return 0;
        }
        bits
    }

    pub fn update(&mut self, scn: bool, sck: bool, sdio: bool) {
        if scn {
            if !self.scn && self.bits >= 24 && !self.read {
                let v = (self.shift & 0xFFFF) as u16;
                self.write_reg(self.reg, v);
            }
            self.scn = true;
            self.sck = sck;
            self.sdio_out = true;
            return;
        }
        if self.scn {
            self.scn = false;
            self.bits = 0;
            self.shift = 0;
            self.read = false;
        }
        let rise = sck && !self.sck;
        let fall = !sck && self.sck;
        self.sck = sck;
        if rise {
            if self.bits < 8 || !self.read {
                self.shift = (self.shift << 1) | sdio as u32;
            }
            self.bits += 1;
            if self.bits == 9 && self.read {
                let dt = self.now - self.t_addr_clk;
                if dt < self.t_nxt_min {
                    // Report the first time it drops under the margin (2 × limit), and again under the limit.
                    let crossed = |m: f64| dt < m * BK4819_TNXT && self.t_nxt_min >= m * BK4819_TNXT;
                    if crossed(1.0) || crossed(MARGIN) {
                        self.t_nxt_pending = Some((dt, BK4819_TNXT));
                    }
                    self.t_nxt_min = dt;
                }
            }
            if self.bits == 8 {
                self.t_addr_clk = self.now;
                self.reg = (self.shift & 0x7F) as u8;
                self.read = self.shift & 0x80 != 0;
                if self.read {
                    let v = self.read_value(self.reg);
                    self.regs[self.reg as usize] = v;
                    self.reads[self.reg as usize] += 1;
                    if self.trace {
                        crate::diag!("[bk4819] t={:.3} R {:02X}={:04X}", self.now, self.reg, v);
                    }
                    self.log.push((self.reg, v, true));
                    if self.log_times {
                        self.timed_reads.push((self.now, self.reg, v));
                    }
                }
            }
        }
        if self.read && self.bits >= 8 && self.bits < 24 && (fall || rise) {
            // Present the next data bit while SCK is low and keep it through the high phase.
            let v = self.regs[self.reg as usize];
            let n = if fall { self.bits - 8 } else { self.bits.wrapping_sub(9) }; // the rise at bits 8 is before the first data bit
            if n < 16 {
                self.sdio_out = v & (0x8000 >> n) != 0;
            }
        }
    }

    fn write_reg(&mut self, r: u8, v: u16) {
        self.writes += 1;
        if self.trace {
            crate::diag!("[bk4819] t={:.4} W {:02X}={:04X}", self.now, r, v);
        }
        self.log.push((r, v, false));
        if self.log_times {
            self.timed_writes.push((self.now, r, v));
        }
        if r == 0x38 || r == 0x39 {
            if matches!(self.settle, Settle::Step(s) if self.now - self.last_tune_t >= s) {
                self.stale_hz = self.tuned_hz();
            }
            self.last_tune_t = self.now;
        }
        if matches!(r, 0x38 | 0x39) || r == 0x30 && v & 1 != 0 && !self.rx_on() {
            self.rx_from_t = self.now;
        }
        if matches!(r, 0x07 | 0x08 | 0x51) {
            self.tone_set_t = self.now;
        }
        if r == 0x39 {
            let f = ((v as u64) << 16 | self.regs[0x38] as u64) * 10;
            if f < self.last_tune_hz {
                self.sweeps += 1;
            }
            self.last_tune_hz = f;
        }
        if r == 0x09 {
            self.dtmf_slots[(v >> 12) as usize] = v as u8;
        }
        self.squelch_writes += matches!(r, 0x4D | 0x4E | 0x4F | 0x78) as u64;
        if r == 0x30 && v & 1 != 0 && !self.rx_on() {
            self.rx_since = Some((self.now, self.tuned_hz()));
        }
        match r {
            // Acknowledge: any write moves the pending, enabled (REG_3F) flags into the readable REG_02
            // and clears the pending interrupt (REG_0C bit 0). The value written doesn't select bits:
            // egzumer and NicFW write 02 = 0 and then read 02 for the event flags ([C4] bk4819.c,
            // NicFW fsk.c:9–12); NicFW also writes 0x0008 as a plain ack [inferred from use].
            0x02 => {
                self.evaluate();
                self.irq_latched = self.flags & self.regs[0x3F];
                self.flags = 0;
                self.regs[0x02] = self.irq_latched;
            }
            0x07 => {
                match v >> 13 {
                    0 => self.ctc1 = Some(v & 0x1FFF),
                    1 => self.ctc2 = Some(v & 0x1FFF),
                    _ => {}
                }
                self.regs[0x07] = v;
            }
            0x32 => {
                // REG_32 bit 0 = frequency scan enable, bits 15:14 = scan time 0.2/0.4/0.8/1.6 s [C4 BK4819_EnableFrequencyScan].
                if v & 1 != 0 && self.regs[0x32] & 1 == 0 {
                    self.fc_start = Some(self.now);
                    self.events.push((self.now, "frequency counter started".into()));
                } else if v & 1 == 0 {
                    self.fc_start = None;
                }
                self.regs[0x32] = v;
            }
            0x08 => {
                if v & 0x8000 != 0 { self.cdcss_hi = v & 0x0FFF } else { self.cdcss_lo = v & 0x0FFF }
                self.regs[0x08] = v;
            }
            // FSK [C4 eg bk4819.c:1641 BK4819_SendFSKData; kamilsss655 driver/bk4819.c FskClearFifo/FskEnableTx]:
            // 59 bit 15 / 14 clear the TX / RX FIFO, a rising bit 11 sends the TX FIFO if the TX DSP is on. Air time
            // [S54 §7]: preamble 59[7:4] + 1 bytes, sync 4 bytes if 59 bit 3 else 2, fsk_len() data bytes, and 2 CRC
            // bytes only if 5C bit 6, all at FSK_BAUD.
            0x59 => {
                if v & 0x8000 != 0 {
                    self.fsk_tx_fifo.clear();
                }
                if v & 0x4000 != 0 {
                    self.fsk_rx_fifo.clear();
                    self.fsk_rx_cur = None;
                }
                if v & 0x0800 != 0 && self.regs[0x59] & 0x0800 == 0 {
                    let n = self.fsk_len();
                    let mut b: Vec<u8> = self.fsk_tx_fifo.iter().flat_map(|w| [*w as u8, (*w >> 8) as u8]).collect();
                    b.resize(n, 0);
                    if self.tx_on() {
                        let sync = if v & 0x0008 != 0 { 4 } else { 2 };
                        let crc = if self.regs[0x5C] & 0x0040 != 0 { 2 } else { 0 };
                        let air = (((v >> 4) & 15) as usize + 1 + sync + n + crc) as f64 * 8.0 / FSK_BAUD;
                        self.fsk_tx_end = Some(self.now + air);
                        self.events.push((self.now, format!("FSK TX {} bytes", n)));
                        self.fsk_sent.push((self.now + air, b));
                    } else {
                        self.events.push((self.now, "FSK TX enabled with the TX DSP off (nothing sent)".into()));
                    }
                    self.fsk_tx_fifo.clear();
                }
                self.regs[0x59] = v;
            }
            0x5F => {
                if self.fsk_tx_fifo.len() < FSK_TX_FIFO_WORDS {
                    self.fsk_tx_fifo.push(v);
                } else {
                    self.events.push((self.now, "FSK TX FIFO full (word dropped)".into()));
                }
            }
            _ => self.regs[r as usize & 0x7F] = v,
        }
        if matches!(r, 0x38 | 0x39 | 0x30) {
            if let Some(trace) = &self.diagnostic {
                trace.at_seconds(self.now, "bk_write", || serde_json::json!({
                    "register":r,"raw":v,"frequency_hz":self.tuned_hz()
                }));
            }
        }
        if matches!(r, 0x07 | 0x08 | 0x30 | 0x38 | 0x39 | 0x51 | 0x78) {
            self.evaluate();
        }
    }

    fn read_value(&mut self, r: u8) -> u16 {
        self.evaluate();
        if matches!(r, 0x0C | 0x63 | 0x65 | 0x67) && self.rx_on() {
            self.settling_reads += (self.rise_db() > 0.0) as u64;
            self.stale_reads += (self.receiver_hz() != self.tuned_hz()) as u64;
        }
        let heard = self.heard().cloned();
        match r {
            // bit 0 = interrupt pending (flags & REG_3F mask); bit 1 = squelch open [community].
            // bit 11: 55 Hz tail (STE) found. NicFW `bk4819/bk4819.c:338 bk55Detected` = REG_0C hi & 0x08; egzumer
            // reads bits 11:10 as the CTC type [C4 eg bk4819.c:1636 BK4819_GetCTCType] (10 = CTC2, the tail detector
            // set by REG_07 mode 1, eg bk4819.c:517). Stock tests the same bit [community].
            0x0C => (((self.flags & self.regs[0x3F]) != 0) as u16) | ((self.sq_open as u16) << 1) | self.tone_detected() | ((self.ste_on as u16) << 11),
            // REG_0B[11:8]: DTMF/5-tone code [C4 eg bk4819.c:1621]; other bits keep the written value [inferred].
            0x0B => (self.regs[0x0B] & !0x0F00) | (self.dtmf_code as u16) << 8,
            0x64 => self.voice_amp(),
            0x02 => self.irq_latched,
            0x5F => self.fsk_rx_fifo.pop_front().unwrap_or(0),
            // RSSI, low 9 bits: dBm = raw/2 − 160 [Beken app note S54 §13].
            0x67 => {
                let v = rssi_raw(self.rssi_dbm());
                if let Some(trace) = &self.diagnostic {
                    trace.at_seconds(self.now, "bk_rssi", || serde_json::json!({
                        "register":r,"raw":v,"frequency_hz":self.tuned_hz(),
                        "dwell_us":(self.now - self.last_tune_t) * 1e6
                    }));
                }
                if self.log_rssi {
                    crate::diag!("[rssi] t={:.4} f={:.5} MHz dwell={:.0} us raw={v}", self.now, self.tuned_hz() as f64 / 1e6, (self.now - self.last_tune_t) * 1e6);
                }
                v
            }
            // Noise (low 7 bits) and glitch fall linearly with SNR over the noise floor: 0x50 / 0x40 with no carrier,
            // 0x08 / 0x02 at >= 25 dB SNR [our default; no datasheet curve].
            0x65 => noise_glitch(heard.map(|s| s.dbm - self.noise_floor_dbm), 0x50, 0x08),
            0x63 if self.glitch_settling() => 0xFF,
            0x63 => noise_glitch(heard.map(|s| s.dbm - self.noise_floor_dbm), 0x40, 0x02),
            // Sub-tone scan results [C4 BK4819_GetCxCSSScanResult]: REG_68 bit 15 clear = CTCSS
            // found, bits 12:0 = Hz × 20.64888; REG_69 bit 15 clear = CDCSS found, REG_69/6A bits
            // 11:0 = codeword bits 23:12 / 11:0.
            0x68 => match heard.as_ref().and_then(|s| s.ctcss) {
                Some(hz) => ((hz * 20.64888).round() as u16) & 0x1FFF,
                None => 0x8000,
            },
            // Frequency counter result [C4 BK4819_GetFrequencyScanResult]: REG_0D bit 15 clear =
            // finished, (0D & 0x7FF) << 16 | 0E = frequency in 10 Hz units. It measures the
            // strongest carrier on the air regardless of tuning, once the scan time has passed.
            0x0D | 0x0E => match self.fc_result() {
                Some(f) => if r == 0x0D { ((f >> 16) & 0x7FF) as u16 } else { f as u16 },
                None => if r == 0x0D { 0x8000 } else { 0 },
            },
            0x69 | 0x6A => match heard.as_ref().and_then(|s| s.dcs.map(|c| (c, s.dcs_inv))) {
                Some((c, inv)) => {
                    let cw = golay(c as u32 + 0x800) ^ if inv { 0x7F_FFFF } else { 0 };
                    if r == 0x69 { ((cw >> 12) & 0x0FFF) as u16 } else { (cw & 0x0FFF) as u16 }
                }
                None => if r == 0x69 { 0x8000 } else { 0 },
            },
            _ => self.regs[r as usize],
        }
    }
}

/// DCS Golay (23,12) codeword for 12 data bits (`0x800 | octal code`) [C4 dcs.c DCS_CalculateGolay,
/// checked against NicFW: D000 → 0x63A800, the REG_08 pair it writes].
pub fn golay(data: u32) -> u32 {
    let mut w = data;
    for _ in 0..12 {
        w <<= 1;
        if w & 0x1000 != 0 {
            w ^= 0x08EA;
        }
    }
    data | ((w & 0x0FFE) << 11)
}

/// REG_67 encoding of a level in dBm.
pub fn rssi_raw(dbm: f64) -> u16 {
    (((dbm + 160.0) * 2.0).round().clamp(0.0, 511.0)) as u16
}

impl Default for Bk4819 {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn noise_glitch_falls_with_snr() {
        assert_eq!(super::noise_glitch(None, 0x50, 0x08), 0x50);
        assert_eq!(super::noise_glitch(Some(0.0), 0x50, 0x08), 0x50);
        assert_eq!(super::noise_glitch(Some(12.5), 0x50, 0x08), 0x2C);
        assert_eq!(super::noise_glitch(Some(40.0), 0x50, 0x08), 0x08);
    }

    use super::*;

    #[test]
    fn golay_matches_nicfw_and_k5() {
        assert_eq!(golay(0x800), 0x63A800); // NicFW REG_08 0x0800 / 0x863A
        assert_eq!(golay(0x800 + 0o23), 0x763813);
    }

    #[test]
    fn signal_parse_dcs_octal() {
        let s = Signal::parse("1-2:446.0:-80:dcs=D754I").unwrap();
        assert_eq!((s.dcs, s.dcs_inv), (Some(0o754), true));
    }
}

#[cfg(test)]
mod tone_tests {
    use super::*;

    fn rx(bk: &mut Bk4819, mhz: f64) {
        let w = (mhz * 1e5) as u32;
        bk.regs[0x38] = w as u16;
        bk.regs[0x39] = (w >> 16) as u16;
        bk.regs[0x30] = 0xBFF1;
        bk.now = 1.0;
    }

    #[test]
    fn ctcss_matches_configured_ctc1() {
        let mut bk = Bk4819::new();
        rx(&mut bk, 446.0);
        bk.regs[0x51] = 0x904A; // CxCSS on, CTCSS mode [C4]
        bk.regs[0x07] = (88.5f64 * 20.64888).round() as u16; // CTC1 = 88.5 Hz
        bk.signals.push(Signal::parse("0-:446.0:-70:ctcss=88.5").unwrap());
        assert_eq!(bk.tone_detected(), 1 << 10);
        bk.signals[0].ctcss = Some(94.8);
        assert_eq!(bk.tone_detected(), 0, "wrong tone");
        bk.signals[0].ctcss = Some(89.0); // within 1.5%
        assert_eq!(bk.tone_detected(), 1 << 10);
    }

    #[test]
    fn rssi_skirt_settle_jitter() {
        let mut bk = Bk4819::new();
        rx(&mut bk, 145.0);
        bk.signals.push(Signal::parse("0-:145.050:-60").unwrap());
        bk.skirt = true;
        bk.settle = Settle::Step(0.001);
        bk.regs[0x43] = 0x3028; // wide: passband ±12.5 kHz
        bk.now = 1.0;
        bk.write_reg(0x38, bk.regs[0x38]);
        bk.write_reg(0x39, bk.regs[0x39]);
        bk.now += 0.0005;
        assert_eq!(bk.rssi_dbm(), -125.0, "settling");
        bk.now += 0.0006;
        assert_eq!(bk.rssi_dbm(), -60.0 - 6.0 * 3.0, "50 kHz off = 3 passbands past the edge");
        bk.regs[0x43] = 0x4048; // narrow: ±6.25 kHz
        assert_eq!(bk.rssi_dbm(), -60.0 - 6.0 * 7.0);
        bk.jitter_db = 3.0;
        let j = bk.rssi_dbm() + 102.0;
        assert!(j.abs() <= 3.0 && j != 0.0, "jitter {j}");
    }

    #[test]
    fn rssi_climbs_and_tones_take_time() {
        let mut bk = Bk4819::new();
        bk.tone_s = 0.125;
        bk.signals.push(Signal::parse("0-:162.550:-70:ctcss=100").unwrap());
        bk.tones.push((1.0, 1050.0, 8.0));
        bk.now = 1.0;
        rx(&mut bk, 162.55);
        bk.write_reg(0x30, 0x0000);
        bk.write_reg(0x30, 0xBFF1);
        bk.now = 1.0075;
        let low = -70.0 - bk.rssi_dbm();
        assert!((13.0..=16.0).contains(&low) && bk.read_value(0x63) == 0xFF, "{low}");
        bk.now = 1.0115;
        let low = -70.0 - bk.rssi_dbm();
        assert!((5.0..=9.0).contains(&low), "{low}");
        assert!(bk.read_value(0x63) < 200);
        bk.now = 1.021;
        assert_eq!(bk.rssi_dbm(), -70.0);
        bk.write_reg(0x51, 0x944A);
        bk.write_reg(0x07, 5420);
        bk.now = 1.14;
        assert_eq!(bk.tone_detected(), 0);
        bk.now = 1.15;
        assert_eq!(bk.tone_detected(), 0x0400);
        bk.tones[0].1 = 1100.0;
        assert_eq!(bk.tone_detected(), 0);
        bk.tones[0].1 = 1050.0;
        bk.now = 9.0;
        assert_eq!(bk.tone_detected(), 0, "the tone is over");
    }

    fn retune(bk: &mut Bk4819, mhz: f64, restart: bool) {
        let f = (mhz * 1e5).round() as u32;
        bk.write_reg(0x39, (f >> 16) as u16);
        bk.write_reg(0x38, f as u16);
        if restart {
            bk.write_reg(0x30, 0x0200);
            bk.write_reg(0x30, 0xBFF1);
        }
    }

    #[test]
    fn measured_retune_climbs_and_holds_squelch() {
        let mut bk = Bk4819::new();
        bk.signals.push(Signal::parse("0-:146.52:-84").unwrap());
        bk.write_reg(0x78, 0x4846);
        bk.now = 1.0;
        retune(&mut bk, 146.52, true);
        let mut at = |ms: f64| {
            bk.now = 1.0 + (ms - RETUNE_MS - READ_TAIL_MS) / 1e3;
            (bk.read_value(0x67) as f64 / 2.0 - 160.0, bk.read_value(0x63), bk.read_value(0x0C) & 2)
        };
        assert_eq!(at(7.5), (-103.0, 255, 0), "19 dB short, glitch full, squelch closed");
        assert_eq!(at(11.0).1, 255);
        let (dbm, glitch, sq) = at(11.5);
        assert!(dbm == -92.0 && glitch < 200 && sq == 2, "{dbm} {glitch} {sq}");
        assert_eq!(at(21.0).0, -84.0);
        assert_eq!((bk.settling_reads > 0, bk.stale_reads), (true, 0));
    }

    #[test]
    fn retune_needs_rx_off_and_on() {
        let mut bk = Bk4819::new();
        bk.signals.push(Signal::parse("0-:146.52:-84").unwrap());
        bk.now = 1.0;
        retune(&mut bk, 146.52, true);
        bk.now = 1.1;
        retune(&mut bk, 147.02, false);
        bk.now = 1.12;
        assert_eq!(rssi_raw(-84.0), bk.read_value(0x67), "still on the old frequency");
        assert_eq!(bk.stale_reads, 1);
        retune(&mut bk, 147.02, true);
        bk.now = 1.2;
        assert_eq!(rssi_raw(-125.0), bk.read_value(0x67));
    }

    #[test]
    fn tone_selcall_1050() {
        let mut bk = Bk4819::new();
        rx(&mut bk, 162.55);
        for i in 0..16u16 {
            bk.write_reg(0x09, i << 12 | 91);
        }
        bk.regs[0x24] = 0x8C6E;
        assert!(bk.tone_selcall_hit(1050.0));
        assert!(!bk.tone_selcall_hit(1500.0), "other tone");
        bk.regs[0x24] = 0x8C7E; // DTMF mode (bit 4)
        assert!(!bk.tone_selcall_hit(1050.0));
    }

    #[test]
    fn cdcss_positive_and_negative() {
        let mut bk = Bk4819::new();
        rx(&mut bk, 446.0);
        bk.regs[0x51] = 0x804A; // CDCSS mode
        let cw = golay(0x800 + 0o754);
        bk.write_reg(0x08, (cw & 0xFFF) as u16);
        bk.write_reg(0x08, 0x8000 | ((cw >> 12) & 0xFFF) as u16);
        bk.signals.push(Signal::parse("0-:446.0:-70:dcs=754").unwrap());
        assert_eq!(bk.tone_detected(), 1 << 14);
        bk.signals[0].dcs_inv = true;
        assert_eq!(bk.tone_detected(), 1 << 15);
        bk.signals[0].dcs = Some(0o023);
        assert_eq!(bk.tone_detected(), 0);
    }
}

#[cfg(test)]
mod irq_tests {
    use super::*;

    #[test]
    fn reg02_ack_then_read_returns_the_event_flags() {
        let mut bk = Bk4819::new();
        bk.regs[0x30] = 0xBFF1;
        bk.regs[0x38] = (44_600_000u32 & 0xFFFF) as u16;
        bk.regs[0x39] = (44_600_000u32 >> 16) as u16;
        bk.write_reg(0x3F, IRQ_SQUELCH_FOUND | IRQ_SQUELCH_LOST);
        bk.signals.push(Signal::parse("1-2:446.0:-70").unwrap());
        bk.now = 1.5;
        // Squelch opens: IRQ pending.
        assert_eq!(bk.read_value(0x0C) & 1, 1, "REG_0C bit 0 = interrupt pending");
        // egzumer/NicFW acknowledge: write 02 = 0, then read 02.
        bk.write_reg(0x02, 0);
        assert_eq!(bk.read_value(0x02), IRQ_SQUELCH_FOUND, "read after the ack returns the event");
        assert_eq!(bk.read_value(0x0C) & 1, 0, "the ack clears the pending interrupt");
        assert_eq!(bk.read_value(0x02), IRQ_SQUELCH_FOUND, "REG_02 holds its value until the next ack");
        // Squelch closes, and masked-out events never appear.
        bk.now = 2.5;
        bk.write_reg(0x02, 0x0008); // the value written doesn't matter
        assert_eq!(bk.read_value(0x02), IRQ_SQUELCH_LOST);
        bk.write_reg(0x02, 0);
        assert_eq!(bk.read_value(0x02), 0, "nothing new since the last ack");
    }

    #[test]
    fn reg02_only_latches_enabled_sources() {
        let mut bk = Bk4819::new();
        bk.regs[0x30] = 0xBFF1;
        bk.regs[0x38] = (44_600_000u32 & 0xFFFF) as u16;
        bk.regs[0x39] = (44_600_000u32 >> 16) as u16;
        bk.write_reg(0x3F, 0x0800); // stock's mask (DTMF only)
        bk.signals.push(Signal::parse("0-:446.0:-70").unwrap());
        bk.now = 1.0;
        assert_eq!(bk.read_value(0x0C) & 1, 0, "squelch event isn't enabled");
        bk.write_reg(0x02, 0);
        assert_eq!(bk.read_value(0x02), 0);
    }
}

#[cfg(test)]
mod fsk_tests {
    use super::*;

    #[test]
    fn tx_frame_is_captured_and_finishes() {
        let mut bk = Bk4819::new();
        bk.write_reg(0x30, 0xC1FE);
        bk.write_reg(0x3F, IRQ_FSK_TX_DONE);
        bk.write_reg(0x5D, 0x0400);
        bk.write_reg(0x59, 0x8000 | 0x00F8);
        bk.write_reg(0x5F, 0x4864);
        bk.write_reg(0x5F, 0x0049);
        bk.write_reg(0x59, 0x08F8);
        assert_eq!(bk.fsk_sent[0].1, vec![0x64, 0x48, 0x49, 0x00, 0x00], "5D = 0x0400 is 5 bytes");
        assert_eq!(bk.read_value(0x0C) & 1, 0, "not finished yet");
        bk.now = 0.2; // (16 + 4 + 5 + 0, CRC off) bytes at 1200 Bd = 0.167 s
        assert_eq!(bk.read_value(0x0C) & 1, 1);
        bk.write_reg(0x02, 0);
        assert_eq!(bk.read_value(0x02), IRQ_FSK_TX_DONE);
    }

    #[test]
    fn rx_words_arrive_then_finish() {
        let mut bk = Bk4819::new();
        bk.write_reg(0x30, 0xBFF1);
        bk.write_reg(0x58, 0x3F03);
        bk.write_reg(0x5D, 0x0400);
        bk.write_reg(0x5E, 0x0201);
        bk.write_reg(0x3F, IRQ_FSK_RX_DONE | IRQ_FSK_ALMOST_FULL | IRQ_FSK_SYNC);
        bk.write_reg(0x59, 0x1008);
        bk.fsk_air.push((1.0, vec![0x66, 0x01, 0x02]));
        bk.now = 1.0;
        bk.write_reg(0x02, 0);
        assert_eq!(bk.read_value(0x02), IRQ_FSK_SYNC);
        bk.now = 1.02; // one word (13.3 ms)
        bk.write_reg(0x02, 0);
        assert_eq!(bk.read_value(0x02), IRQ_FSK_ALMOST_FULL);
        assert_eq!(bk.read_value(0x5F), 0x0166);
        bk.now = 1.1;
        bk.write_reg(0x02, 0);
        assert_eq!(bk.read_value(0x02), IRQ_FSK_ALMOST_FULL | IRQ_FSK_RX_DONE);
        assert_eq!(bk.read_value(0x5F), 0x0002, "padded to REG_5D's length");
    }

    /// Stock 240625's key-up burst (5C = 5665 CRC on, 5D = 1700; 59 = 2828): 3 preamble + 4 sync + 24 data
    /// + 2 CRC bytes = 220 ms at 1200 Bd [S54 §7].
    #[test]
    fn tx_air_time_follows_59_5c_5d() {
        let mut bk = Bk4819::new();
        bk.write_reg(0x30, 0xC1FE);
        bk.write_reg(0x5C, 0x5665);
        bk.write_reg(0x5D, 0x1700);
        bk.write_reg(0x59, 0x8028);
        bk.write_reg(0x59, 0x2828);
        assert_eq!(bk.fsk_sent[0].1.len(), 24);
        assert!((bk.fsk_sent[0].0 - 0.220).abs() < 1e-9, "{}", bk.fsk_sent[0].0);
        // 2-byte sync, CRC off, 0x0F00 = 16 bytes: (1 + 2 + 16) bytes = 126.7 ms
        let mut bk = Bk4819::new();
        bk.write_reg(0x30, 0xC1FE);
        bk.write_reg(0x5D, 0x0F00);
        bk.write_reg(0x59, 0x0800);
        assert_eq!(bk.fsk_sent[0].1.len(), 16);
        assert!((bk.fsk_sent[0].0 - 19.0 * 8.0 / 1200.0).abs() < 1e-9);
    }

    #[test]
    fn fifo_depths() {
        let mut bk = Bk4819::new();
        bk.write_reg(0x30, 0xC1FE);
        bk.write_reg(0x5D, 0xFFE0); // 2048 bytes
        for i in 0..130 {
            bk.write_reg(0x5F, i);
        }
        bk.write_reg(0x59, 0x0808);
        assert_eq!(bk.fsk_sent[0].1[254..256], [127, 0], "word 127 kept");
        assert_eq!(bk.fsk_sent[0].1[256], 0, "words 128, 129 dropped");
        let mut bk = Bk4819::new();
        bk.write_reg(0x30, 0xBFF1);
        bk.write_reg(0x58, 0x0001);
        bk.write_reg(0x5D, 0x1300); // 20 bytes = 10 words
        bk.write_reg(0x59, 0x1008);
        bk.fsk_air.push((1.0, (0..20).collect()));
        bk.now = 1.0;
        bk.write_reg(0x02, 0);
        bk.now = 2.0;
        bk.write_reg(0x02, 0);
        let got: Vec<u16> = (0..10).map(|_| bk.read_value(0x5F)).collect();
        assert_eq!(&got[..8], &[0x0100, 0x0302, 0x0504, 0x0706, 0x0908, 0x0B0A, 0x0D0C, 0x0F0E]);
        assert_eq!(&got[8..], &[0, 0], "words 9 and 10 overflowed");
    }
}
