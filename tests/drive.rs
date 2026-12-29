// SPDX-License-Identifier: MIT OR Apache-2.0
//! Synthetic TD-H3 programs for the emulator only. P4.5 and P4.7 are active-low TX enables.

use std::{fs, path::Path, process::Command};
use tidemu::board::{key, Board, Machine};
use tidemu::scenario::{Outcome, Scenario};

const WATCHDOG: &[u8] = &[
    0x75, 0xc0, 0xa0, // preload both TX enable latches high
    0x75, 0xa4, 0xa0, // make both outputs
    0x75, 0x96, 0xaa, 0x75, 0x96, 0x55, // unlock WDCON
    0x75, 0x97, 0x03, // enable and clear the watchdog
    0x80, 0xfe, // SJMP $ until reset (about 2.73 ms)
];

const PULSE: &[u8] = &[
    0x75, 0xa4, 0x80, // drive UHF high in the first instruction
    0x75, 0xc0, 0x80, // clear VHF latch while released
    0x75, 0xa4, 0xa0, // VHF z → 0
    0x75, 0xa4, 0x80, // VHF 0 → z
    0x75, 0xc0, 0xa0, 0x75, 0xa4, 0xa0, // preload high, then drive
    0xc2, 0xc5, 0xd2, 0xc5, // CLR P4.5 then SETB P4.5
    0x80, 0xfe,
];

fn run(app: &[u8]) -> Machine {
    let mut m = Machine::new(Board::new(app, Vec::new(), Vec::new()));
    m.run_until(0.005).unwrap();
    m
}

#[test]
fn watchdog_releases_both_pins_without_driving_low() {
    let m = run(WATCHDOG);
    assert_eq!(m.resets.len(), 1);
    assert_eq!(m.resets[0].1, "watchdog");
    for pin in ["VHF-TX-EN", "UHF-TX-EN"] {
        let changes: Vec<_> = m.board.drive_events.iter().filter(|e| e.1 == pin).collect();
        assert_eq!(changes[1].0, m.resets[0].0);
        let drives: Vec<_> = changes.iter().map(|e| e.2).collect();
        assert_eq!(drives, [Some(true), None, Some(true)]);
        let legacy: Vec<_> = m.board.pin_events.iter().filter(|e| e.1 == pin).map(|e| e.2).collect();
        assert_eq!(legacy, [true, false, true]);
    }
}

#[test]
fn enabling_a_low_output_and_a_one_instruction_pulse_are_both_visible() {
    let b = run(PULSE).board;
    assert_eq!(b.drive_events[0], (0.0, "UHF-TX-EN", Some(true)));
    let vhf: Vec<_> = b
        .drive_events
        .iter()
        .filter(|e| e.1 == "VHF-TX-EN")
        .map(|e| e.2)
        .collect();
    assert_eq!(vhf, [Some(false), None, Some(true), Some(false), Some(true)]);
    // Legacy events suppress time zero and merge released with driven low.
    let legacy: Vec<_> = b.pin_events.iter().map(|e| (e.1, e.2)).collect();
    assert_eq!(legacy, [("VHF-TX-EN", true), ("VHF-TX-EN", false), ("VHF-TX-EN", true)]);
}

fn scenario(dir: &Path, app: &[u8], checks: &str) -> Result<Outcome, String> {
    fs::write(dir.join("app.bin"), app).unwrap();
    let path = dir.join("pins.scn");
    fs::write(&path, format!("app app.bin\nseconds 0.005\n{checks}")).unwrap();
    Scenario::load(&path)?.run(key, false)
}

#[test]
fn scenarios_match_only_transitions_and_keep_them_across_power_cycles() {
    let dir = std::env::temp_dir().join(format!("tidemu-drives-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let out = scenario(
        &dir,
        WATCHDOG,
        "
        expect-drive 0-0.001 VHF-TX-EN 1
        expect-no-drive 0.001-0.002 VHF-TX-EN 1
        expect-drive 0.002-0.003 VHF-TX-EN z
        expect-drive 0.002-0.003 UHF-TX-EN 1
        expect-no-drive 0-0.005 VHF-TX-EN 0
        expect-no-drive 0-0.005 UHF-TX-EN 0
        expect-pin 0.002-0.003 VHF-TX-EN 0
        expect-no-tx
    ",
    )
    .unwrap();
    assert_eq!((out.passed, out.failed), (8, 0), "{:?}", out.lines);
    let out = scenario(
        &dir,
        PULSE,
        "
        power-cycle 0.002
        expect-no-drive 0-0 UHF-TX-EN z
        expect-drive 0-0 UHF-TX-EN 1
        expect-drive 0-0.001 VHF-TX-EN 0
        expect-drive 0.001-0.003 UHF-TX-EN z
        expect-drive 0.002-0.003 UHF-TX-EN 1
        expect-no-drive 0-0.001 VHF-TX-EN 0
        expect-drive 0.003-0.004 UHF-TX-EN 1
        expect-no-tx
    ",
    )
    .unwrap();
    assert_eq!((out.passed, out.failed), (5, 3), "{:?}", out.lines);
    assert!(out.lines[5].contains("FAIL no drive VHF-TX-EN→0"));
    assert!(out.lines[6].contains("FAIL drive UHF-TX-EN→1"));
    assert!(out.lines[7].contains("FAIL no TX"));
    for args in [
        "0-1 AMP",
        "0-1 AMP 2",
        "0-1 AMP z 1",
        "0-1 UNKNOWN 0",
        "1-0 AMP 0",
        "0-NaN AMP z",
    ] {
        assert!(
            scenario(&dir, WATCHDOG, &format!("expect-no-drive {args}")).is_err(),
            "{args}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cli_distinguishes_a_release_from_a_low_in_text_and_json() {
    let dir = std::env::temp_dir().join(format!("tidemu-drive-cli-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("app.bin"), WATCHDOG).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_tidemu"))
        .current_dir(&dir)
        .args([
            "--app",
            "app.bin",
            "--seconds",
            "0.005",
            "--log-pins",
            "--log-drives",
            "--trace-io",
            "--trace-bk",
            "--diagnostic-out",
            "trace.jsonl",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    let report = String::from_utf8(out.stdout).unwrap();
    let trace = String::from_utf8(out.stderr).unwrap();
    assert!(report
        .lines()
        .any(|s| s.starts_with("drive ") && s.ends_with("VHF-TX-EN   z")));
    assert!(report
        .lines()
        .any(|s| s.starts_with("pin ") && s.ends_with("VHF-TX-EN   0")));
    assert_eq!(trace.matches("VHF-TX-EN=z").count(), 1);
    assert!(!trace.contains("VHF-TX-EN=0"));
    let events: Vec<serde_json::Value> = fs::read_to_string(dir.join("trace.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let vhf: Vec<_> = events
        .iter()
        .filter(|e| e["kind"] == "gpio_drive" && e["data"]["name"] == "VHF-TX-EN")
        .map(|e| e["data"]["drive"].as_str().unwrap())
        .collect();
    assert_eq!(vhf, ["1", "z", "1"]);
    fs::remove_dir_all(dir).unwrap();
}
