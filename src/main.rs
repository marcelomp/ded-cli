//! `ded` (crate `ded-cli`) — fuzzy-find a running process and kill it.

mod app;
mod cli;
mod kill;
mod proc;
mod tui;
mod ui;

use clap::Parser;

fn main() -> std::process::ExitCode {
    let args = cli::Args::parse();
    match tui::run(&args) {
        Ok(farewell) => {
            // One-shot runs report here, after the alternate screen is gone.
            if let Some(line) = farewell {
                println!("{line}");
            }
            std::process::ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("ded: {err}");
            std::process::ExitCode::FAILURE
        }
    }
}
