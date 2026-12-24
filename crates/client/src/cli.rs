//! Commandes.

use crate::{
    agent, audio,
    bluez::{self, Bluez, get},
    doctor::{self, Verdict},
    ipc::{Action, PromptKind, Reply},
    state::{self, Device},
    ui,
};
use anyhow::{Context, bail};
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use futures_util::{StreamExt, stream};
use serde::Serialize;
use std::{
    collections::HashSet,
    io::{IsTerminal, Write},
    path::PathBuf,
    process::ExitCode,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    time::{Instant, timeout_at},
};

#[derive(Parser)]
#[command(name = "hdg-bluetooth", version, about = "Gestionnaire Bluetooth")]
#[command(after_help = "Un appareil se désigne par son adresse, son nom, ou une partie de son nom.")]
pub struct Cli {
    /// Sortie JSON, pour les scripts
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Résumé : adaptateur et appareils connectés (par défaut)
    Status,
    /// Appareils connus
    List,
    /// Détails d'un appareil
    Show { device: String },
    /// Cherche les appareils des alentours
    Scan {
        /// Durée en secondes
        #[arg(short, long, default_value_t = 10)]
        seconds: u64,
    },
    /// Appaire un appareil, puis s'y connecte
    Pair { device: String },
    /// Connecte un appareil appairé
    Connect { device: String },
    /// Déconnecte un appareil
    Disconnect { device: String },
    /// Laisse l'appareil utiliser les services sans demander
    Trust { device: String },
    /// Demande une autorisation pour chaque service
    Untrust { device: String },
    /// Refuse tout de cet appareil
    Block { device: String },
    /// Lève le blocage
    Unblock { device: String },
    /// Renomme un appareil. Un nom vide rend le nom d'origine
    Rename { device: String, name: String },
    /// Oublie un appareil et ses clés
    Forget { device: String },
    /// Allume ou éteint le Bluetooth
    Power { state: Switch },
    /// Rend l'ordinateur visible des autres appareils
    Discoverable { state: Switch },
    /// Montre ou choisit le profil audio et le codec
    Audio { device: String, profile: Option<String> },
    /// Envoie des fichiers
    Send {
        device: String,
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
    /// Cherche ce qui empêche le Bluetooth de fonctionner
    Doctor,
    /// Réinitialise le contrôleur, quand il ne répond plus
    Reset,
    /// Ouvre l'interface graphique
    Ui {
        /// Ferme la fenêtre si elle est ouverte
        #[arg(long)]
        toggle: bool,
    },
    /// Agent de session, lancé par systemd
    #[command(hide = true)]
    Agent,
    /// Complétion pour un shell
    #[command(hide = true)]
    Completions { shell: clap_complete::Shell },
}

#[derive(Clone, Copy, ValueEnum)]
enum Switch {
    On,
    Off,
    Toggle,
}

impl Switch {
    fn apply(self, current: bool) -> bool {
        match self {
            Self::On => true,
            Self::Off => false,
            Self::Toggle => !current,
        }
    }
}

/// Styles de terminal, absents quand la sortie est redirigée.
struct Style(bool);

impl Style {
    fn new() -> Self {
        Self(std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none())
    }

    fn paint(&self, code: &str, text: &str) -> String {
        if self.0 { format!("\x1b[{code}m{text}\x1b[0m") } else { text.to_owned() }
    }

    fn dim(&self, text: &str) -> String {
        self.paint("2", text)
    }

    fn bold(&self, text: &str) -> String {
        self.paint("1", text)
    }

    fn good(&self, text: &str) -> String {
        self.paint("32", text)
    }
}

fn print_json(value: &impl Serialize) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

impl Cli {
    pub async fn run(self) -> anyhow::Result<ExitCode> {
        let json = self.json;
        match self.command.unwrap_or(Command::Status) {
            Command::Agent => agent::run().await?,
            Command::Ui { toggle } => ui::run(toggle).await?,
            Command::Doctor => return report(json).await,
            Command::Send { device, files } => send(&device, files).await?,
            Command::Completions { shell } => {
                clap_complete::generate(shell, &mut Self::command(), "hdg-bluetooth", &mut std::io::stdout());
            }
            command => with_service(command, json, &Bluez::open().await?).await?,
        }
        Ok(ExitCode::SUCCESS)
    }
}

async fn with_service(command: Command, json: bool, bluez: &Bluez) -> anyhow::Result<()> {
    let devices = state::devices(bluez);
    let find = |wanted: &str| state::find(&devices, wanted).cloned();
    let flag = |device: String, name: &'static str, on: bool| async move {
        let device = find(&device)?;
        bluez.set(&device.path, bluez::DEVICE, name, on).await
    };
    match command {
        Command::Status => status(bluez, &devices, json),
        Command::List if json => print_json(&devices),
        Command::List => {
            print_devices(&devices);
            Ok(())
        }
        Command::Show { device } => show(find(&device)?, json).await,
        Command::Scan { seconds } => scan(bluez, seconds, json).await,
        Command::Pair { device } => {
            let device = match find(&device) {
                Ok(device) => device,
                // Pas encore vu : le chercher évite à l'utilisateur deux commandes.
                Err(_) => search(bluez, &device).await?,
            };
            pair(bluez, &device).await
        }
        Command::Connect { device } => bluez.device(&find(&device)?.path, "Connect").await,
        Command::Disconnect { device } => bluez.device(&find(&device)?.path, "Disconnect").await,
        Command::Trust { device } => flag(device, "Trusted", true).await,
        Command::Untrust { device } => flag(device, "Trusted", false).await,
        Command::Block { device } => flag(device, "Blocked", true).await,
        Command::Unblock { device } => flag(device, "Blocked", false).await,
        Command::Rename { device, name } => bluez.set(&find(&device)?.path, bluez::DEVICE, "Alias", name.trim()).await,
        Command::Forget { device } => bluez.forget(&find(&device)?.path).await,
        Command::Power { state } => {
            let (_, adapter) = bluez.adapter().context("aucun adaptateur Bluetooth")?;
            bluez.set_powered(state.apply(get(&adapter, "Powered"))).await
        }
        Command::Discoverable { state } => {
            let (_, adapter) = bluez.adapter().context("aucun adaptateur Bluetooth")?;
            bluez.set_discoverable(state.apply(get(&adapter, "Discoverable"))).await
        }
        Command::Audio { device, profile } => audio(find(&device)?, profile, json).await,
        Command::Reset => bluez.reset().await,
        Command::Agent | Command::Ui { .. } | Command::Doctor | Command::Send { .. } | Command::Completions { .. } => {
            unreachable!("traitées sans le service")
        }
    }
}

fn status(bluez: &Bluez, devices: &[Device], json: bool) -> anyhow::Result<()> {
    let adapter = state::adapter(bluez);
    let connected: Vec<_> = devices.iter().filter(|d| d.connected).cloned().collect();
    if json {
        return print_json(&serde_json::json!({ "adapter": adapter, "connected": connected }));
    }
    let style = Style::new();
    let Some(adapter) = adapter else { bail!("aucun adaptateur Bluetooth (voir hdg-bluetooth doctor)") };
    let power = if adapter.powered { style.good("allumé") } else { style.dim("éteint") };
    let visible = if adapter.discoverable { ", visible" } else { "" };
    println!("{} {} : {power}{visible}", style.bold(&adapter.name), style.dim(&adapter.address));
    if connected.is_empty() {
        println!("{}", style.dim("Aucun appareil connecté"));
    }
    print_devices(&connected);
    Ok(())
}

fn print_devices(devices: &[Device]) {
    let style = Style::new();
    let width = devices.iter().map(|d| d.name.chars().count()).max().unwrap_or(0).min(40);
    for device in devices {
        let mark = match device {
            d if d.connected => style.good("●"),
            d if d.blocked => style.dim("✕"),
            d if d.paired => "○".to_owned(),
            _ => style.dim("·"),
        };
        let mut notes = vec![device.label.to_owned()];
        notes.extend(device.battery.map(|level| format!("batterie {level} %")));
        if !device.paired {
            notes.extend(device.rssi.map(|rssi| format!("{rssi} dBm")));
        }
        if device.blocked {
            notes.push("bloqué".to_owned());
        }
        let name = format!("{:width$}", device.name);
        println!("{mark} {name}  {}  {}", style.dim(&device.address), style.dim(&notes.join(", ")));
    }
}

async fn show(mut device: Device, json: bool) -> anyhow::Result<()> {
    if device.connected {
        device.audio = audio::read().await.unwrap_or_default().remove(&device.address);
    }
    if json {
        return print_json(&device);
    }
    let style = Style::new();
    let yes = |value| if value { "oui" } else { "non" };
    println!("{} {}", style.bold(&device.name), style.dim(&device.address));
    let mut rows = vec![
        ("Type", device.label.to_owned()),
        ("Connecté", yes(device.connected).to_owned()),
        ("Appairé", yes(device.paired).to_owned()),
        ("De confiance", yes(device.trusted).to_owned()),
        ("Bloqué", yes(device.blocked).to_owned()),
    ];
    rows.extend(device.battery.map(|level| ("Batterie", format!("{level} %"))));
    rows.extend(device.rssi.map(|rssi| ("Signal", format!("{rssi} dBm"))));
    if let Some(audio) = &device.audio {
        let active = audio.profiles.iter().find(|p| p.name == audio.active).map(|p| p.label.clone());
        rows.push(("Audio", active.unwrap_or_else(|| audio.active.clone())));
    }
    if !device.services.is_empty() {
        rows.push(("Services", device.services.join(", ")));
    }
    for (name, value) in rows {
        println!("  {} {value}", style.dim(&format!("{name:<13}")));
    }
    Ok(())
}

/// Suit les appareils découverts jusqu'à l'échéance, ou jusqu'à ce que `stop` en retienne un.
async fn discover(
    bluez: &Bluez,
    limit: Duration,
    mut found: impl FnMut(&Device) -> bool,
) -> anyhow::Result<Option<Device>> {
    let mut signals = stream::select_all(bluez.signals().await?);
    bluez.load().await?;
    bluez.scan(true).await?;
    let deadline = Instant::now() + limit;
    let mut result = None;
    'search: loop {
        for device in state::devices(bluez) {
            if found(&device) {
                result = Some(device);
                break 'search;
            }
        }
        match timeout_at(deadline, signals.next()).await {
            Ok(Some(message)) => drop(bluez.apply(&message?)),
            Ok(None) => bail!("connexion au bus système perdue"),
            Err(_) => break,
        }
    }
    let _ = bluez.scan(false).await;
    Ok(result)
}

async fn scan(bluez: &Bluez, seconds: u64, json: bool) -> anyhow::Result<()> {
    let (mut near, mut seen) = (HashSet::new(), HashSet::new());
    let report = |device: &Device| {
        // Retenu au passage : BlueZ efface la puissance du signal dès la fin de la recherche.
        if device.rssi.is_some() {
            near.insert(device.path.clone());
        }
        // Un appareil sans nom ne dit rien à personne : attendre qu'il le donne.
        let ready = !device.paired && !device.anonymous && device.rssi.is_some();
        if !json && ready && seen.insert(device.address.clone()) {
            print_devices(std::slice::from_ref(device));
        }
        false
    };
    discover(bluez, Duration::from_secs(seconds), report).await?;
    if json {
        let found: Vec<_> = state::devices(bluez).into_iter().filter(|d| near.contains(&d.path)).collect();
        return print_json(&found);
    }
    Ok(())
}

async fn search(bluez: &Bluez, wanted: &str) -> anyhow::Result<Device> {
    eprintln!("Recherche de « {wanted} »…");
    let matches = |device: &Device| state::find(std::slice::from_ref(device), wanted).is_ok();
    let found = discover(bluez, Duration::from_secs(30), matches).await?;
    found.with_context(|| format!("« {wanted} » est introuvable : est-il en mode appairage ?"))
}

/// Appaire depuis le terminal, qui pose lui-même les questions.
async fn pair(bluez: &Bluez, device: &Device) -> anyhow::Result<()> {
    const PATH: &str = "/io/github/hdg_zero/Bluetooth/terminal";
    let (sender, mut questions) = agent::prompts::channel();
    bluez.conn.object_server().at(PATH, agent::prompts::AgentObject::new(sender)).await?;
    let register = (bluez::object(PATH)?, "KeyboardDisplay");
    bluez.call(bluez::ROOT, "org.bluez.AgentManager1", "RegisterAgent", &register).await?;
    eprintln!("Appairage avec {}…", device.name);
    let pairing = bluez.device(&device.path, "Pair");
    tokio::pin!(pairing);
    let mut input = BufReader::new(tokio::io::stdin()).lines();
    loop {
        tokio::select! {
            result = &mut pairing => {
                result?;
                eprintln!("{} est appairé", device.name);
                return Ok(());
            }
            Some(message) = questions.recv() => match message {
                agent::prompts::Message::Cancel => eprintln!("L'appareil a annulé"),
                agent::prompts::Message::Ask(question) => {
                    let mut answer = crate::ipc::Answer { accept: true, ..Default::default() };
                    if question.kind != PromptKind::Show || question.entered == 0 {
                        eprintln!("{}", phrase(&question));
                    }
                    match question.kind {
                        PromptKind::Show => {}
                        PromptKind::Pin | PromptKind::Passkey => {
                            eprint!("Code : ");
                            std::io::stderr().flush()?;
                            answer.value = input.next_line().await?;
                            answer.accept = answer.value.is_some();
                        }
                        _ => {
                            eprint!("[O/n] ");
                            std::io::stderr().flush()?;
                            let line = input.next_line().await?;
                            answer.accept = line.is_some_and(|l| !l.trim().to_lowercase().starts_with('n'));
                        }
                    }
                    let _ = question.reply.send(answer);
                }
            }
        }
    }
}

fn phrase(question: &agent::prompts::Question) -> String {
    let parts = [question.code.as_deref(), question.detail.as_deref(), Some(agent::sentence(question.kind))];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" — ")
}

async fn audio(device: Device, profile: Option<String>, json: bool) -> anyhow::Result<()> {
    if let Some(profile) = profile {
        return audio::select(&device.address, &profile).await;
    }
    let audio = audio::read().await?.remove(&device.address);
    let audio = audio.with_context(|| format!("{} n'a pas de profil audio actif", device.name))?;
    if json {
        return print_json(&audio);
    }
    let style = Style::new();
    for profile in &audio.profiles {
        let mark = if profile.name == audio.active { style.good("●") } else { "○".to_owned() };
        println!("{mark} {}  {}", profile.label, style.dim(&profile.name));
    }
    Ok(())
}

async fn send(device: &str, files: Vec<PathBuf>) -> anyhow::Result<()> {
    // L'agent n'a pas le même dossier courant.
    let files = files
        .into_iter()
        .map(|file| file.canonicalize().with_context(|| file.display().to_string()))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let path = {
        let bluez = Bluez::open().await?;
        state::find(&state::devices(&bluez), device)?.path.clone()
    };
    let mut agent = ui::agent().await?;
    agent.send(0, Action::Subscribe).await?;
    agent.send(1, Action::Send { device: path, files }).await?;
    let live = std::io::stderr().is_terminal();
    loop {
        match agent.receive().await? {
            Reply::Result { id: 1, error } => {
                if live {
                    eprintln!();
                }
                return error.map_or(Ok(()), |error| Err(anyhow::anyhow!(error)));
            }
            Reply::State { state } if live => {
                let transfers = state["transfers"].as_array().map(Vec::as_slice).unwrap_or_default();
                if let Some(t) = transfers.iter().find(|t| t["status"] == "active" && t["incoming"] == false) {
                    let (done, size) = (t["done"].as_u64().unwrap_or(0), t["size"].as_u64().unwrap_or(0).max(1));
                    eprint!("\r\x1b[K{} : {} %", t["file"].as_str().unwrap_or_default(), done * 100 / size);
                    std::io::stderr().flush()?;
                }
            }
            _ => {}
        }
    }
}

async fn report(json: bool) -> anyhow::Result<ExitCode> {
    let checks = doctor::run().await;
    if json {
        print_json(&checks)?;
    } else {
        let style = Style::new();
        for check in &checks {
            let mark = match check.verdict {
                Verdict::Ok => style.good("✓"),
                Verdict::Warning => style.paint("33", "!"),
                Verdict::Error => style.paint("31", "✗"),
            };
            println!("{mark} {:<17} {}", check.name, check.detail);
            if let Some(fix) = check.fix {
                println!("  {:<17} {}", "", style.dim(&format!("→ {fix}")));
            }
        }
    }
    let failed = checks.iter().any(|c| c.verdict == Verdict::Error);
    Ok(if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn switches() {
        assert!(Switch::Toggle.apply(false) && !Switch::Toggle.apply(true));
        assert!(Switch::On.apply(false) && !Switch::Off.apply(true));
    }
}
