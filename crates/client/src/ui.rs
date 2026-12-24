//! Lancement de l'interface graphique (Quickshell) et de l'agent.

use crate::ipc::Client;
use anyhow::{Context, bail};
use std::{
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

/// Dossier de l'interface : celui du paquet, ou `HDG_BLUETOOTH_UI` pendant le développement.
fn folder() -> anyhow::Result<PathBuf> {
    const INSTALLED: &str = "/usr/share/hdg-bluetooth/ui";
    let folder = std::env::var_os("HDG_BLUETOOTH_UI").map_or_else(|| INSTALLED.into(), PathBuf::from);
    if !folder.join("shell.qml").exists() {
        bail!("interface introuvable dans {}", folder.display());
    }
    Ok(folder)
}

/// Rejoint l'agent, en le lançant au besoin.
pub async fn agent() -> anyhow::Result<Client> {
    if let Ok(client) = Client::connect().await {
        return Ok(client);
    }
    let started = Command::new("systemctl")
        .args(["--user", "start", "hdg-bluetooth-agent.service"])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    if !started {
        // Session sans systemd, ou essai depuis les sources.
        detached(&std::env::current_exe()?, &["agent"])?;
    }
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if let Ok(client) = Client::connect().await {
            return Ok(client);
        }
    }
    bail!("l'agent ne démarre pas (journalctl --user -u hdg-bluetooth-agent)")
}

fn detached(program: &Path, args: &[&str]) -> anyhow::Result<()> {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .process_group(0)
        .spawn()
        .map(drop)
        .with_context(|| program.display().to_string())
}

pub fn launch_detached() -> anyhow::Result<()> {
    detached(&std::env::current_exe()?, &["ui"])
}

/// Montre la fenêtre, ou la bascule si `toggle`. Une seule instance vit à la fois.
pub async fn run(toggle: bool) -> anyhow::Result<()> {
    let folder = folder()?;
    let call = if toggle { "toggle" } else { "show" };
    let running = Command::new("quickshell")
        .arg("--path")
        .arg(&folder)
        .args(["ipc", "call", "window", call])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("quickshell est introuvable")?;
    if running.success() {
        return Ok(());
    }
    drop(agent().await?);
    let error = Command::new("quickshell").arg("--path").arg(&folder).arg("--no-duplicate").exec();
    Err(error).context("quickshell")
}
