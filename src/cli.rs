// SPDX-License-Identifier: MIT OR Apache-2.0
//! The command line: run an image, a scenario or the terminal interface, then print a report.

use crate::board::{drive_label, key, BootMap, Board, Machine};
use crate::png;
use std::collections::BTreeMap;

const USAGE: &str = "usage: tidemu --app IMAGE.bin [options]\n       tidemu --scenario FILE.scn [MORE.scn ...] [--update] [--verbose] [--jobs N]   (see src/scenario.rs)
  --board NAME           td-h3 (default) | td-h8b | td-h8a (alias tid-700): pin map and RF chip (src/boards.rs)
  --font FILE            GT21L16S2Y image; nicsure's 0x1FFE00-byte dump is unshifted
                         automatically (--font-raw to skip)
  --eeprom FILE          AT24C64 image to load (default: blank 0xFF)
  --eeprom-out FILE      write the EEPROM image here at exit
  --eeprom-nack A:T0-T1  reads that start at A (hex) are not acknowledged between T0 and T1 s; comma-separated
  --boot FILE            bootloader image (prepend the missing 0x02 yourself, or use --boot-fix)
  --boot-fix             prepend 0x02 to the bootloader dump
  --boot-map remap|linear  how BOOT mode maps code (default remap)
  --boot-base ADDR       bootloader flash base (default 0xF800)
  --seconds S            simulated run time (default 3; 0 = forever)
  --png FILE             screenshot at exit (glass: 128x128 TD-H3, 160x128 H8; x3)
  --full-canvas          screenshot the firmware's raw 256x256 (column, page) space instead
  --shots DIR:INTERVAL   screenshot every INTERVAL seconds into DIR
  --keys SCRIPT          e.g. \"1.0:menu+ 1.2:menu- 2:ptt+\" (time:key+ press, key- release);
                         mR.C presses raw matrix row R, column C of the board (R = row count: to ground)
  --adc CH=RAW           ADC channel raw value (default 8=0xD00)
  --uart1-in HEX         bytes queued to UART1 RX (cable)
  --uart1-in-file FILE   raw bytes queued to UART1 RX
  --flash IMAGE          act as a flasher host on UART1 (needs --boot and a key held at power-on)
  --uart1-tcp ADDR       bridge UART1 (cable) to a TCP listener, e.g. 127.0.0.1:7001 (implies --realtime)
  --uart0-tcp ADDR       bridge UART0 (BLE) likewise
  --realtime             pace emulated time to the wall clock
  --timing PC            main-loop pass (PC = loop top), longest EA=0 window, handler runs, latency bound (src/timing.rs)
  --profile-out FILE     exclusive system clocks by PC; scenarios require --timing PC and one file
  --tui                  interactive terminal UI (ratatui; truecolour, mouse; best >= 166x67); q quits
  --tui-graphics MODE    TUI glass: auto (query the terminal) | kitty | iterm | sixel | halfblocks
  --remote-oracle T      NicFW: send 4A at T s, check mirrored fill records against the glass
  --signal SPEC          on-air signal T0-T1:MHZ:DBM[:ctcss=HZ|:dcs=NNN][:width=HZ], repeatable
                         (T1 empty = forever), e.g. --signal 2-6:144.000:-70:ctcss=88.5
  --dtmf T:DIGITS        DTMF digits on the air from T s (100 ms on/off each), repeatable
  --voice T0-T1:LEVEL    BK4819 REG_64 voice amplitude in a window (stock software VOX), repeatable
  --ste T                55 Hz squelch tail (REG_0C bit 11) for 0.25 s from T, repeatable
  --battery-ramp T0-T1:RAW0-RAW1  battery ADC (ch 8) ramp, holds RAW1 after T1; repeatable (~2.058 mV/count)
  --tx-sag RAW           battery counts lost while the BK4819 transmits
  --tx-sag-model M       TX load sag: default | R_MOHM:I_MA:TAU_MS (APC-duty scaled)
  --fm-station MHZ:RSSI   FM broadcast station for the RDA5807 (RSSI 0-127), repeatable
  --log-pins             legacy changes of driven high (1), low or released (0)
  --log-drives           watched output changes, 0 = low, 1 = high, z = released
  --noise-floor DBM      RSSI with no signal (default -125)
  --settle-us N          simple step instead of the measured ~20 ms climb: REG_67 reads the floor for N µs after a REG_38/39 write
  --fm-sda-low           on TD-H3, released P3.6 stays low on the FM/U4 wire (also with --scenario)
  --key-high X           TD-H3 keypad input threshold as a fraction of supply (default 0.5, try 0.7)
  --sdio-rise-us N       how long the BK4819's data line takes to read 1 (TD-H3 default 0.55, from a radio; 0 = at once)
  --jitter DB            ±DB RSSI jitter hashed from frequency and sweep count (default 0)
  --skirt                REG_67 off-channel skirt keyed on REG_43 (default: the ±width box)
  --log-rssi             print each REG_67 read with the µs since the last retune
  --uart1-wait BYTE      hold UART1 RX until the radio has sent BYTE (e.g. 0xA5 beacon)
  --movx-ri-page 0|dph|p2  MOVX @Ri high address byte: 0 (as reads on a TD-H3, default), DPH (the manual) or P2 (classic 8051)
  --tsys-per-cycle X     CPU speed: 2 as measured (default), 3 takes half as long again; fractions OK
  --no-wdt-reset         log WDT overflows instead of resetting
  --trace-u4             decode the U4 voice chip wire (P4.2 clock, P3.6 data)
  --diagnostic-out FILE  bounded JSONL capture (headless app runs)
  --trace-bk --trace-eeprom --trace-lcd --trace-io --trace-i2c --trace-rda
                         --trace-bk and --trace-io include watched drive changes
  --trace-audio          log amp (P4.3) / REG_47 / AF DAC / FM mute changes and P4.6 beeps (Hz, ms)
  --profile              print the hottest PCs
  --trace-calls A,B,...  count callers (return address − 3) of each entry to A, B…; --call-log prints each
  --watch-pc A,B,...     dump registers and IRAM 0x00-0x7F when PC hits (first 200 hits)";

fn parse_num(s: &str) -> Result<u64, String> {
    let r = if let Some(h) = s.strip_prefix("0x") { u64::from_str_radix(h, 16) } else { s.parse() };
    r.map_err(|e| format!("bad number {s}: {e}"))
}

fn read(path: &str) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{path}: {e}"))
}

fn screenshot(m: &Machine, path: &str, full: bool) -> Result<(), String> {
    let lcd = &m.board.lcd;
    let (w, h, rgb) = if full { (256, 256, lcd.rgb(0, 0, 256, 256)) } else { let (w, h) = lcd.glass_size(); (w, h, lcd.glass_rgb()) };
    std::fs::write(path, png::encode_rgb(w, h, &rgb, 3)).map_err(|e| format!("{path}: {e}"))
}

/// One scenario file's result.
enum Ran {
    Skipped(String),
    Done(crate::scenario::Outcome),
}

/// How many scenarios run at once: --jobs, else $TIDEMU_JOBS, else 4.
fn scenario_jobs(flag: Option<&String>) -> Result<usize, String> {
    let env = std::env::var("TIDEMU_JOBS").ok();
    match flag.or(env.as_ref()) {
        Some(v) => v.parse().ok().filter(|n| *n > 0).ok_or(format!("--jobs / TIDEMU_JOBS: a positive number, not {v:?}")),
        None => Ok(std::thread::available_parallelism().map_or(1, |n| n.get()).min(4)),
    }
}

/// Run the command line with these arguments (without the program name).
pub fn run(args: Vec<String>) -> Result<(), String> {
    let mut opt: BTreeMap<String, String> = BTreeMap::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if !a.starts_with("--") {
            if a.ends_with(".scn") {
                i += 1;
                continue;
            }
            return Err(format!("unexpected {a}\n{USAGE}"));
        }
        let k = a[2..].to_string();
        let flag = (k.starts_with("trace") && k != "trace-calls") || matches!(k.as_str(), "call-log" | "update" | "verbose" | "log-pins" | "log-drives" | "tui" | "realtime" | "full-canvas" | "font-raw" | "profile" | "boot-fix" | "no-wdt-reset" | "log-rssi" | "fm-sda-low" | "skirt" | "help");
        if flag {
            opt.insert(k, String::new());
            i += 1;
        } else {
            let v = args.get(i + 1).ok_or(format!("--{k} needs a value"))?;
            opt.insert(k, v.clone());
            i += 2;
        }
    }
    if opt.contains_key("diagnostic-out") && ["scenario", "tui"].iter().any(|mode| opt.contains_key(*mode)) {
        return Err("--diagnostic-out requires a headless --app run".into());
    }
    let key_high = opt.get("key-high").map(|v| v.parse::<f64>()
        .map_err(|_| "--key-high needs a fraction of the supply")).transpose()?;
    if let Some(first) = opt.get("scenario").cloned() {
        // All .scn arguments (the first one is the --scenario value).
        let mut files = vec![first.clone()];
        files.extend(args.iter().filter(|a| a.ends_with(".scn") && **a != first).cloned());
        let measurement = opt.get("profile-out").map(|path| -> Result<_, String> {
            let pc = opt.get("timing").ok_or("scenario --profile-out requires --timing PC")?;
            Ok((parse_num(pc)? as u16, std::path::Path::new(path)))
        }).transpose()?;
        if measurement.is_some() && files.len() != 1 {
            return Err("scenario --profile-out requires exactly one scenario".into());
        }
        let update = opt.contains_key("update");
        let run_one = |f: &str| -> Result<Ran, String> {
            let mut sc = crate::scenario::Scenario::load(std::path::Path::new(f))?;
            if let Some(why) = sc.skip {
                return Ok(Ran::Skipped(why));
            }
            if let Some(v) = opt.get("movx-ri-page") {
                sc.movx_ri = crate::board::RiPage::parse(v).ok_or("--movx-ri-page: 0, dph or p2")?;
            }
            sc.key_high = key_high.or(sc.key_high);
            sc.fm_sda_low |= opt.contains_key("fm-sda-low");
            sc.trace_bk = opt.contains_key("trace-bk");
            if let Some(v) = opt.get("settle-us") {
                sc.settle_us = Some(parse_num(v)? as f64);
            }
            if let Some(v) = opt.get("eeprom-twr-ms") {
                sc.eeprom_twr = Some(parse_num(v)? as f64 / 1000.0);
            }
            sc.run_measured(key, update, measurement).map(Ran::Done)
        };
        // --update rewrites the scenario files, and the same file may be listed twice: one at a time.
        let jobs = if update { 1 } else { scenario_jobs(opt.get("jobs"))? };
        let (mut pass, mut fail, mut skipped) = (0, 0, 0);
        crate::pool::run_ordered(&files, jobs, |f| run_one(f), |f, ran| -> Result<(), String> {
            let o = match ran? {
                Ran::Skipped(why) => {
                    println!("skip {f}: {why}");
                    skipped += 1;
                    return Ok(());
                }
                Ran::Done(o) => o,
            };
            println!("{} {f} ({} passed, {} failed)", if o.failed == 0 { "ok  " } else { "FAIL" }, o.passed, o.failed);
            for l in &o.lines {
                if l.contains("FAIL") || update || opt.contains_key("verbose") {
                    println!("{l}");
                }
            }
            pass += o.passed;
            fail += o.failed;
            Ok(())
        })?;
        println!("scenarios: {} files, {pass} expectations passed, {fail} failed, {skipped} skipped", files.len());
        if pass + fail == 0 && skipped == 0 {
            return Err("no scenarios ran".into()); // an empty run must not pass
        }
        return if fail == 0 { Ok(()) } else { Err("scenario failures".into()) };
    }
    if opt.contains_key("help") || !opt.contains_key("app") {
        return Err(USAGE.into());
    }
    let app = read(&opt["app"])?;
    let mut font = opt.get("font").map(|p| read(p)).transpose()?.unwrap_or_default();
    if font.len() == 0x1FFE00 && !opt.contains_key("font-raw") {
        font = crate::chip::font_rom::FontRom::from_nicsure_dump(&font);
    }
    let eeprom = opt.get("eeprom").map(|p| read(p)).transpose()?.unwrap_or_else(|| vec![0xFF; 8192]);
    let cfg = match opt.get("board") {
        Some(n) => crate::boards::by_name(n).ok_or(format!("unknown board {n}; known: td-h3, td-h8b, td-h8a (tid-700)"))?,
        None => &crate::boards::TD_H3,
    };
    let mut board = Board::with_config(&app, font, eeprom, cfg);
    if let Some(p) = opt.get("boot") {
        let mut img = read(p)?;
        if opt.contains_key("boot-fix") {
            img.insert(0, 0x02);
        }
        board.boot_image = Some(img);
    }
    if let Some(v) = opt.get("boot-map") {
        board.boot_map = match v.as_str() { "linear" => BootMap::Linear, "remap" => BootMap::Remap, _ => return Err("boot-map: remap|linear".into()) };
    }
    if let Some(v) = opt.get("boot-base") {
        board.boot_base = parse_num(v)? as u16;
    }
    if board.boot_map == BootMap::Linear {
        if let Some(img) = board.boot_image.clone() {
            let base = board.boot_base as usize;
            let n = img.len().min(0x10000 - base);
            board.cpu_code[base..base + n].copy_from_slice(&img[..n]);
        }
    }
    if let Some(v) = opt.get("tsys-per-cycle") {
        board.tsys_per_cycle = v.parse().ok().filter(|x: &f64| *x > 0.0).ok_or("--tsys-per-cycle: a positive number")?;
    }
    if let Some(v) = opt.get("adc") {
        for kv in v.split(',') {
            let (c, r) = kv.split_once('=').ok_or("adc: CH=RAW")?;
            board.adc_values.insert(parse_num(c)? as u8, parse_num(r)? as u16);
        }
    }
    if let Some(v) = opt.get("uart1-in") {
        let hex: String = v.chars().filter(|c| c.is_ascii_hexdigit()).collect();
        for i in (0..hex.len()).step_by(2) {
            board.uart1.rx.push_back(u8::from_str_radix(&hex[i..i + 2], 16).map_err(|e| e.to_string())?);
        }
    }
    if let Some(v) = opt.get("uart1-wait") {
        board.uart1.rx_wait_for = Some(parse_num(v)? as u8);
    }
    if let Some(p) = opt.get("uart1-in-file") {
        board.uart1.rx.extend(read(p)?);
    }
    for (k, v) in args.windows(2).map(|w| (w[0].as_str(), w[1].as_str())) {
        if k == "--signal" {
            board.bk.signals.push(crate::chip::bk4819::Signal::parse(v)?);
        }
        if k == "--dtmf" {
            let (t, d) = v.split_once(':').ok_or("--dtmf T:DIGITS")?;
            board.bk.add_dtmf(t.parse().map_err(|_| "--dtmf T:DIGITS")?, d)?;
        }
        if k == "--voice" {
            let (span, lv) = v.split_once(':').ok_or("--voice T0-T1:LEVEL")?;
            let (a, b) = span.split_once('-').ok_or("--voice T0-T1:LEVEL")?;
            let lv = parse_num(lv)? as u16;
            board.bk.voice.push((a.parse().map_err(|_| "--voice T0")?, b.parse().map_err(|_| "--voice T1")?, lv));
        }
        if k == "--ste" {
            let t: f64 = v.parse().map_err(|_| "--ste T")?;
            board.bk.ste.push((t, t + 0.25));
        }
        if k == "--battery-ramp" {
            board.battery.ramps.push(crate::battery::Ramp::parse(v)?);
        }
        if k == "--fm-station" {
            let st = crate::chip::rda5807::FmStation::parse(v)?;
            board.fm_bk.dev.stations.push((st.khz, st.rssi));
            board.i2c1.dev.stations.push(st);
        }
    }
    if let Some(v) = opt.get("noise-floor") {
        board.bk.noise_floor_dbm = v.parse().map_err(|_| "noise-floor: dBm")?;
    }
    if let Some(x) = key_high {
        board.set_key_high(x)?;
    }
    board.fm_sda_low = opt.contains_key("fm-sda-low");
    if let Some(v) = opt.get("sdio-rise-us") {
        board.rf_sdio_rise_s = v.parse().ok().filter(|x: &f64| *x >= 0.0).ok_or("--sdio-rise-us: microseconds, 0 or more")? / 1e6;
    }
    if let Some(v) = opt.get("settle-us") {
        board.bk.settle = crate::chip::bk4819::Settle::Step(v.parse::<f64>().map_err(|_| "settle-us: µs")? / 1e6);
    }
    if let Some(v) = opt.get("jitter") {
        board.bk.jitter_db = v.parse().map_err(|_| "jitter: dB")?;
    }
    board.bk.log_rssi = opt.contains_key("log-rssi");
    board.bk.skirt = opt.contains_key("skirt");
    board.wdt_reset_enabled = !opt.contains_key("no-wdt-reset");
    board.bk.trace = opt.contains_key("trace-bk");
    board.at.trace = opt.contains_key("trace-bk");
    board.i2c1.dev.trace = opt.contains_key("trace-rda");
    if let Some(v) = opt.get("tx-sag-model") {
        board.battery.sag = Some(crate::battery::SagModel::parse(v)?);
    }
    if let Some(v) = opt.get("tx-sag") {
        board.battery.tx_sag = parse_num(v)? as u16;
    }
    board.audio.trace = opt.contains_key("trace-audio");
    board.fm_bk.dev.trace = opt.contains_key("trace-i2c");
    board.fm_bk.log = opt.contains_key("trace-i2c");
    board.eeprom.dev.trace = opt.contains_key("trace-eeprom");
    if let Some(v) = opt.get("eeprom-nack") {
        for w in v.split(',') {
            let bad = || format!("--eeprom-nack ADDR:T0-T1[,...]: {w}");
            let (a, t) = w.split_once(':').ok_or_else(bad)?;
            let (t0, t1) = t.split_once('-').ok_or_else(bad)?;
            let num = |s: &str| s.parse::<f64>().map_err(|_| bad());
            board.eeprom.dev.read_faults.push((u16::from_str_radix(a, 16).map_err(|_| bad())?, num(t0)?, num(t1)?));
        }
    }
    if let Some(v) = opt.get("eeprom-twr-ms") {
        board.eeprom.dev.t_wr = parse_num(v)? as f64 / 1000.0;
    }
    board.eeprom.log = opt.contains_key("trace-i2c");
    board.i2c1.log = opt.contains_key("trace-i2c");
    board.i2c2.log = opt.contains_key("trace-i2c");
    board.lcd.log_cmds = opt.contains_key("trace-lcd");
    board.trace_io = opt.contains_key("trace-io");
    if let Some(v) = opt.get("movx-ri-page") {
        board.movx_ri = crate::board::RiPage::parse(v).ok_or("--movx-ri-page: 0, dph or p2")?;
    }
    board.trace_u4 = opt.contains_key("trace-u4");

    // Key script.
    let mut events: Vec<(f64, (usize, usize), bool)> = Vec::new();
    if let Some(s) = opt.get("keys") {
        for ev in s.split_whitespace() {
            let (t, k) = ev.split_once(':').ok_or(format!("key event {ev}: want time:key+"))?;
            let t: f64 = t.parse().map_err(|_| format!("bad time in {ev}"))?;
            let (name, down) = if let Some(n) = k.strip_suffix('+') { (n, true) } else if let Some(n) = k.strip_suffix('-') { (n, false) } else { return Err(format!("{ev}: end with + or -")) };
            let pos = if name == "jack" { (usize::MAX, 0) } else { key(name).ok_or(format!("unknown key {name}"))? };
            events.push((t, pos, down));
        }
        events.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    }
    let shots = opt.get("shots").map(|s| {
        let (d, iv) = s.rsplit_once(':').unwrap_or((s.as_str(), "0.5"));
        (d.to_string(), iv.parse::<f64>().unwrap_or(0.5))
    });
    if let Some((d, _)) = &shots {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }

    let mut seconds: f64 = opt.get("seconds").map(|s| s.parse().unwrap_or(3.0)).unwrap_or(3.0);
    if seconds <= 0.0 {
        seconds = f64::MAX; // run until killed
    }
    let mut host = opt.get("flash").map(|p| read(p).map(|img| crate::host::FlashHost::new(&img))).transpose()?;
    let mut bridges = Vec::new();
    for (k, name) in [("uart1-tcp", "uart1"), ("uart0-tcp", "uart0")] {
        if let Some(a) = opt.get(k) {
            bridges.push((name == "uart1", crate::serial::TcpBridge::bind(a, name).map_err(|e| format!("{a}: {e}"))?));
        }
    }
    let tui = opt.contains_key("tui");
    let graphics: crate::tui::GraphicsMode = opt.get("tui-graphics").map(|v| v.parse()).transpose()?.unwrap_or(crate::tui::GraphicsMode::Auto);
    if tui && !opt.contains_key("seconds") {
        seconds = f64::MAX;
    }
    let realtime = opt.contains_key("realtime") || !bridges.is_empty() || tui;
    let mut oracle = opt.get("remote-oracle").map(|v| crate::oracle::Oracle::new(v.parse().unwrap_or(4.0)));
    let wall0 = std::time::Instant::now();
    let diagnostic = opt.get("diagnostic-out").map(|path| {
        let mut inputs = opt.clone();
        inputs.remove("diagnostic-out");
        crate::capture::Capture::open(path, serde_json::json!({"options":inputs,"arguments":args})).map_err(|e| e.to_string())
    }).transpose()?;
    board.bk.diagnostic = diagnostic.clone();
    board.i2c1.dev.diagnostic = diagnostic.clone();
    let mut m = Machine::new(board);
    let mut err = None;
    if tui {
        // Interactive: the shared ui::Session drives time; bridges, the flash host, the oracle and
        // --keys events run as per-ms hooks.
        let mut s = crate::ui::Session::new(m);
        s.max_secs = seconds;
        if let Some(a) = opt.get("app") {
            s.firmware = std::path::Path::new(a).file_name().map_or(a.clone(), |n| n.to_string_lossy().into_owned());
        }
        let mut bridges = std::mem::take(&mut bridges);
        let mut ev_i = 0;
        let events = std::mem::take(&mut events);
        let mut host = host.take();
        let mut oracle = oracle.take();
        s.add_hook(move |mm: &mut Machine| {
            let t = mm.board.secs();
            while ev_i < events.len() && events[ev_i].0 <= t {
                let (_, pos, down) = events[ev_i];
                if pos.0 == usize::MAX {
                    mm.board.ptt = down;
                } else if down {
                    mm.board.keys.insert(pos);
                } else {
                    mm.board.keys.remove(&pos);
                }
                mm.board.update_pins();
                ev_i += 1;
            }
            if let Some(h) = host.as_mut() {
                h.poll(&mut mm.board);
            }
            if let Some(o) = oracle.as_mut() {
                o.poll(&mut mm.board);
            }
            for (u1, br) in bridges.iter_mut() {
                br.poll(if *u1 { &mut mm.board.uart1 } else { &mut mm.board.uart0 });
            }
        });
        crate::tui::run(&mut s, graphics).map_err(|e| e.to_string())?;
        err = s.status().fault;
        m = s.m;
        seconds = 0.0; // skip the batch loop below
    }
    let mut timing = match opt.get("timing") {
        Some(v) => Some(crate::timing::Timing::new(parse_num(v)? as u16)),
        None => None,
    };
    let profile = opt.contains_key("profile") || opt.contains_key("profile-out") || timing.is_some();
    let full = opt.contains_key("full-canvas");
    let mut hist: BTreeMap<u16, u64> = BTreeMap::new();
    let mut next_shot = shots.as_ref().map(|s| s.1).unwrap_or(f64::MAX);
    let mut shot_n = 0;
    let mut ev_i = 0;
    let watch: Vec<u16> = match opt.get("watch-pc") {
        Some(v) => v.split(',').map(|x| parse_num(x).map(|n| n as u16)).collect::<Result<_, _>>()?,
        None => Vec::new(),
    };
    let mut watch_hits = 0;
    let calls: Vec<u16> = match opt.get("trace-calls") {
        Some(v) => v.split(',').map(|x| parse_num(x).map(|n| n as u16)).collect::<Result<_, _>>()?,
        None => Vec::new(),
    };
    let call_log = opt.contains_key("call-log");
    let mut call_hist: BTreeMap<(u16, u16), u32> = BTreeMap::new();
    let watch: Vec<u16> = if calls.is_empty() { watch } else { let mut w = watch; w.push(0xFFFF); w };
    let slice = 0.001;
    let mut t = 0.0;
    let mut lcd_pixels = 0;
    while t < seconds {
        while ev_i < events.len() && events[ev_i].0 <= t {
            let (_, pos, down) = events[ev_i];
            if pos.0 == usize::MAX {
                m.board.ptt = down;
            } else if down {
                m.board.keys.insert(pos);
            } else {
                m.board.keys.remove(&pos);
            }
            if let Some(trace) = &diagnostic {
                trace.event(m.board.tsys, "key", || serde_json::json!({"matrix":pos,"down":down}));
            }
            m.board.update_pins();
            ev_i += 1;
        }
        t += slice;
        if let Some(h) = host.as_mut() {
            h.poll(&mut m.board);
        }
        if let Some(o) = oracle.as_mut() {
            o.poll(&mut m.board);
        }
        for (u1, br) in bridges.iter_mut() {
            br.poll(if *u1 { &mut m.board.uart1 } else { &mut m.board.uart0 });
        }
        if realtime {
            let ahead = t - wall0.elapsed().as_secs_f64();
            if ahead > 0.002 {
                std::thread::sleep(std::time::Duration::from_secs_f64(ahead));
            }
        }
        if !watch.is_empty() {
            let end = (t * crate::board::FSYS as f64) as u64;
            while m.board.tsys < end {
                if calls.contains(&m.cpu.pc) {
                    // Return address on the stack: PCH at SP, PCL at SP-1. Caller = ret - 3 (LCALL).
                    let c = &m.cpu;
                    let ret = (c.iram[c.sp as usize] as u16) << 8 | c.iram[c.sp.wrapping_sub(1) as usize] as u16;
                    *call_hist.entry((m.cpu.pc, ret.wrapping_sub(3))).or_insert(0u32) += 1;
                    if call_log {
                        println!("[call] t={:.4}s {:#06X} from {:#06X} r7={:02X} r5={:02X}", m.board.secs(), c.pc, ret.wrapping_sub(3), c.iram[(c.psw & 0x18) as usize + 7], c.iram[(c.psw & 0x18) as usize + 5]);
                    }
                }
                if watch.contains(&m.cpu.pc) && watch_hits < 200 {
                    watch_hits += 1;
                    let c = &m.cpu;
                    let bank = (c.psw & 0x18) as usize;
                    println!("[watch] t={:.4}s pc={:#06X} a={:02X} b={:02X} psw={:02X} sp={:02X} dptr={:04X} r={:02X?} iram[00..80]={:02X?}",
                        m.board.secs(), c.pc, c.acc, c.b, c.psw, c.sp, c.dptr(), &c.iram[bank..bank + 8], &c.iram[0x00..0x80]);
                }
                m.step();
                if let Some(f) = m.cpu.fault.take() {
                    err = Some(f);
                    break;
                }
            }
        } else if profile {
            let end = (t * crate::board::FSYS as f64) as u64;
            while m.board.tsys < end {
                let (pc, t0, d0) = (m.cpu.pc, m.board.tsys, m.cpu.isr_depth());
                m.step();
                *hist.entry(pc).or_default() += m.board.tsys - t0; // system clocks, not instructions
                if let Some(tm) = timing.as_mut() {
                    tm.step(pc, t0, m.board.tsys, m.cpu.pc, m.board.sfr[0x28], d0, m.cpu.isr_depth());
                }
                if let Some(f) = m.cpu.fault.take() {
                    err = Some(f);
                    break;
                }
            }
        } else if let Err(e) = m.run_until(t) {
            err = Some(e);
        }
        if let Some(trace) = &diagnostic {
            if lcd_pixels != m.board.lcd.pixels {
                lcd_pixels = m.board.lcd.pixels;
                trace.event(m.board.tsys, "lcd_checkpoint", || serde_json::json!({"pixels_written":lcd_pixels}));
            }
        }
        if err.is_some() {
            break;
        }
        if t >= next_shot {
            let (d, iv) = shots.as_ref().unwrap();
            screenshot(&m, &format!("{d}/{shot_n:04}_{t:.2}s.png"), full)?;
            shot_n += 1;
            next_shot += iv;
        }
    }

    if let Some(trace) = &diagnostic {
        trace.finish(m.board.tsys, err.is_none()).map_err(|e| e.to_string())?;
    }

    // Report.
    m.board.audio.finish();
    let b = &m.board;
    println!("== tidemu report ==");
    println!("board {} (RF {:?})", b.cfg.name, b.cfg.rf);
    println!("simulated {:.3} s, {} instructions, pc={:#06X}, sp={:#04X}", b.secs(), m.cpu.instructions, m.cpu.pc, m.cpu.sp);
    if let Some(e) = &err {
        println!("FAULT: {e}");
    }
    println!("resets: {:?}", m.resets);
    println!("LCD: madctl={:#04X} colmod={:#04X} sleeping={} on={} inverted={} pixels={} ramwr={} bounds={:?}",
        b.lcd.madctl, b.lcd.colmod, b.lcd.sleeping, b.lcd.display_on, b.lcd.inverted, b.lcd.pixels, b.lcd.frames, b.lcd.bounds);
    { let nz = b.lcd.canvas.iter().filter(|&&c| c != 0).count(); let mut hist = BTreeMap::new(); for &c in &b.lcd.canvas { *hist.entry(c).or_insert(0u32) += 1; } let mut hv: Vec<_> = hist.into_iter().collect(); hv.sort_by_key(|b| std::cmp::Reverse(b.1)); println!("canvas: {nz} non-black px; top colours {:04X?}", &hv[..hv.len().min(6)]); }
    println!("font ROM: {} reads, last addr {:#08X}", b.font.reads, b.font.last_addr);
    println!("EEPROM: {} bytes written in {} write cycles (tWR {:.1} ms), {} address NACKs while busy", b.eeprom.dev.writes.len(), b.eeprom.dev.write_cycles, b.eeprom.dev.t_wr * 1e3, b.eeprom.dev.busy_naks);
    let t: Vec<String> = b.eeprom.timing.stats.iter().map(|(n, v, k)| format!("{n} {:.2} µs{}", v * 1e6, if *k > 0 { format!(" ({k} below minimum)") } else { String::new() })).collect();
    println!("EEPROM I²C shortest: {}", t.join(", "));
    if b.bk.t_nxt_min.is_finite() {
        println!("BK4819 read tNXT shortest: {:.2} µs (minimum 1 µs)", b.bk.t_nxt_min * 1e6);
    }
    let reads: Vec<String> = (0..128).filter(|&r| b.bk.reads[r] > 0).map(|r| format!("{r:02X}x{}", b.bk.reads[r])).collect();
    println!("BK4819: tuned {:.5} MHz, REG30={:04X} (rx {} tx {}), reads [{}], events {:?}", b.bk.tuned_hz() as f64 / 1e6, b.bk.regs[0x30], b.bk.rx_on(), b.bk.tx_on(), reads.join(" "), b.bk.events);
    println!("BK4819: {} writes; i2c1 seen {:?}; i2c2 seen {:?}", b.bk.writes, b.i2c1.dev.seen, b.i2c2.dev.seen);
    if b.cfg.rf == crate::boards::Rf::At1846s {
        let reads: Vec<String> = (0..128).filter(|&r| b.at.reads[r] > 0).map(|r| format!("{r:02X}x{}", b.at.reads[r])).collect();
        println!("AT1846S: tuned {:.5} MHz, REG30={:04X} (rx {} tx {}), {} writes, reads [{}], events {:?}", b.at.tuned_hz() as f64 / 1e6, b.at.regs[0][0x30], b.at.rx_on(), b.at.tx_on(), b.at.writes, reads.join(" "), b.at.events);
    }
    if b.cfg.fm == crate::boards::Fm::Bk1080 {
        println!("{}", b.fm_bk.dev.describe());
    }
    let up: Vec<String> = b.unmapped_pins().iter().map(|((p, n), k)| format!("P{p}.{n} {k}")).collect();
    println!("pins used but not in board {}: [{}]", b.cfg.name, up.join(", "));
    if !b.i2c1.dev.log.is_empty() {
        let r = &b.i2c1.dev;
        println!("RDA5807: {} register writes, tuned {:.3} MHz, enabled {} audible {}, heard {:?}", r.log.len(), r.tuned_khz() as f64 / 1000.0, r.enabled(), r.audible(), r.heard());
        for l in r.describe().iter().take(40) {
            println!("  rda {l}");
        }
    }
    {
        let a = &b.audio;
        println!("audio: speaker audible at end {} (sources {:?}); {} beeps, {} path changes", a.audible(b.secs()), a.sources(b.secs()), a.beeps.len(), a.log.len());
        for bp in a.beeps.iter().take(20) {
            println!("  beep t={:.4} {:.1} ms {:.0} Hz ({} edges)", bp.t, bp.secs * 1e3, bp.hz, bp.edges);
        }
    }
    println!("UART1 text: {:?}", String::from_utf8_lossy(&b.uart1.tx));
    let pin = |p: usize, n: u8| (b.tris[p] >> n & 1 == 1, b.latch[p] >> n & 1);
    println!("safety: BK4819 writes {}, EEPROM writes {}, PWM1 (APC) duty {}, P4.4 VHF-RX {:?} P4.5 VHF-TX {:?} P4.7 UHF-TX {:?} P5.5 UHF-RX {:?} P4.3 amp {:?} (output?, latch)",
        b.bk.writes, b.eeprom.dev.writes.len(), b.xs(0xF142) as u16 | (b.xs(0xF143) as u16) << 8,
        pin(4, 4), pin(4, 5), pin(4, 7), pin(5, 5), pin(4, 3));
    if b.cfg.name != "td-h3" {
        let w: Vec<String> = b.cfg.watched.iter().map(|&(p, n, name)| format!("{name} P{p}.{n} {:?}", pin(p, n))).collect();
        println!("safety ({}; the line above names TD-H3 pins): {} (output?, latch)", b.cfg.name, w.join(", "));
    }
    println!("ports latch {:02X?} tris {:02X?}; WDT enabled {}; CKCON {:02X}", b.latch, b.tris, b.sfr[0x17] & 2 != 0, b.sfr[0x0E]);
    println!("UART1 rx queue left: {} bytes", b.uart1.rx.len());
    println!("UART1 tx {} bytes: {:02X?}", b.uart1.tx.len(), &b.uart1.tx[..b.uart1.tx.len().min(64)]);
    println!("UART0 tx {} bytes: {:02X?}", b.uart0.tx.len(), &b.uart0.tx[..b.uart0.tx.len().min(64)]);
    println!("backlight {}% ({:?})", b.backlight_pct(), b.cfg.backlight);
    println!("PWM0 duty (H3 backlight) {} / period {}", b.xs(0xF140) as u16 | (b.xs(0xF141) as u16) << 8, b.xs(0xF130) as u16 | (b.xs(0xF131) as u16) << 8);
    println!("unknown SFRs (reads, writes): {:02X?}", b.unknown_sfr);
    println!("unknown XSFRs (reads, writes, last): {:04X?}", b.unknown_xsfr);
    println!("MOVX @Ri: {} accesses, {} with DPH or P2 not 0 (page: {})", b.movx_ri_count, b.movx_ri_differ, b.movx_ri.label());
    println!("XDATA outside XRAM/XSFR: {:04X?}", b.xram_oob);
    if let Some(o) = &oracle {
        let mut kinds = BTreeMap::new();
        for r in &o.records {
            let k = format!("{:?}", r).split([' ', '(']).next().unwrap_or("").to_string();
            *kinds.entry(k).or_insert(0u32) += 1;
        }
        println!("remote oracle: records {:?}", kinds);
        println!("remote oracle: {} fills checked; >=90% px match: {} (colour hi-lo), {} (lo-hi); px {}/{} hi-lo, {}/{} lo-hi",
            o.fills, o.fills_ok[0], o.fills_ok[1], o.fill_px[0], o.fill_px[2], o.fill_px[1], o.fill_px[2]);
        for mm in &o.mismatches { println!("  mismatch: {mm}"); }
        for r in o.records.iter().filter(|r| matches!(r, crate::oracle::Record::Text { .. })).take(12) { println!("  {r:?}"); }
    }
    if !call_hist.is_empty() {
        for ((f, c), n) in &call_hist {
            println!("calls: {f:#06X} from {c:#06X} x{n}");
        }
    }
    if let Some(h) = &host {
        println!("flash host: {} of {} blocks acked; {:?}", h.acks, h.blocks(), h.log);
    }
    if b.trace_u4 {
        for (t, lo, hi, bits) in crate::voice_chip::decode_u4(&b.u4_edges) {
            let msb = bits.iter().take(8).fold(0u8, |a, &x| a << 1 | x as u8);
            let lsb = bits.iter().take(8).enumerate().fold(0u8, |a, (i, &x)| a | (x as u8) << i);
            let bs: String = bits.iter().map(|&x| if x { '1' } else { '0' }).collect();
            println!("u4 {t:9.4}s start low {lo:.1} ms, high {hi:.1} ms, {} bits {bs}  msb-first {msb:#04X}  lsb-first {lsb:#04X}", bits.len());
        }
        println!("u4: {} P4.2 edges", b.u4_edges.len());
        if opt.contains_key("verbose") {
            for (t, c, d) in &b.u4_edges {
                println!("u4edge {t:10.5}s clk={} dat={}", *c as u8, *d as u8);
            }
        }
    }
    if opt.contains_key("log-pins") {
        for (t, n, v) in &b.pin_events {
            println!("pin {t:9.4}s {n:11} {}", if *v { "1" } else { "0" });
        }
    }
    if opt.contains_key("log-drives") {
        for (t, name, drive) in &b.drive_events {
            println!("drive {t:14.9}s {name:11} {}", drive_label(*drive));
        }
    }
    println!("notes: {:#?}", b.notes);
    if let Some(tm) = &timing {
        print!("{}", tm.report(crate::board::FSYS));
    }
    if let Some(p) = opt.get("profile-out") {
        // every sampled PC and its system clocks, "PPPP N" per line
        let txt: String = hist.iter().map(|(pc, n)| format!("{pc:04X} {n}\n")).collect();
        std::fs::write(p, txt).map_err(|e| format!("{p}: {e}"))?;
    }
    let assumed = b.assumptions_relied();
    if !assumed.is_empty() {
        println!("model assumptions relied on (docs/accuracy.md):");
        for (k, t, n) in assumed {
            let why = crate::assumptions::assumption(k).map_or(String::new(), |a| format!("[{}] {} {}", a.evidence.label(), a.basis, a.open));
            let when = if t.is_nan() { String::new() } else { format!(" first at {t:.3}s") };
            println!("  {k} ×{n}{when}: {why}");
        }
    }
    if profile {
        let mut v: Vec<_> = hist.into_iter().collect();
        v.sort_by_key(|b| std::cmp::Reverse(b.1));
        println!("hot PCs: {:04X?}", &v[..v.len().min(20)]);
    }
    if let Some(p) = opt.get("png") {
        screenshot(&m, p, full)?;
        println!("wrote {p}");
    }
    if let Some(p) = opt.get("eeprom-out") {
        std::fs::write(p, &m.board.eeprom.dev.mem).map_err(|e| e.to_string())?;
        println!("wrote {p}");
    }
    if err.is_some() {
        return Err("stopped on a CPU fault".into());
    }
    Ok(())
}
