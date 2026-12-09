//! `milkflint-dns`: the DNS filter's one binary.
//!
//! Argument parsing and wiring only. Every decision lives in a crate that
//! can be tested without a process; the `arrows` test keeps each of those
//! crates to its row of the table of blocks.
//!
//! Three commands so far. `build` turns list files into an index and
//! `explain` says what the filter does with a name; both work on any
//! computer. `front` answers the devices' lookups, on the router: it runs
//! on Linux alone. The builder's role under its limits arrives with its
//! phase.

#![forbid(unsafe_code)]

use std::io::Write;
use std::process::ExitCode;

mod args;
#[cfg(test)]
mod arrows;
#[cfg(target_os = "linux")]
mod front;
mod run;

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let mut errors = std::io::stderr().lock();
    let command = match args::parse(&arguments) {
        Ok(command) => command,
        Err(args::Usage(what)) => {
            // nothing more can be done if even this cannot be written
            drop(write!(errors, "milkflint-dns: {what}\n\n{}", args::USAGE));
            return ExitCode::from(2);
        }
    };
    match run::run(command, &mut std::io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            drop(writeln!(errors, "milkflint-dns: {failure}"));
            ExitCode::FAILURE
        }
    }
}
