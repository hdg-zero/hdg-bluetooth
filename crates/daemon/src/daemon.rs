//! Cœur du démon : aiguille les événements du noyau et les appels D-Bus vers les adaptateurs.

use crate::{
    adapter::Adapter,
    agent::Agents,
    battery::Providers,
    bus::{self, Bus, Call, Error},
    device::Device,
    media,
    mgmt::{self, Mgmt},
    profiles::Profiles,
    sdp::Database,
    sys::{recovery::Handle, rfkill::Switches},
    tasks::Tasks,
};
use anyhow::Context;
use futures_util::future::join_all;
use hdg_bluetooth_proto::{
    BdAddr,
    mgmt::{Event, INDEX_NONE, op, parse_index_list},
};
use sd_notify::NotifyState;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    path::PathBuf,
    rc::Rc,
    time::Duration,
};
use tokio::{
    signal::unix::{SignalKind, signal},
    time::{Instant, sleep, timeout},
};
use zbus::Message;

pub const ROOT: &str = "/org/bluez";
const AGENT_MANAGER: &str = "org.bluez.AgentManager1";
const PROFILE_MANAGER: &str = "org.bluez.ProfileManager1";
/// Fonctions propres à hdg-bluetooth, absentes de BlueZ.
pub const EXTENSION: &str = "io.github.hdg_zero.Bluetooth1";

/// Attente des contrôleurs avant de se dire prêt : une puce muette ne doit pas retenir ceux qui attendent le service.
const READY_LIMIT: Duration = Duration::from_secs(10);
/// Temps laissé à un contrôleur pour réapparaître seul avant une réinitialisation.
const REAPPEAR_DELAY: Duration = Duration::from_secs(6);
/// Réinitialisations permises pendant [`RECOVERY_WINDOW`] : un matériel défectueux ne doit pas boucler.
const MAX_RECOVERIES: usize = 3;
const RECOVERY_WINDOW: Duration = Duration::from_secs(600);

#[derive(Debug, Clone)]
pub struct Options {
    pub state_dir: PathBuf,
    /// Dossier de BlueZ à importer au premier démarrage.
    pub import_dir: Option<PathBuf>,
    pub auto_power: bool,
    pub reconnect: bool,
    pub recover: bool,
}

pub struct Daemon {
    pub bus: Bus,
    pub mgmt: Rc<Mgmt>,
    pub options: Options,
    pub agents: Agents,
    pub profiles: Profiles,
    pub batteries: Providers,
    pub sdp: Database,
    pub media: media::Shared,
    adapters: RefCell<BTreeMap<u16, Rc<Adapter>>>,
    /// Matériel derrière chaque contrôleur, gardé après sa disparition.
    hardware: RefCell<BTreeMap<u16, Handle>>,
    recoveries: RefCell<Vec<Instant>>,
    stopping: Cell<bool>,
    tasks: Tasks,
}

pub async fn run(options: Options) -> anyhow::Result<()> {
    let mgmt = Rc::new(Mgmt::open().context("ouverture de la socket de gestion du noyau (CAP_NET_ADMIN)")?);
    let (bus, incoming) = Bus::connect().await.context("connexion au bus système")?;
    let (mut calls, mut gone, mut outgoing) = incoming.split();
    let daemon = Rc::new(Daemon {
        bus,
        mgmt,
        options,
        agents: Agents::default(),
        profiles: Profiles::default(),
        batteries: Providers::default(),
        sdp: Database::default(),
        media: media::Shared::default(),
        adapters: RefCell::default(),
        hardware: RefCell::default(),
        recoveries: RefCell::default(),
        stopping: Cell::new(false),
        tasks: Tasks::default(),
    });

    let me = daemon.clone();
    daemon.tasks.spawn(async move { me.bus.run_outgoing(&mut outgoing).await });
    let me = daemon.clone();
    let kernel = tokio::task::spawn_local(async move { me.mgmt.run(|index, event| me.on_event(index, event)).await });

    daemon.bus.add(ROOT, AGENT_MANAGER, bus::Properties::new());
    daemon.bus.add(ROOT, PROFILE_MANAGER, bus::Properties::new());
    let version = bus::value(env!("CARGO_PKG_VERSION"));
    daemon.bus.add(ROOT, EXTENSION, bus::Properties::from([("Version", version)]));
    // Avant de toucher au moindre contrôleur : si bluetoothd tourne encore, il en est le maître.
    daemon.bus.acquire_name().await?;
    daemon.sdp.add_identity();
    crate::listen::start(&daemon).context("ouverture des canaux L2CAP")?;

    let list = daemon.mgmt.global(op::READ_INDEX_LIST).await.context("liste des contrôleurs")?;
    let starts = join_all(parse_index_list(&list)?.into_iter().map(|index| daemon.clone().start_adapter(index)));
    daemon.tasks.spawn(async move {
        tokio::pin!(starts);
        // Qui attend le service, comme `systemctl start`, trouve l'adaptateur déjà allumé.
        let late = timeout(READY_LIMIT, &mut starts).await.is_err();
        notify(NotifyState::Ready);
        tracing::info!(late, "démon prêt");
        if late {
            starts.await;
        }
    });
    daemon.revive_silent_controllers();
    let me = daemon.clone();
    daemon.tasks.spawn(async move { me.watchdog().await });
    let me = daemon.clone();
    daemon.tasks.spawn(async move { me.follow_radio_switch().await });

    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    tokio::pin!(kernel);
    let result = loop {
        tokio::select! {
            call = bus::next_call(&mut calls) => match call {
                Some(call) => daemon.clone().dispatch(call),
                None => break Err(anyhow::anyhow!("connexion au bus système perdue")),
            },
            Some(client) = gone.recv() => daemon.client_left(&client),
            result = &mut kernel => break Err(match result {
                Ok(Err(error)) => anyhow::Error::from(error).context("socket de gestion fermée"),
                _ => anyhow::anyhow!("socket de gestion fermée"),
            }),
            _ = terminate.recv() => break Ok(()),
            _ = interrupt.recv() => break Ok(()),
        }
    };
    notify(NotifyState::Stopping);
    if result.is_ok() {
        daemon.stop().await;
    }
    result
}

/// Prévient systemd. Sans effet quand le démon est lancé à la main.
fn notify(state: NotifyState) {
    if let Err(error) = sd_notify::notify(&[state]) {
        tracing::warn!(%error, "systemd injoignable");
    }
}

impl Daemon {
    pub fn adapter(&self, index: u16) -> Option<Rc<Adapter>> {
        self.adapters.borrow().get(&index).cloned()
    }

    pub fn adapters(&self) -> Vec<Rc<Adapter>> {
        self.adapters.borrow().values().cloned().collect()
    }

    pub fn adapter_by_addr(&self, addr: BdAddr) -> Option<Rc<Adapter>> {
        self.adapters.borrow().values().find(|a| a.addr == addr).cloned()
    }

    pub fn register(&self, adapter: Rc<Adapter>) {
        self.adapters.borrow_mut().insert(adapter.index, adapter);
    }

    pub fn spawn(&self, task: impl Future<Output = ()> + 'static) {
        self.tasks.spawn(task);
    }

    /// Appareil désigné par un chemin d'objet, ou par celui d'un de ses enfants.
    pub fn device_at(&self, path: &str) -> Option<Rc<Device>> {
        self.adapters().iter().find_map(|adapter| adapter.device_at(path))
    }

    async fn stop(&self) {
        self.stopping.set(true);
        let adapters = self.adapters();
        join_all(adapters.iter().map(|adapter| adapter.shutdown())).await;
    }

    /// Signe de vie envoyé par la boucle principale elle-même : si elle se bloque, systemd relance le démon.
    async fn watchdog(&self) {
        let Some(limit) = sd_notify::watchdog_enabled() else { return };
        loop {
            notify(NotifyState::Watchdog);
            sleep(limit / 2).await;
        }
    }

    /// Mode avion quitté : l'extinction ne venait pas de l'utilisateur de cet adaptateur, il retrouve son état.
    async fn follow_radio_switch(&self) {
        let mut switches = match Switches::open() {
            Ok(switches) => switches,
            Err(error) => return tracing::debug!(%error, "/dev/rfkill"),
        };
        while switches.unblocked().await.is_ok() {
            for adapter in self.adapters() {
                adapter.restore_power().await;
            }
        }
    }

    fn on_event(self: &Rc<Self>, index: u16, event: Event) {
        match event {
            Event::IndexAdded => self.add_adapter(index),
            Event::IndexRemoved => self.remove_adapter(index),
            event => {
                if let Some(adapter) = self.adapter(index) {
                    adapter.on_event(event);
                } else if index != INDEX_NONE {
                    tracing::debug!(index, ?event, "événement d'un contrôleur non géré");
                }
            }
        }
    }

    fn add_adapter(self: &Rc<Self>, index: u16) {
        self.spawn(self.clone().start_adapter(index));
    }

    async fn start_adapter(self: Rc<Self>, index: u16) {
        if let Some(handle) = Handle::find(index) {
            self.hardware.borrow_mut().insert(index, handle);
        }
        if let Err(error) = Adapter::start(&self, index).await {
            tracing::error!(index, error = format!("{error:#}"), "contrôleur inutilisable");
            if matches!(error.downcast_ref(), Some(mgmt::Error::Timeout)) {
                self.recover(index);
            }
        }
    }

    fn remove_adapter(self: &Rc<Self>, index: u16) {
        let removed = self.adapters.borrow_mut().remove(&index);
        if let Some(adapter) = removed {
            tracing::info!(index, addr = %adapter.addr, "contrôleur retiré");
            adapter.dispose();
        }
        // Une clé débranchée n'est plus visible. Une puce encore présente n'a pas survécu à la veille.
        let me = self.clone();
        self.spawn(async move {
            sleep(REAPPEAR_DELAY).await;
            let present = me.hardware.borrow().get(&index).is_some_and(Handle::present);
            if present && me.adapter(index).is_none() {
                me.recover(index);
            }
        });
    }

    /// Contrôleurs visibles dans sysfs, mais que le noyau n'a pas su initialiser.
    fn revive_silent_controllers(self: &Rc<Self>) {
        let me = self.clone();
        self.spawn(async move {
            sleep(REAPPEAR_DELAY).await;
            let Ok(entries) = std::fs::read_dir("/sys/class/bluetooth") else { return };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some(index) = name.to_str().and_then(|n| n.strip_prefix("hci")?.parse().ok()) else { continue };
                if me.adapter(index).is_none()
                    && let Some(handle) = Handle::find(index)
                {
                    me.hardware.borrow_mut().insert(index, handle);
                    me.recover(index);
                }
            }
        });
    }

    /// Réinitialise un contrôleur figé, dans la limite de quelques essais.
    pub fn recover(self: &Rc<Self>, index: u16) {
        if !self.options.recover || self.stopping.get() {
            return;
        }
        let mut recoveries = self.recoveries.borrow_mut();
        recoveries.retain(|at| at.elapsed() < RECOVERY_WINDOW);
        if recoveries.len() >= MAX_RECOVERIES {
            return tracing::error!(index, "contrôleur toujours en panne après plusieurs réinitialisations");
        }
        recoveries.push(Instant::now());
        drop(recoveries);
        let me = self.clone();
        self.spawn(async move { drop(me.reset(index).await) });
    }

    async fn reset(&self, index: u16) -> bus::Result<()> {
        let handle = self.hardware.borrow().get(&index).cloned();
        let handle = handle.ok_or_else(|| Error::not_available("matériel introuvable"))?;
        tracing::warn!(index, "réinitialisation du contrôleur");
        handle.reset().await.map_err(|error| {
            tracing::error!(index, %error, "réinitialisation impossible");
            Error::failed(error.to_string())
        })
    }

    async fn reset_all(&self) -> bus::Result<()> {
        // Le matériel d'une clé débranchée reste en mémoire : il n'y a plus rien à réinitialiser.
        let present = |(index, handle): (&u16, &Handle)| handle.present().then_some(*index);
        let indexes: Vec<u16> = self.hardware.borrow().iter().filter_map(present).collect();
        let mut failure = indexes.is_empty().then(|| Error::not_available("aucun contrôleur"));
        for index in indexes {
            // Une puce qui refuse ne prive pas les autres de leur réinitialisation.
            if let Err(error) = self.reset(index).await {
                failure.get_or_insert(error);
            }
        }
        failure.map_or(Ok(()), Err)
    }

    fn client_left(self: &Rc<Self>, client: &str) {
        self.bus.forget_client(client);
        self.agents.client_left(client);
        self.batteries.client_left(self, client);
        self.profiles.client_left(self, client);
        for adapter in self.adapters() {
            adapter.client_left(client);
        }
        self.update_capability();
    }

    fn update_capability(self: &Rc<Self>) {
        for adapter in self.adapters() {
            adapter.update_capability();
        }
    }

    fn dispatch(self: Rc<Self>, call: Call) {
        if let Some(result) = self.bus.standard_call(&call) {
            return self.bus.respond(&call, result);
        }
        // Les appels qui ne font aucune attente se terminent dès leur première exécution, donc dans l'ordre.
        tokio::task::spawn_local(async move {
            let result = self.handle(&call).await;
            self.bus.respond(&call, result);
        });
    }

    async fn handle(self: &Rc<Self>, call: &Call) -> bus::Result<Message> {
        if call.path == ROOT {
            return self.handle_root(call).await;
        }
        let index = call.path.strip_prefix("/org/bluez/hci").and_then(|p| p.split('/').next()?.parse().ok());
        let adapter = index.and_then(|index| self.adapter(index));
        adapter.ok_or_else(|| Error::unknown_object("objet inconnu"))?.handle(call).await
    }

    async fn handle_root(self: &Rc<Self>, call: &Call) -> bus::Result<Message> {
        match (call.interface.as_str(), call.member.as_str()) {
            (AGENT_MANAGER, "RegisterAgent") => {
                self.agents.register(call)?;
                self.bus.watch(&call.sender).await;
                self.update_capability();
            }
            (AGENT_MANAGER, "UnregisterAgent") => {
                self.agents.unregister(call)?;
                self.update_capability();
            }
            (AGENT_MANAGER, "RequestDefaultAgent") => {
                self.agents.make_default(call)?;
                self.update_capability();
            }
            (PROFILE_MANAGER, "RegisterProfile") => self.profiles.register(self, call).await?,
            (PROFILE_MANAGER, "UnregisterProfile") => self.profiles.unregister(self, call)?,
            (EXTENSION, "Reset") => self.reset_all().await?,
            _ => return Err(unknown(call)),
        }
        call.reply(&())
    }
}

pub fn unknown(call: &Call) -> Error {
    Error::unknown_method(format!("{}.{} inconnue sur {}", call.interface, call.member, call.path))
}
