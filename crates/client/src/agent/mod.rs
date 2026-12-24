//! Agent de session : répond au démon au nom de l'utilisateur, transfère les fichiers et sert l'interface.
//!
//! Tout s'exécute sur un seul fil. Aucun emprunt de `RefCell` ne traverse un point d'attente.

mod desktop;
pub mod prompts;
mod server;
mod transfers;

use crate::{
    audio::{self, Audio},
    bluez::{self, Bluez, get},
    ipc::{Action, PromptKind, State},
    state,
};
use anyhow::Context;
use desktop::Desktop;
use futures_util::StreamExt;
use hdg_bluetooth_proto::uuid;
use prompts::Prompts;
use sd_notify::NotifyState;
use server::Clients;
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Duration,
};
use tokio::{
    signal::unix::{SignalKind, signal},
    sync::Notify,
    task::spawn_local,
    time::sleep,
};
use transfers::Transfers;
use zbus::{Message, OwnedVariant, Variant};

const AGENT_PATH: &str = "/io/github/hdg_zero/Bluetooth/agent";
const PROFILE_PATH: &str = "/io/github/hdg_zero/Bluetooth/files";
/// Regroupe les changements rapprochés en un seul envoi, imperceptible à l'œil.
const SETTLE: Duration = Duration::from_millis(40);

pub struct Agent {
    pub bluez: Bluez,
    pub prompts: Prompts,
    pub transfers: Transfers,
    pub desktop: Desktop,
    pub clients: Clients,
    busy: RefCell<HashMap<String, &'static str>>,
    audio: RefCell<HashMap<String, Audio>>,
    audio_stale: Notify,
    /// Appareils dont la batterie faible a déjà été signalée.
    low: RefCell<HashSet<String>>,
    scanning: Cell<bool>,
    changed: Notify,
}

pub async fn run() -> anyhow::Result<()> {
    let listener = server::listen().await?;
    let bluez = Bluez::connect().await?;
    let mut signals = bluez.signals().await.context("abonnement aux signaux du démon")?;
    let (questions, asked) = prompts::channel();
    let (channels, opened) = transfers::channel();
    let server = bluez.conn.object_server();
    server.at(AGENT_PATH, prompts::AgentObject::new(questions)).await?;
    server.at(PROFILE_PATH, transfers::ProfileObject::new(channels)).await?;

    let agent = Rc::new(Agent {
        bluez,
        prompts: Prompts::default(),
        transfers: Transfers::default(),
        desktop: Desktop::connect().await,
        clients: Clients::default(),
        busy: RefCell::default(),
        audio: RefCell::default(),
        audio_stale: Notify::default(),
        low: RefCell::default(),
        scanning: Cell::default(),
        changed: Notify::default(),
    });
    spawn_local(prompts::serve(agent.clone(), asked));
    spawn_local(transfers::serve(agent.clone(), opened));
    spawn_local(desktop::serve(agent.clone()));
    spawn_local(agent.clone().publish());
    spawn_local(agent.clone().follow_audio());
    agent.attach().await;
    // Une demande reçue avant de connaître l'état du démon serait refusée à tort : les clients patientent sur la socket.
    spawn_local(server::accept(agent.clone(), listener));
    if let Err(error) = sd_notify::notify(&[NotifyState::Ready]) {
        eprintln!("systemd injoignable : {error}");
    }

    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let result = loop {
        tokio::select! {
            message = signals.next() => match message {
                Some(Ok(message)) => agent.on_signal(&message).await,
                Some(Err(error)) => break Err(error.into()),
                None => break Err(anyhow::anyhow!("connexion au bus système perdue")),
            },
            _ = terminate.recv() => break Ok(()),
            _ = interrupt.recv() => break Ok(()),
        }
    };
    server::cleanup();
    result
}

impl Agent {
    /// L'état a changé : le présenter aux clients.
    pub fn touch(&self) {
        self.changed.notify_one();
    }

    pub fn state(&self) -> State {
        let mut devices = state::devices(&self.bluez);
        let (busy, audio) = (self.busy.borrow(), self.audio.borrow());
        for device in &mut devices {
            device.busy = busy.get(&device.path).copied();
            device.audio = if device.connected { audio.get(&device.address).cloned() } else { None };
        }
        State {
            running: self.bluez.is_running(),
            version: self.bluez.properties(bluez::ROOT, bluez::EXTENSION).map(|p| get(&p, "Version")),
            adapter: state::adapter(&self.bluez),
            devices,
            transfers: self.transfers.list(),
            prompt: self.prompts.current(),
        }
    }

    async fn publish(self: Rc<Self>) {
        loop {
            self.changed.notified().await;
            sleep(SETTLE).await;
            if self.clients.any() {
                self.clients.send_state(&self.state());
            }
        }
    }

    /// Le démon est là : lire son état et lui offrir nos services.
    async fn attach(self: &Rc<Self>) {
        if self.bluez.load().await.is_ok() {
            if let Err(error) = self.register().await {
                eprintln!("enregistrement auprès du démon : {error:#}");
            }
            if self.scanning.get() {
                let _ = self.bluez.scan(true).await;
            }
        } else {
            self.bluez.clear();
        }
        self.audio_stale.notify_one();
        self.touch();
    }

    async fn register(&self) -> anyhow::Result<()> {
        const MANAGER: &str = "org.bluez.AgentManager1";
        let agent = bluez::object(AGENT_PATH)?;
        self.bluez.call(bluez::ROOT, MANAGER, "RegisterAgent", &(&agent, "KeyboardDisplay")).await?;
        self.bluez.call(bluez::ROOT, MANAGER, "RequestDefaultAgent", &agent).await?;
        let options: HashMap<&str, OwnedVariant> = HashMap::from([
            ("Name", Variant::from("Réception de fichiers").try_into()?),
            ("AutoConnect", Variant::from(false).try_into()?),
        ]);
        let body = (bluez::object(PROFILE_PATH)?, uuid::OBEX_PUSH.to_string(), options);
        self.bluez.call(bluez::ROOT, "org.bluez.ProfileManager1", "RegisterProfile", &body).await
    }

    async fn on_signal(self: &Rc<Self>, message: &Message) {
        if message.header().member().is_some_and(|m| m == "NameOwnerChanged") {
            self.prompts.cancel_all();
            self.busy.borrow_mut().clear();
            return self.attach().await;
        }
        let Some(path) = self.bluez.apply(message) else { return };
        if let Some(device) = self.bluez.properties(&path, bluez::DEVICE) {
            if get(&device, "Paired") {
                self.prompts.close_shown(&path);
            }
            self.watch_battery(&path, &get::<String>(&device, "Alias"));
        }
        if self.bluez.properties(&path, bluez::TRANSPORT).is_some() || path.contains("/fd") {
            self.audio_stale.notify_one();
        }
        self.touch();
    }

    fn watch_battery(&self, path: &str, name: &str) {
        const LOW: u8 = 15;
        const RECOVERED: u8 = 25;
        let Some(battery) = self.bluez.properties(path, bluez::BATTERY) else { return };
        let level: u8 = get(&battery, "Percentage");
        if level >= RECOVERED {
            self.low.borrow_mut().remove(path);
        } else if (1..=LOW).contains(&level) && self.low.borrow_mut().insert(path.to_owned()) {
            self.desktop.tell("battery-low", &format!("{name} : {level} %"), "Batterie bientôt vide");
        }
    }

    /// Relit les profils audio quand un son Bluetooth apparaît ou disparaît, si quelqu'un les regarde.
    async fn follow_audio(self: Rc<Self>) {
        loop {
            self.audio_stale.notified().await;
            // PipeWire crée sa carte un peu après l'ouverture du transport.
            for delay in [500, 2000] {
                sleep(Duration::from_millis(delay)).await;
                if self.clients.any() {
                    self.refresh_audio().await;
                }
            }
        }
    }

    pub async fn refresh_audio(&self) {
        let connected = self.bluez.with(bluez::TRANSPORT);
        let audio = if connected.is_empty() { HashMap::new() } else { audio::read().await.unwrap_or_default() };
        let changed = *self.audio.borrow() != audio;
        if changed {
            *self.audio.borrow_mut() = audio;
            self.touch();
        }
    }

    pub fn device_name(&self, path: &str) -> String {
        self.bluez.properties(path, bluez::DEVICE).map(|p| get(&p, "Alias")).unwrap_or_default()
    }

    /// Marque l'appareil occupé le temps d'une action.
    async fn during<T>(&self, path: &str, what: &'static str, action: impl Future<Output = T>) -> T {
        self.busy.borrow_mut().insert(path.to_owned(), what);
        self.touch();
        let result = action.await;
        self.busy.borrow_mut().remove(path);
        self.touch();
        result
    }

    pub async fn perform(self: &Rc<Self>, client: u64, action: Action) -> anyhow::Result<()> {
        use bluez::{ADAPTER, DEVICE};
        let bluez = &self.bluez;
        match action {
            Action::Subscribe => {
                self.clients.subscribe(client);
                self.audio_stale.notify_one();
                self.touch();
                Ok(())
            }
            Action::Power { on } => bluez.set_powered(on).await,
            Action::Discoverable { on } => bluez.set_discoverable(on).await,
            Action::Scan { on } => {
                self.clients.set_scanning(client, on);
                self.update_scan().await
            }
            Action::Connect { device } => self.during(&device, "connecting", bluez.device(&device, "Connect")).await,
            Action::Disconnect { device } => {
                self.during(&device, "disconnecting", bluez.device(&device, "Disconnect")).await
            }
            Action::Pair { device } => {
                let result = self.during(&device, "pairing", bluez.device(&device, "Pair")).await;
                self.prompts.close_shown(&device);
                result
            }
            Action::CancelPairing { device } => bluez.device(&device, "CancelPairing").await,
            Action::Forget { device } => self.during(&device, "forgetting", bluez.forget(&device)).await,
            Action::Trust { device, on } => bluez.set(&device, DEVICE, "Trusted", on).await,
            Action::Block { device, on } => bluez.set(&device, DEVICE, "Blocked", on).await,
            Action::Rename { device, name } => {
                let interface = if device.contains("/dev_") { DEVICE } else { ADAPTER };
                bluez.set(&device, interface, "Alias", name.trim()).await
            }
            Action::AudioProfile { device, profile } => {
                let properties = bluez.properties(&device, DEVICE).context("appareil inconnu")?;
                audio::select(&get::<String>(&properties, "Address"), &profile).await?;
                self.refresh_audio().await;
                self.audio_stale.notify_one();
                Ok(())
            }
            Action::Send { device, files } => transfers::send(self, &device, files).await,
            Action::CancelTransfer { transfer } => self.transfers.cancel(transfer),
            Action::OpenTransfer { transfer } => desktop::open(&self.transfers.saved(transfer)?),
            Action::ClearTransfers => {
                self.transfers.clear();
                self.touch();
                Ok(())
            }
            Action::Answer(answer) => self.prompts.answer(answer),
            Action::Reset => bluez.reset().await,
        }
    }

    /// Lance ou arrête la recherche selon ce que veulent les clients.
    pub async fn update_scan(&self) -> anyhow::Result<()> {
        let wanted = self.clients.scanning();
        if self.scanning.replace(wanted) == wanted {
            return Ok(());
        }
        let result = self.bluez.scan(wanted).await;
        if result.is_err() {
            self.scanning.set(false);
        }
        result
    }

    /// Une question attend l'utilisateur : la montrer là où il regarde.
    pub fn announce(&self, prompt: &crate::ipc::Prompt) {
        self.touch();
        if !self.clients.any() {
            self.desktop.ask(prompt);
        }
    }

    /// Accorde sa confiance à un appareil : ses services ne demanderont plus d'autorisation.
    pub async fn trust(&self, device: &str) {
        if let Err(error) = self.bluez.set(device, bluez::DEVICE, "Trusted", true).await {
            eprintln!("confiance non enregistrée : {error:#}");
        }
    }
}

/// Phrase qui pose la question.
pub fn sentence(kind: PromptKind) -> &'static str {
    match kind {
        PromptKind::Confirm => "Ce code s'affiche-t-il aussi sur l'appareil ?",
        PromptKind::Pairing => "Cet appareil demande à s'appairer.",
        PromptKind::Service => "Cet appareil demande un accès.",
        PromptKind::File => "Accepter ce fichier ?",
        PromptKind::Pin | PromptKind::Passkey => "Saisir le code de l'appareil.",
        PromptKind::Show => "Saisir ce code sur l'appareil, puis Entrée.",
    }
}
