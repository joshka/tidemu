// SPDX-License-Identifier: MIT OR Apache-2.0
use std::process::ExitCode;

fn main() -> ExitCode {
    match tidemu::cli::run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
