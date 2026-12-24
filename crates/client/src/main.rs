//! `hdg-bluetooth` : ligne de commande, agent de session et lanceur de l'interface.

mod agent;
mod audio;
mod bluez;
mod cli;
mod doctor;
mod ipc;
mod state;
mod ui;

use clap::Parser;
use std::process::ExitCode;
use tokio::{runtime, task::LocalSet};

fn main() -> ExitCode {
    let cli = cli::Cli::parse();
    let runtime = runtime::Builder::new_current_thread().enable_all().build().expect("démarrage de Tokio");
    match LocalSet::new().block_on(&runtime, cli.run()) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("hdg-bluetooth : {error:#}");
            ExitCode::FAILURE
        }
    }
}
