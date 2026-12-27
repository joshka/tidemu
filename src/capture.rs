// SPDX-License-Identifier: MIT OR Apache-2.0
//! Bounded JSON Lines diagnostic capture.
use serde_json::{json, Value};
use std::{
    fs::File,
    io::{self, BufWriter, Write},
    path::Path,
    sync::{Arc, Mutex},
};

const EVENT_LIMIT: u64 = 250_000;

#[derive(Clone)]
pub struct Capture(Arc<Mutex<State>>);

struct State {
    output: BufWriter<File>,
    sequence: u64,
    error: Option<io::Error>,
}

impl State {
    fn write(&mut self, row: Value) {
        if self.error.is_none() {
            self.error = writeln!(self.output, "{row}").err();
        }
    }
}

impl Capture {
    pub fn open(path: impl AsRef<Path>, manifest: Value) -> io::Result<Self> {
        let mut state = State {
            output: BufWriter::new(File::create(path)?),
            sequence: 0,
            error: None,
        };
        state.write(
            json!({"kind":"manifest","version":1,"clock_hz":crate::cpu::FSYS,"run":manifest}),
        );
        Ok(Self(Arc::new(Mutex::new(state))))
    }

    pub fn event(&self, tick: u64, kind: &'static str, data: impl FnOnce() -> Value) {
        let mut state = self.0.lock().unwrap();
        let sequence = state.sequence;
        state.sequence += 1;
        if sequence < EVENT_LIMIT {
            state.write(json!({"kind":kind,"tick":tick,"sequence":sequence,"data":data()}));
        } else if sequence == EVENT_LIMIT {
            state.write(json!({"kind":"capture_limit","tick":tick,"sequence":sequence}));
        }
    }

    pub fn at_seconds(&self, seconds: f64, kind: &'static str, data: impl FnOnce() -> Value) {
        self.event(
            (seconds * crate::cpu::FSYS as f64).round() as u64,
            kind,
            data,
        );
    }

    pub fn finish(&self, tick: u64, complete: bool) -> io::Result<()> {
        let mut state = self.0.lock().unwrap();
        let dropped = state.sequence.saturating_sub(EVENT_LIMIT);
        state.write(json!({"kind":"end","tick":tick,"complete":complete,"dropped":dropped}));
        if let Some(error) = state.error.take() {
            return Err(error);
        }
        state.output.flush()
    }
}
