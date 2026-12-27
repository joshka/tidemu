// SPDX-License-Identifier: MIT OR Apache-2.0
//! Runs scenarios/*/*.scn when the firmware images are available (skips otherwise).

use tidemu::scenario::{Outcome, Scenario};
use std::path::{Path, PathBuf};

#[test]
fn regression_scenarios() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("scenarios");
    let mut files: Vec<_> = std::fs::read_dir(&root)
        .unwrap()
        .flatten()
        .filter(|d| d.path().is_dir())
        .flat_map(|d| std::fs::read_dir(d.path()).unwrap().flatten().map(|f| f.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "scn"))
        .collect();
    files.sort();
    let mut failed = Vec::new();
    let run = |f: &PathBuf| -> Result<Result<Outcome, String>, String> {
        let sc = Scenario::load(f)?;
        Ok(match &sc.skip {
            Some(why) => Err(format!("No such file: {why}")),
            None => sc.run(tidemu::board::key, false),
        })
    };
    let loaded = tidemu::pool::run_ordered(&files, 4, run, |f, ran| -> Result<(), String> {
        match ran? {
            Ok(o) if o.failed == 0 => {}
            Ok(o) => failed.push(format!("{}:\n{}", f.display(), o.lines.join("\n"))),
            Err(e) if e.contains("No such file") => eprintln!("skip {}: {e}", f.display()),
            Err(e) => failed.push(format!("{}: {e}", f.display())),
        }
        Ok(())
    });
    if let Err(e) = loaded {
        panic!("{e}");
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
