// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the model takes on trust, and how good the evidence for each choice is.

/// How well a modelling choice is supported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Evidence {
    /// Evidence disagrees.
    Conflicting,
    /// A reading of what firmware does, or a default; nobody has checked it.
    Guess,
    /// A vendor document or the schematic says so; not checked on a radio.
    Documented,
    /// Observed on a TD-H3, by limehawk or with this project's own probe.
    Measured,
}

impl Evidence {
    pub fn label(self) -> &'static str {
        match self {
            Evidence::Conflicting => "Conflicting",
            Evidence::Guess => "Unchecked",
            Evidence::Documented => "Documented",
            Evidence::Measured => "Measured",
        }
    }
}

pub struct Assumption {
    pub key: &'static str,
    pub title: &'static str,
    pub evidence: Evidence,
    /// What the model does and why.
    pub basis: &'static str,
    /// What is still open.
    pub open: &'static str,
}

pub fn assumption(key: &str) -> Option<&'static Assumption> {
    ASSUMPTIONS.iter().find(|a| a.key == key)
}

/// What each `Board::assume` key means, its evidence and what would settle it. Sources: docs/accuracy.md.
pub const ASSUMPTIONS: &[Assumption] = &[
    Assumption { key: "bk4819-settling", title: "RSSI and squelch after a retune", evidence: Evidence::Measured,
        basis: "RSSI climbs for about 20 ms and squelch stays shut for the first 11 ms.",
        open: "Measured by limehawk on a -84 dBm station. The early shape may differ on strong signals." },
    Assumption { key: "bk4819-settling-step", title: "Simplified RSSI settling", evidence: Evidence::Guess,
        basis: "RSSI holds the noise floor for a set time, then jumps to its level.",
        open: "You chose this. A real chip climbs gradually over about 20 ms." },
    Assumption { key: "bk4819-retune", title: "Retune without restarting receive", evidence: Evidence::Measured,
        basis: "The firmware changed frequency without turning receive off and on, so the chip stayed on the old one.",
        open: "limehawk watched for 20 ms. Whether it moves later is unknown." },
    Assumption { key: "bk4819-rssi-scale", title: "RSSI scale", evidence: Evidence::Documented,
        basis: "dBm = raw / 2 - 160, from Beken's application note.",
        open: "Loss between the antenna and the chip isn't included." },
    Assumption { key: "bk4819-squelch-thresholds", title: "Squelch thresholds", evidence: Evidence::Guess,
        basis: "Squelch opens on the RSSI threshold alone. The real chip also checks noise and glitches.",
        open: "limehawk saw RSSI alone open on band noise, so weak signals will differ." },
    Assumption { key: "bk4819-data-rise", title: "Slow data line of the radio chip", evidence: Evidence::Measured,
        basis: "A bit that goes from 0 to 1 needs 0.55 us after the clock falls before the MCU reads it as 1. On a radio a wait of 0.31 us was too short and 0.54 us was enough.",
        open: "One radio at one temperature. Where between the two it lies, and how it differs on another radio or in the cold." },
    Assumption { key: "bk4819-noise-glitch", title: "Noise and glitch readings", evidence: Evidence::Guess,
        basis: "Both fall in a straight line as the signal rises 25 dB above the floor.",
        open: "The numbers are a guess. No document gives the curve." },
    Assumption { key: "fm-sda-readback", title: "Reading the FM chip", evidence: Evidence::Conflicting,
        basis: "The model lets firmware read the FM chip through P3.6, as stock and NicFW try to.",
        open: "Released P3.6 read 0 on two radios. Try --fm-sda-low to test that case." },
    Assumption { key: "fm-sda-low", title: "Released FM data line", evidence: Evidence::Guess,
        basis: "Released P3.6 read 0 even with the MCU pull-up on. We assume the FM chip sees the same low.",
        open: "The MCU input alone cannot tell us the voltage at the FM chip." },
    Assumption { key: "battery-scale", title: "Battery scale", evidence: Evidence::Measured,
        basis: "2.058 mV per count, from the schematic's divider and the chip's 2.0 V reference. A meter gave 2.064 and 2.062 at 7.27 and 8.13 V, with the packs out of the radio.",
        open: "One radio. Readings vary by about 8 counts there and not at all here." },
    Assumption { key: "cpu-timing", title: "CPU speed", evidence: Evidence::Measured,
        basis: "79 instruction timings from one TD-H3 at 48 MHz. A register read by limehawk's firmware takes 0.243 ms here and 0.24 to 0.25 ms on its radio.",
        open: "Some instructions, and the time to enter an interrupt, are inferred from similar ones (src/clocks.rs)." },
    Assumption { key: "lcd-glass-mapping", title: "Screen position and colour", evidence: Evidence::Measured,
        basis: "limehawk's screen settings draw correctly on its radios and here. The panel swaps red and blue, so the emulator does too.",
        open: "Only the settings stock and NicFW use are covered." },
    Assumption { key: "keypad-column-pullups", title: "Keypad pull-ups", evidence: Evidence::Measured,
        basis: "On one TD-H3, released columns read high and released rows read low after a scan with no keys pressed. Holding 1, 2 or 3 lifts its row unless a side key grounds that column.",
        open: "The wiring and voltages of other models are less certain." },
    Assumption { key: "keypad-input-threshold", title: "TD-H3 keypad recovery", evidence: Evidence::Guess,
        basis: "The default counts a line as high at half supply. With the schematic's parts this fits 380 single presses on one radio. Whole-port reads count even if the firmware ignores some bits.",
        open: "The threshold, component values and recovery with several keys held have not been measured. No bounce or leakage is modelled." },
    Assumption { key: "ta-window-wide", title: "Protected register writes", evidence: Evidence::Guess,
        basis: "The model accepts a protected write a few instructions after its unlock.",
        open: "The manual allows no gap. A real chip might ignore the write." },
    Assumption { key: "wdt-period", title: "Watchdog period", evidence: Evidence::Measured,
        basis: "Taken from the reference manual's table. The longest setting took the table's 1.40 s on a TD-H3. The count is the longest gap as a percentage of the limit.",
        open: "The shorter settings weren't timed." },
];
