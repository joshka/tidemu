// SPDX-License-Identifier: MIT OR Apache-2.0
//! A small worker pool that reports results in input order.

use std::collections::BTreeMap;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc;

/// Run `work` on every item, `jobs` at a time, and call `report` with each result in item order as
/// soon as it and all before it are done. Each item's diag lines are printed just before its report.
/// The first error from `report` stops the run, as in a plain loop: later items are never reported,
/// and those not yet started don't start. A panic in `work` continues here, at its item's turn.
pub fn run_ordered<I: Sync, T: Send, E>(
    items: &[I],
    jobs: usize,
    work: impl Fn(&I) -> T + Sync,
    mut report: impl FnMut(&I, T) -> Result<(), E>,
) -> Result<(), E> {
    if jobs <= 1 || items.len() <= 1 {
        return items.iter().try_for_each(|i| report(i, work(i)));
    }
    let (next, stop) = (AtomicUsize::new(0), AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    std::thread::scope(|s| {
        // Set on every way out, unwinding included, so the scope doesn't wait for the whole list.
        let _stop = StopOnDrop(&stop);
        for _ in 0..jobs.min(items.len()) {
            let (tx, next, stop, work) = (tx.clone(), &next, &stop, &work);
            s.spawn(move || {
                while !stop.load(Relaxed) {
                    let i = next.fetch_add(1, Relaxed);
                    let Some(item) = items.get(i) else { break };
                    let done = crate::diag::capture(|| catch_unwind(AssertUnwindSafe(|| work(item))));
                    if tx.send((i, done)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        let mut waiting = BTreeMap::new();
        for (i, item) in items.iter().enumerate() {
            let (result, lines) = loop {
                if let Some(done) = waiting.remove(&i) {
                    break done;
                }
                let (j, done) = rx.recv().expect("every started item sends a result");
                waiting.insert(j, done);
            };
            eprint!("{lines}");
            report(item, result.unwrap_or_else(|panic| resume_unwind(panic)))?;
        }
        Ok(())
    })
}

struct StopOnDrop<'a>(&'a AtomicBool);

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn reports_every_item_once_in_order() {
        let items: Vec<u64> = (0..40).collect();
        for jobs in [1, 4, 100] {
            let mut seen = Vec::new();
            let done: Result<(), ()> = run_ordered(&items, jobs, |i| {
                std::thread::sleep(Duration::from_millis((40 - i) % 7)); // finish out of order
                i * 2
            }, |i, r| {
                assert_eq!(r, i * 2);
                seen.push(*i);
                Ok(())
            });
            assert!(done.is_ok());
            assert_eq!(seen, items);
        }
    }

    #[test]
    fn the_first_error_in_item_order_ends_the_run() {
        let items: Vec<u32> = (0..100).collect();
        let started = AtomicUsize::new(0);
        let mut seen = Vec::new();
        let r = run_ordered(&items, 4, |i| {
            started.fetch_add(1, Relaxed);
            std::thread::sleep(Duration::from_millis(if *i == 3 { 20 } else { 2 }));
            if *i == 3 || *i == 5 { Err(*i) } else { Ok(()) }
        }, |i, r| {
            seen.push(*i);
            r
        });
        assert_eq!(r, Err(3));
        assert_eq!(seen, [0, 1, 2, 3]);
        assert!(started.load(Relaxed) < 100);
    }

    #[test]
    #[should_panic(expected = "item 2")]
    fn a_panic_reaches_the_caller() {
        let _ = run_ordered(&[0, 1, 2, 3], 2, |i| assert!(*i != 2, "item {i}"), |_, ()| Ok::<(), ()>(()));
    }
}
