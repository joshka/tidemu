// SPDX-License-Identifier: MIT OR Apache-2.0
//! Trace and note lines (`[note]`, `[rssi]`, ...). They go to stderr, unless this OS thread is inside
//! [`capture`]: scenarios run in parallel, and each one's lines must stay with its result.

use std::cell::RefCell;
use std::fmt::Write;

thread_local! {
    static CAPTURED: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Run `f` with this thread's diag lines collected instead of printed.
pub fn capture<T>(f: impl FnOnce() -> T) -> (T, String) {
    CAPTURED.set(Some(String::new()));
    let out = f();
    (out, CAPTURED.take().unwrap_or_default())
}

pub fn emit(line: std::fmt::Arguments) {
    CAPTURED.with_borrow_mut(|c| match c {
        Some(text) => writeln!(text, "{line}").expect("writing to a String can't fail"),
        None => eprintln!("{line}"),
    })
}

/// `eprintln!` for the emulator core.
#[macro_export]
macro_rules! diag {
    ($($arg:tt)*) => { $crate::diag::emit(format_args!($($arg)*)) };
}

#[cfg(test)]
mod tests {
    #[test]
    fn capture_keeps_threads_apart() {
        let run = |name: &'static str| move || super::capture(|| for i in 0..100 { diag!("{name} {i}") }).1;
        let (a, b) = (std::thread::spawn(run("a")), std::thread::spawn(run("b")));
        for (t, name) in [(a, "a"), (b, "b")] {
            let text = t.join().unwrap();
            assert_eq!(text.lines().count(), 100);
            assert!(text.lines().all(|l| l.starts_with(name)));
        }
    }
}
