//! Diagnostic : ce qui manque pour que le Bluetooth fonctionne, et comment y remédier.

use crate::{
    bluez::{self, Bluez, get},
    ipc::Client,
};
use hdg_bluetooth_proto::uuid;
use serde::Serialize;
use std::{fs, path::Path, process::Command};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Ok,
    Warning,
    Error,
}

#[derive(Debug, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub verdict: Verdict,
    pub detail: String,
    /// Remède proposé.
    pub fix: Option<&'static str>,
}

fn check(name: &'static str, verdict: Verdict, detail: impl Into<String>, fix: &'static str) -> Check {
    let fix = (verdict != Verdict::Ok && !fix.is_empty()).then_some(fix);
    Check { name, verdict, detail: detail.into(), fix }
}

pub async fn run() -> Vec<Check> {
    let mut checks = vec![controller(), radio()];
    let bluez = Bluez::open().await;
    checks.push(service(bluez.as_ref()));
    if let Ok(bluez) = &bluez {
        checks.push(adapter(bluez));
        checks.push(audio(bluez));
    }
    checks.extend(kernel());
    checks.push(competitor());
    checks.push(match Client::connect().await {
        Ok(_) => check("Agent de session", Verdict::Ok, "en marche", ""),
        Err(_) => check(
            "Agent de session",
            Verdict::Warning,
            "arrêté : ni questions d'appairage, ni fichiers reçus",
            "systemctl --user enable --now hdg-bluetooth-agent",
        ),
    });
    checks
}

fn controller() -> Check {
    let names: Vec<String> = fs::read_dir("/sys/class/bluetooth")
        .map(|dir| dir.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    let mut names: Vec<_> = names.into_iter().filter(|n| !n.contains(':')).collect();
    names.sort();
    if names.is_empty() {
        let fix = "vérifier le BIOS, « sudo dmesg | grep -i blue » et le paquet linux-firmware";
        return check("Contrôleur", Verdict::Error, "aucun contrôleur vu par le noyau", fix);
    }
    check("Contrôleur", Verdict::Ok, names.join(", "), "")
}

/// Interrupteurs radio tenus par le noyau.
fn radio() -> Check {
    let read = |path: &Path, name: &str| fs::read_to_string(path.join(name)).unwrap_or_default().trim().to_owned();
    let switches: Vec<_> = fs::read_dir("/sys/class/rfkill")
        .map(|dir| dir.flatten().map(|e| e.path()).filter(|p| read(p, "type") == "bluetooth").collect())
        .unwrap_or_default();
    if switches.iter().any(|p| read(p, "hard") == "1") {
        return check("Radio", Verdict::Error, "coupée par un interrupteur physique", "actionner l'interrupteur");
    }
    if switches.iter().any(|p| read(p, "soft") == "1") {
        return check("Radio", Verdict::Warning, "coupée par logiciel", "hdg-bluetooth power on");
    }
    check("Radio", Verdict::Ok, "autorisée", "")
}

fn service(bluez: Result<&Bluez, &anyhow::Error>) -> Check {
    let fix = "sudo systemctl disable --now bluetooth && sudo systemctl enable --now hdg-bluetooth";
    match bluez {
        Err(error) => check("Service", Verdict::Error, format!("{error:#}"), fix),
        Ok(bluez) => match bluez.properties(bluez::ROOT, bluez::EXTENSION) {
            Some(p) => check("Service", Verdict::Ok, format!("hdg-bluetoothd {}", get::<String>(&p, "Version")), ""),
            None => check("Service", Verdict::Warning, "bluetoothd (BlueZ) tient la place de hdg-bluetoothd", fix),
        },
    }
}

fn adapter(bluez: &Bluez) -> Check {
    match bluez.adapter() {
        None => check("Adaptateur", Verdict::Error, "le service n'a pas de contrôleur", "hdg-bluetooth reset"),
        Some((_, p)) if !get::<bool>(&p, "Powered") => {
            check("Adaptateur", Verdict::Warning, "éteint", "hdg-bluetooth power on")
        }
        Some((_, p)) => {
            let text = format!("{} ({}), allumé", get::<String>(&p, "Alias"), get::<String>(&p, "Address"));
            check("Adaptateur", Verdict::Ok, text, "")
        }
    }
}

fn audio(bluez: &Bluez) -> Check {
    let source = uuid::AUDIO_SOURCE.to_string();
    let registered = bluez.adapter().is_some_and(|(_, p)| get::<Vec<String>>(&p, "UUIDs").contains(&source));
    if registered {
        return check("Audio", Verdict::Ok, "PipeWire est relié au Bluetooth", "");
    }
    let fix = "systemctl --user enable --now pipewire wireplumber";
    check("Audio", Verdict::Warning, "PipeWire n'a pas proposé ses codecs : pas de son Bluetooth", fix)
}

fn kernel() -> [Check; 2] {
    let device = |name, path, lost, fix| {
        if Path::new(path).exists() {
            check(name, Verdict::Ok, path, "")
        } else {
            check(name, Verdict::Warning, format!("{path} absent : {lost}"), fix)
        }
    };
    [
        device("Saisie LE", "/dev/uhid", "pas de clavier ni de souris LE", "sudo modprobe uhid"),
        device("Télécommande", "/dev/uinput", "les touches des casques sont ignorées", "sudo modprobe uinput"),
    ]
}

/// Un autre gestionnaire se battrait pour les mêmes appareils.
fn competitor() -> Check {
    let enabled = Command::new("systemctl")
        .args(["is-enabled", "--quiet", "bluetooth.service"])
        .status()
        .is_ok_and(|status| status.success());
    if enabled {
        let detail = "bluetooth.service (BlueZ) est activé et reprendra la main au démarrage";
        return check("Concurrence", Verdict::Warning, detail, "sudo systemctl disable bluetooth");
    }
    check("Concurrence", Verdict::Ok, "aucun autre gestionnaire activé", "")
}
