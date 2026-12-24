//! Points de terminaison audio de PipeWire et objets `MediaEndpoint1` / `MediaTransport1`.

use crate::{
    a2dp,
    adapter::Adapter,
    bus::{CALL_TIMEOUT, Call, Error, Options, Properties, Result, Target, value},
    daemon::{self, Daemon},
    device::Device,
    policy,
};
use hdg_bluetooth_proto::{
    Uuid, avctp,
    avdtp::{self, Codec, Role},
    sdp::{Element, Record, RecordBuilder, attr},
    uuid,
};
use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor},
};
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use zbus::{Message, OwnedObjectPath, OwnedVariant, Signature, Type};

pub const MEDIA: &str = "org.bluez.Media1";
pub const ENDPOINT: &str = "org.bluez.MediaEndpoint1";
pub const TRANSPORT: &str = "org.bluez.MediaTransport1";
const OBJECT_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";
/// Identifiants AVDTP disponibles.
const MAX_SEID: u8 = 0x3E;

/// Codec proposé par PipeWire.
#[derive(Debug)]
pub struct LocalEndpoint {
    pub target: Target,
    pub role: Role,
    pub codec: Codec,
    pub delay_reporting: bool,
    pub seid: u8,
}

impl LocalEndpoint {
    pub fn uuid(&self) -> Uuid {
        match self.role {
            Role::Source => uuid::AUDIO_SOURCE,
            Role::Sink => uuid::AUDIO_SINK,
        }
    }
}

type Interfaces = HashMap<String, HashMap<String, OwnedVariant>>;

/// Réponse de `GetManagedObjects` dans l'ordre reçu : c'est l'ordre de préférence des codecs.
struct Objects(Vec<(OwnedObjectPath, Interfaces)>);

impl Type for Objects {
    const SIGNATURE: &'static Signature = HashMap::<OwnedObjectPath, Interfaces>::SIGNATURE;
}

impl<'de> Deserialize<'de> for Objects {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct Ordered;
        impl<'de> Visitor<'de> for Ordered {
            type Value = Objects;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("un dictionnaire d'objets")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Objects, A::Error> {
                let mut objects = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    objects.push(entry);
                }
                Ok(Objects(objects))
            }
        }
        deserializer.deserialize_map(Ordered)
    }
}

/// Points de terminaison d'un adaptateur, par ordre de préférence.
#[derive(Default)]
pub struct Endpoints(RefCell<Vec<Rc<LocalEndpoint>>>);

impl Endpoints {
    pub fn properties() -> Properties {
        let uuids = [uuid::AUDIO_SOURCE, uuid::AUDIO_SINK].map(|u| u.to_string()).to_vec();
        Properties::from([("SupportedUUIDs", value(uuids)), ("SupportedFeatures", value(Vec::<String>::new()))])
    }

    pub fn list(&self) -> Vec<Rc<LocalEndpoint>> {
        self.0.borrow().clone()
    }

    pub fn has(&self, role: Role) -> bool {
        self.0.borrow().iter().any(|e| e.role == role)
    }

    pub fn by_seid(&self, seid: u8) -> Option<Rc<LocalEndpoint>> {
        self.0.borrow().iter().find(|e| e.seid == seid).cloned()
    }

    pub fn by_target(&self, target: &Target) -> Option<Rc<LocalEndpoint>> {
        self.0.borrow().iter().find(|e| e.target == *target).cloned()
    }

    fn insert(&self, target: Target, options: &Options) -> Result<()> {
        let missing = |name: &str| Error::invalid_arguments(format!("{name} absent ou invalide"));
        let service: String = options.get("UUID").ok_or_else(|| missing("UUID"))?;
        let role = match service.parse() {
            Ok(uuid::AUDIO_SOURCE) => Role::Source,
            Ok(uuid::AUDIO_SINK) => Role::Sink,
            _ => return Err(Error::not_supported(format!("service {service}"))),
        };
        let kind: u8 = options.get("Codec").ok_or_else(|| missing("Codec"))?;
        let info = options.bytes("Capabilities").ok_or_else(|| missing("Capabilities"))?;
        let mut list = self.0.borrow_mut();
        if list.iter().any(|e| e.target == target) {
            return Err(Error::already_exists("point de terminaison déjà enregistré"));
        }
        let seid = (1..=MAX_SEID).find(|id| list.iter().all(|e| e.seid != *id));
        let seid = seid.ok_or_else(|| Error::failed("trop de points de terminaison"))?;
        let delay_reporting = options.get("DelayReporting").unwrap_or(false);
        list.push(Rc::new(LocalEndpoint { target, role, codec: Codec { kind, info }, delay_reporting, seid }));
        Ok(())
    }

    /// Retire des points de terminaison et rend `true` s'il y en avait.
    fn remove(&self, matches: impl Fn(&LocalEndpoint) -> bool) -> bool {
        let mut list = self.0.borrow_mut();
        let before = list.len();
        list.retain(|e| !matches(e));
        list.len() != before
    }

    pub fn clear(&self, daemon: &Daemon) {
        self.0.borrow_mut().clear();
        daemon.media.publish_records(daemon);
    }
}

/// Fiches de service audio, présentes tant qu'un adaptateur a de quoi les honorer.
#[derive(Default)]
pub struct Shared {
    records: RefCell<Vec<(Kind, u32)>>,
    pub player: Player,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Source,
    Sink,
    RemoteTarget,
    RemoteController,
}

impl Kind {
    const ALL: [Self; 4] = [Self::Source, Self::Sink, Self::RemoteTarget, Self::RemoteController];

    fn wanted(self, source: bool, sink: bool) -> bool {
        match self {
            Self::Source => source,
            Self::Sink => sink,
            Self::RemoteTarget | Self::RemoteController => source || sink,
        }
    }

    fn record(self) -> (Record, u8) {
        /// Catégories AVRCP : lecteur et amplificateur.
        const CATEGORIES: u16 = 0x0003;
        let audio = |class: Uuid, name: &str| {
            RecordBuilder::new(&[class])
                .protocols(&[
                    (uuid::L2CAP, &[Element::u16(avdtp::PSM)]),
                    (Uuid::short(0x0019), &[Element::u16(avdtp::VERSION)]),
                ])
                .profile(uuid::ADVANCED_AUDIO, 0x0103)
                .attribute(attr::FEATURES, Element::u16(0x0001))
                .name(name)
                .build()
        };
        let remote = |classes: &[Uuid], name: &str| {
            RecordBuilder::new(classes)
                .protocols(&[
                    (uuid::L2CAP, &[Element::u16(avctp::PSM)]),
                    (Uuid::short(0x0017), &[Element::u16(0x0104)]),
                ])
                .profile(uuid::AVRCP, 0x0104)
                .attribute(attr::FEATURES, Element::u16(CATEGORIES))
                .name(name)
                .build()
        };
        match self {
            Self::Source => (audio(uuid::AUDIO_SOURCE, "Audio Source"), 0x08),
            Self::Sink => (audio(uuid::AUDIO_SINK, "Audio Sink"), 0x24),
            Self::RemoteTarget => (remote(&[uuid::AVRCP_TARGET], "AVRCP Target"), 0),
            Self::RemoteController => (remote(&[uuid::AVRCP, uuid::AVRCP_CONTROLLER], "AVRCP Controller"), 0),
        }
    }
}

impl Shared {
    fn publish_records(&self, daemon: &Daemon) {
        let adapters = daemon.adapters();
        let has = |role| adapters.iter().any(|a| a.endpoints.has(role));
        let (source, sink) = (has(Role::Source), has(Role::Sink));
        for kind in Kind::ALL {
            let current = self.records.borrow().iter().find(|(k, _)| *k == kind).map(|(_, handle)| *handle);
            match (kind.wanted(source, sink), current) {
                (true, None) => {
                    let (record, hint) = kind.record();
                    let handle = daemon.sdp.add(daemon, record, hint);
                    self.records.borrow_mut().push((kind, handle));
                }
                (false, Some(handle)) => {
                    daemon.sdp.remove(daemon, handle);
                    self.records.borrow_mut().retain(|(k, _)| *k != kind);
                }
                _ => {}
            }
        }
    }
}

pub async fn handle_media(adapter: &Rc<Adapter>, call: &Call) -> Result<Message> {
    let daemon = &adapter.daemon;
    let owned = |path| Target { owner: call.sender.clone(), path };
    match call.member.as_str() {
        "RegisterEndpoint" => {
            let (path, options): (OwnedObjectPath, HashMap<String, OwnedVariant>) = call.args()?;
            adapter.endpoints.insert(owned(path), &Options(options))?;
            registered(adapter, &call.sender).await;
        }
        "RegisterApplication" => {
            let (path, _): (OwnedObjectPath, HashMap<String, OwnedVariant>) = call.args()?;
            register_application(adapter, &owned(path)).await?;
            registered(adapter, &call.sender).await;
        }
        "UnregisterEndpoint" => {
            let target = owned(call.args()?);
            if !withdraw(adapter, |e| e.target == target) {
                return Err(Error::does_not_exist("point de terminaison inconnu"));
            }
        }
        // Un client n'a jamais qu'une application : tous ses points de terminaison partent avec elle.
        "UnregisterApplication" => {
            if !withdraw(adapter, |e| e.target.owner == call.sender) {
                return Err(Error::does_not_exist("application inconnue"));
            }
        }
        "RegisterPlayer" => {
            let (path, properties): (OwnedObjectPath, HashMap<String, OwnedVariant>) = call.args()?;
            daemon.media.player.register(daemon, owned(path), properties).await?;
            daemon.bus.watch(&call.sender).await;
        }
        "UnregisterPlayer" => daemon.media.player.unregister(&owned(call.args()?))?,
        _ => return Err(daemon::unknown(call)),
    }
    call.reply(&())
}

async fn registered(adapter: &Rc<Adapter>, client: &str) {
    adapter.daemon.media.publish_records(&adapter.daemon);
    adapter.daemon.bus.watch(client).await;
    policy::services_added(adapter);
}

async fn register_application(adapter: &Adapter, target: &Target) -> Result<()> {
    let bus = &adapter.daemon.bus;
    let reply = bus.call(CALL_TIMEOUT, target, OBJECT_MANAGER, "GetManagedObjects", &()).await;
    let objects = reply.and_then(|m| m.body().deserialize::<Objects>());
    let Objects(objects) = objects.map_err(|error| Error::failed(error.to_string()))?;
    let mut accepted = 0;
    for (path, mut interfaces) in objects {
        let Some(properties) = interfaces.remove(ENDPOINT) else { continue };
        let endpoint = Target { owner: target.owner.clone(), path };
        match adapter.endpoints.insert(endpoint, &Options(properties)) {
            Ok(()) => accepted += 1,
            Err(error) => tracing::debug!(%error, "codec ignoré"),
        }
    }
    tracing::info!(index = adapter.index, codecs = accepted, "application audio enregistrée");
    if accepted == 0 { Err(Error::invalid_arguments("aucun codec utilisable")) } else { Ok(()) }
}

/// Retire des points de terminaison et ferme les flux qui s'en servent.
fn withdraw(adapter: &Adapter, matches: impl Fn(&LocalEndpoint) -> bool) -> bool {
    for device in adapter.devices() {
        let audio = device.sessions.audio.borrow().clone();
        if let Some(audio) = audio {
            audio.drop_stream_if(&matches);
        }
    }
    let removed = adapter.endpoints.remove(matches);
    if removed {
        adapter.daemon.media.publish_records(&adapter.daemon);
    }
    removed
}

pub fn client_left(adapter: &Adapter, client: &str) {
    withdraw(adapter, |e| e.target.owner == client);
    adapter.daemon.media.player.client_left(client);
}

/// Appels destinés aux objets placés sous un appareil.
pub async fn handle_object(device: &Rc<Device>, call: &Call) -> Result<Message> {
    let audio = device.sessions.audio.borrow().clone();
    let audio = audio.ok_or_else(|| Error::unknown_object("objet inconnu"))?;
    match (call.interface.as_str(), call.member.as_str()) {
        (ENDPOINT, "SetConfiguration") => {
            let (path, options): (OwnedObjectPath, HashMap<String, OwnedVariant>) = call.args()?;
            let target = Target { owner: call.sender.clone(), path };
            let local = device.adapter.endpoints.by_target(&target);
            let local = local.ok_or_else(|| Error::invalid_arguments("point de terminaison local inconnu"))?;
            let config = Options(options).bytes("Capabilities");
            let config = config.ok_or_else(|| Error::invalid_arguments("Capabilities absent"))?;
            audio.reconfigure(&call.path, local, config).await?;
            call.reply(&())
        }
        (TRANSPORT, "Acquire") => {
            let (fd, imtu, omtu) = audio.acquire(&call.path, &call.sender, false).await?;
            call.reply(&(fd, imtu, omtu))
        }
        (TRANSPORT, "TryAcquire") => {
            let (fd, imtu, omtu) = audio.acquire(&call.path, &call.sender, true).await?;
            call.reply(&(fd, imtu, omtu))
        }
        (TRANSPORT, "Release") => {
            audio.release(&call.path, &call.sender).await?;
            call.reply(&())
        }
        ("org.freedesktop.DBus.Properties", "Set") => {
            let (interface, name, v): (String, String, OwnedVariant) = call.args()?;
            let invalid = || Error::invalid_arguments(format!("valeur invalide pour {name}"));
            match (interface.as_str(), name.as_str()) {
                (TRANSPORT, "Volume") => {
                    let volume: u16 = v.try_into().map_err(|_| invalid())?;
                    let volume = u8::try_from(volume).ok().filter(|v| *v <= 127).ok_or_else(invalid)?;
                    a2dp::set_volume(device, volume).await?;
                }
                (TRANSPORT, "Delay") => audio.report_delay(v.try_into().map_err(|_| invalid())?).await?,
                _ => return Err(Error::read_only(format!("{name} est en lecture seule"))),
            }
            call.reply(&())
        }
        _ => Err(daemon::unknown(call)),
    }
}

/// Morceau en cours, montré par les appareils dotés d'un écran.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Durée en millisecondes.
    pub duration: Option<u32>,
}

/// Lecteur multimédia de la session, au format MPRIS.
#[derive(Default)]
pub struct Player {
    current: RefCell<Option<Registered>>,
}

struct Registered {
    target: Target,
    playing: Option<bool>,
    track: Track,
    listener: tokio::task::AbortHandle,
}

impl Drop for Registered {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

impl Player {
    async fn register(
        &self,
        daemon: &Rc<Daemon>,
        target: Target,
        properties: HashMap<String, OwnedVariant>,
    ) -> Result<()> {
        let failed = |error: zbus::Error| Error::failed(error.to_string());
        let mut signals = daemon.bus.subscribe(&target.owner, &target.path).await.map_err(failed)?;
        let me = daemon.clone();
        let listener = tokio::task::spawn_local(async move {
            while let Some(Ok(message)) = futures_util::StreamExt::next(&mut signals).await {
                let body = message.body();
                let changed = body.deserialize::<(String, HashMap<String, OwnedVariant>, Vec<String>)>();
                if let Ok((_, properties, _)) = changed {
                    me.media.player.update(&me, properties);
                }
            }
        });
        // Le dernier lecteur enregistré remplace le précédent.
        *self.current.borrow_mut() =
            Some(Registered { target, playing: None, track: Track::default(), listener: listener.abort_handle() });
        self.update(daemon, properties);
        Ok(())
    }

    fn update(&self, daemon: &Daemon, properties: HashMap<String, OwnedVariant>) {
        let mut options = Options(properties);
        {
            let mut current = self.current.borrow_mut();
            let Some(player) = current.as_mut() else { return };
            if let Some(status) = options.get::<String>("PlaybackStatus") {
                player.playing = Some(status == "Playing");
            }
            if let Some(metadata) = options.0.remove("Metadata").and_then(|v| HashMap::try_from(v).ok()) {
                player.track = track(&Options(metadata));
            }
        }
        for adapter in daemon.adapters() {
            for device in adapter.devices() {
                let remote = device.sessions.remote.borrow().clone();
                if let Some(remote) = remote {
                    remote.player_changed();
                }
            }
        }
    }

    pub fn track(&self) -> Track {
        self.current.borrow().as_ref().map(|p| p.track.clone()).unwrap_or_default()
    }

    /// Lecture en cours, si un lecteur est enregistré.
    pub fn playing(&self) -> Option<bool> {
        self.current.borrow().as_ref()?.playing
    }

    fn unregister(&self, target: &Target) -> Result<()> {
        let mut current = self.current.borrow_mut();
        if current.as_ref().is_none_or(|p| p.target != *target) {
            return Err(Error::does_not_exist("lecteur inconnu"));
        }
        *current = None;
        Ok(())
    }

    fn client_left(&self, client: &str) {
        self.current.borrow_mut().take_if(|p| p.target.owner == client);
    }
}

fn track(metadata: &Options) -> Track {
    let text = |name: &str| metadata.get::<String>(name).unwrap_or_default();
    let micros = metadata
        .get::<i64>("mpris:length")
        .or_else(|| metadata.get::<u64>("mpris:length").and_then(|v| v.try_into().ok()));
    Track {
        title: text("xesam:title"),
        artist: metadata.get::<Vec<String>>("xesam:artist").unwrap_or_default().join(", "),
        album: text("xesam:album"),
        duration: micros.and_then(|v| u32::try_from(v / 1000).ok()),
    }
}
