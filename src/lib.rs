// SPDX-License-Identifier: MIT OR Apache-2.0
//! An emulator for TIDRADIO handheld radios: the 8051 microcontroller, the chips around it and the wiring
//! between them. It runs unmodified firmware images.
// Board tables and the CPU core read clearer as written: nested tuple tables, MCS-51 DIV's explicit B=0 case
// (OV set), index loops over parallel arrays, and the host's Wait* states.
#![allow(clippy::type_complexity, clippy::manual_checked_ops, clippy::needless_range_loop, clippy::enum_variant_names, clippy::items_after_test_module)]

pub mod assumptions;
pub mod audio;
pub mod battery;
pub mod board;
pub mod boards;
pub mod capture;
pub mod chip;
pub mod cli;
pub mod clocks;
pub mod cpu;
pub mod diag;
pub mod host;
pub mod mdu;
pub mod oracle;
pub mod png;
pub mod pool;
pub mod profile;
pub mod scenario;
pub mod serial;
pub mod timing;
pub mod tui;
pub mod tx_safety;
pub mod ui;
pub mod voice_chip;
