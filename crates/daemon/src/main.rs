//! `hdg-bluetoothd` : démon Bluetooth, compatible avec l'API D-Bus de BlueZ.

mod a2dp;
mod adapter;
mod agent;
mod avrcp;
mod battery;
mod bus;
mod daemon;
mod device;
mod discovery;
mod gatt;
mod hid;
mod import;
mod introspect;
mod listen;
mod media;
mod mgmt;
mod pairing;
mod policy;
mod profiles;
mod sdp;
mod services;
mod store;
mod sys;
mod tasks;

use daemon::Options;
use std::{env, path::PathBuf, process::ExitCode};
use tokio::task::LocalSet;
use tracing_subscriber::EnvFilter;

const HELP: &str = "\
Démon Bluetooth, compatible avec l'API D-Bus de BlueZ. Lancé par systemd : hdg-bluetooth.service.

Utilisation : hdg-bluetoothd [OPTIONS]

Options :
  --state-dir DOSSIER   Appareils et réglages [défaut : /var/lib/hdg-bluetooth]
  --import-dir DOSSIER  Appairages BlueZ à reprendre au premier démarrage [défaut : /var/lib/bluetooth]
  --no-import           Ne rien reprendre de BlueZ
  --no-auto-power       Laisser les adaptateurs éteints au démarrage
  --no-reconnect        Ne pas rappeler les appareils perdus
  --no-recover          Ne pas réinitialiser un contrôleur figé
  -h, --help            Afficher cette aide
  -V, --version         Afficher la version

Journal : RUST_LOG=debug hdg-bluetoothd";

fn parse(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut options = Options {
        state_dir: env::var_os("STATE_DIRECTORY").map_or_else(|| "/var/lib/hdg-bluetooth".into(), PathBuf::from),
        import_dir: Some("/var/lib/bluetooth".into()),
        auto_power: true,
        reconnect: true,
        recover: true,
    };
    while let Some(arg) = args.next() {
        let mut folder = || args.next().map(PathBuf::from).ok_or_else(|| format!("{arg} attend un dossier"));
        match arg.as_str() {
            "--state-dir" => options.state_dir = folder()?,
            "--import-dir" => options.import_dir = Some(folder()?),
            "--no-import" => options.import_dir = None,
            "--no-auto-power" => options.auto_power = false,
            "--no-reconnect" => options.reconnect = false,
            "--no-recover" => options.recover = false,
            _ => return Err(format!("option inconnue : {arg}")),
        }
    }
    Ok(options)
}

fn main() -> ExitCode {
    match env::args().nth(1).as_deref() {
        Some("-h" | "--help") => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Some("-V" | "--version") => {
            println!("hdg-bluetoothd {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    let options = match parse(env::args().skip(1)) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    // journald horodate déjà chaque ligne.
    tracing_subscriber::fmt().with_env_filter(filter).with_target(false).with_ansi(false).without_time().init();

    // Le démon passe son temps à attendre : un seul thread suffit et rend les accès concurrents impossibles.
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("moteur asynchrone");
    match LocalSet::new().block_on(&runtime, daemon::run(options)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(args: &[&str]) -> Result<Options, String> {
        parse(args.iter().map(ToString::to_string))
    }

    #[test]
    fn command_line() {
        let parsed = options(&["--state-dir", "/tmp/x", "--no-import", "--no-recover"]).unwrap();
        assert_eq!(parsed.state_dir, PathBuf::from("/tmp/x"));
        assert!(parsed.import_dir.is_none() && !parsed.recover && parsed.reconnect);
        assert!(options(&["--state-dir"]).is_err());
        assert!(options(&["--nope"]).is_err());
    }
}
