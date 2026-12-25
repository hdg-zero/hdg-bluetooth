//! Profils RFCOMM tenus par d'autres programmes : téléphonie de PipeWire, réception de fichiers de l'agent.
//!
//! Le démon publie la fiche, ouvre ou accepte le canal, puis donne la socket au programme.

use crate::{
    bus::{Bus, CALL_TIMEOUT, Call, Error, Options, Result, Target, path as object_path, value},
    daemon::Daemon,
    device::Device,
    policy,
    services::connection_error,
    store::RfcommService,
    sys::socket::{Security, Socket},
};
use hdg_bluetooth_proto::{
    Uuid,
    sdp::{Element, Record, RecordBuilder, attr},
    uuid,
};
use std::{cell::RefCell, collections::HashMap, os::fd::OwnedFd, rc::Rc, time::Duration};
use tokio::{
    task::AbortHandle,
    time::{sleep, timeout},
};
use zbus::{Fd, OwnedObjectPath, OwnedVariant};

const INTERFACE: &str = "org.bluez.Profile1";
const RFCOMM: Uuid = Uuid::short(0x0003);
const OBEX: Uuid = Uuid::short(0x0008);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// Particularités des profils connus.
struct Defaults {
    /// Service recherché sur l'appareil.
    remote: Uuid,
    channel: u8,
    version: u16,
    /// Bits « service » de la classe d'appareil.
    hint: u8,
    /// Ouvert de lui-même à la connexion de l'appareil.
    automatic: bool,
}

fn defaults(service: Uuid) -> Defaults {
    let (remote, channel, version, hint, automatic) = match service {
        uuid::HANDSFREE_AG => (uuid::HANDSFREE, 13, 0x0107, 0x40, true),
        uuid::HANDSFREE => (uuid::HANDSFREE_AG, 7, 0x0107, 0x20, true),
        uuid::HEADSET_AG => (uuid::HEADSET, 12, 0x0102, 0x40, true),
        uuid::HEADSET => (uuid::HEADSET_AG, 6, 0x0102, 0x20, true),
        uuid::OBEX_PUSH => (uuid::OBEX_PUSH, 9, 0x0102, 0x10, false),
        other => (other, 0, 0x0100, 0, false),
    };
    Defaults { remote, channel, version, hint, automatic }
}

struct Profile {
    target: Target,
    service: Uuid,
    remote: Uuid,
    automatic: bool,
    record: Option<u32>,
    listener: Option<AbortHandle>,
}

/// Canal remis à un programme.
struct Connection {
    device: String,
    service: Uuid,
    target: Target,
    fd: OwnedFd,
}

#[derive(Default)]
pub struct Profiles {
    list: RefCell<Vec<Rc<Profile>>>,
    connections: RefCell<Vec<Rc<Connection>>>,
}

impl Profiles {
    pub async fn register(&self, daemon: &Rc<Daemon>, call: &Call) -> Result<()> {
        let (path, service, options): (OwnedObjectPath, String, HashMap<String, OwnedVariant>) = call.args()?;
        let service: Uuid = service.parse().map_err(|_| Error::invalid_arguments("UUID"))?;
        let options = Options(options);
        let target = Target { owner: call.sender.clone(), path };
        if self.list.borrow().iter().any(|p| p.service == service || p.target == target) {
            return Err(Error::already_exists("profil déjà enregistré"));
        }
        let known = defaults(service);
        let client_only = options.get::<String>("Role").as_deref() == Some("client");
        let channel = options.get::<u16>("Channel").and_then(|c| u8::try_from(c).ok()).unwrap_or(known.channel);
        let confidential = !options.get::<bool>("RequireAuthentication").is_some_and(|required| !required);

        let (mut listener, mut record) = (None, None);
        if !client_only {
            let security = if confidential { Security::Medium } else { Security::Low };
            let (socket, channel) = Socket::rfcomm_listener(channel, security)
                .map_err(|error| Error::failed(format!("canal RFCOMM {channel} : {error}")))?;
            let version = options.get("Version").unwrap_or(known.version);
            let features = options.get("Features").unwrap_or(0);
            let name = options.get::<String>("Name");
            let entry = service_record(service, channel, version, features, name.as_deref());
            record = Some(daemon.sdp.add(daemon, entry, known.hint));
            let me = daemon.clone();
            let task = tokio::task::spawn_local(async move { me.profiles.listen(&me, service, socket).await });
            listener = Some(task.abort_handle());
        }
        let automatic = options.get("AutoConnect").unwrap_or(known.automatic);
        let profile = Profile { target, service, remote: known.remote, automatic, record, listener };
        self.list.borrow_mut().push(Rc::new(profile));
        tracing::info!(%service, client = call.sender, "profil enregistré");
        daemon.bus.watch(&call.sender).await;
        if automatic {
            daemon.adapters().iter().for_each(policy::services_added);
        }
        Ok(())
    }

    pub fn unregister(&self, daemon: &Daemon, call: &Call) -> Result<()> {
        let target = Target { owner: call.sender.clone(), path: call.args()? };
        if self.remove(daemon, |t| *t == target) { Ok(()) } else { Err(Error::does_not_exist("profil inconnu")) }
    }

    pub fn client_left(&self, daemon: &Daemon, client: &str) {
        self.remove(daemon, |target| target.owner == client);
    }

    fn remove(&self, daemon: &Daemon, matches: impl Fn(&Target) -> bool) -> bool {
        let removed: Vec<_> = self.list.borrow_mut().extract_if(.., |p| matches(&p.target)).collect();
        for profile in &removed {
            if let Some(listener) = &profile.listener {
                listener.abort();
            }
            if let Some(record) = profile.record {
                daemon.sdp.remove(daemon, record);
            }
        }
        self.connections.borrow_mut().retain(|c| {
            let doomed = matches(&c.target);
            if doomed {
                Socket::shutdown_fd(&c.fd);
            }
            !doomed
        });
        !removed.is_empty()
    }

    fn by_service(&self, service: Uuid) -> Option<Rc<Profile>> {
        self.list.borrow().iter().find(|p| p.service == service).cloned()
    }

    async fn listen(&self, daemon: &Rc<Daemon>, service: Uuid, listener: Socket) {
        loop {
            let (socket, remote) = match listener.accept_rfcomm().await {
                Ok(accepted) => accepted,
                Err(error) => {
                    tracing::warn!(%error, %service, "connexion RFCOMM perdue");
                    sleep(Duration::from_millis(100)).await;
                    continue;
                }
            };
            let adapter = socket.local_rfcomm().ok().and_then(|local| daemon.adapter_by_addr(local));
            let Some(device) = adapter.and_then(|adapter| adapter.device(remote)) else { continue };
            let me = daemon.clone();
            let owner = device.clone();
            owner.tasks.spawn(async move {
                if !policy::authorize(&device, service).await {
                    return;
                }
                if let Some(profile) = me.profiles.by_service(service)
                    && let Err(error) = me.profiles.hand_over(&device, &profile, socket).await
                {
                    tracing::warn!(addr = %device.addr(), %service, %error, "profil refusé");
                }
            });
        }
    }

    /// Donne la socket au programme qui tient le profil.
    async fn hand_over(&self, device: &Rc<Device>, profile: &Profile, socket: Socket) -> Result<()> {
        let bus = &device.adapter.daemon.bus;
        let failed = |error: std::io::Error| Error::failed(error.to_string());
        let (fd, hangup) = socket.into_parts().map_err(failed)?;
        let theirs = Fd::from(fd.try_clone().map_err(failed)?);
        let connection = Rc::new(Connection {
            device: device.path.clone(),
            service: profile.service,
            target: profile.target.clone(),
            fd,
        });
        // Enregistrée avant l'appel : une seconde tentative simultanée est ainsi écartée.
        self.connections.borrow_mut().push(connection.clone());
        // Portée par le démon : la connexion doit être oubliée même si l'appareil disparaît avant elle.
        let (daemon, watched) = (device.adapter.daemon.clone(), connection.clone());
        device.adapter.daemon.spawn(async move {
            hangup.wait().await;
            daemon.profiles.forget(&watched);
        });
        let known = device.record.borrow().rfcomm.as_ref().and_then(|s| s.get(&profile.remote).copied());
        let mut properties: HashMap<&str, OwnedVariant> = HashMap::new();
        if let Some(RfcommService { version, features, .. }) = known {
            properties.insert("Version", value(version));
            properties.insert("Features", value(features));
        }
        let body = (object_path(&device.path), theirs, properties);
        let reply = bus.call(CALL_TIMEOUT, &profile.target, INTERFACE, "NewConnection", &body).await;
        if let Err(error) = reply {
            // Le témoin de fermeture l'oublie aussitôt.
            Socket::shutdown_fd(&connection.fd);
            return Err(Error::failed(format!("refusé par le programme : {error}")));
        }
        tracing::info!(addr = %device.addr(), service = %profile.service, "profil connecté");
        device.set_resolved(true);
        Ok(())
    }

    fn forget(&self, connection: &Rc<Connection>) {
        self.connections.borrow_mut().retain(|c| !Rc::ptr_eq(c, connection));
    }

    fn is_connected(&self, device: &Device, service: Uuid) -> bool {
        self.connections.borrow().iter().any(|c| c.device == device.path && c.service == service)
    }

    /// Ouvre les profils automatiques que l'appareil propose.
    pub async fn connect_all(&self, device: &Rc<Device>) -> Vec<(Uuid, Result<()>)> {
        let mut wanted: Vec<_> =
            self.list.borrow().iter().filter(|p| p.automatic && device.has_service(p.remote)).cloned().collect();
        // Un casque qui propose HFP et HSP n'a besoin que du premier.
        if wanted.iter().any(|p| p.service == uuid::HANDSFREE_AG) {
            wanted.retain(|p| p.service != uuid::HEADSET_AG);
        }
        let mut results = Vec::new();
        for profile in wanted {
            results.push((profile.service, self.open(device, &profile).await));
        }
        results
    }

    /// Ouvre un profil désigné par le service local ou par celui de l'appareil.
    pub async fn connect(&self, device: &Rc<Device>, service: Uuid) -> Result<()> {
        let profile = self.list.borrow().iter().find(|p| p.remote == service).cloned();
        let profile = profile.or_else(|| self.by_service(service));
        let profile = profile.ok_or_else(|| Error::not_available("aucun programme ne tient ce profil"))?;
        self.open(device, &profile).await
    }

    async fn open(&self, device: &Rc<Device>, profile: &Profile) -> Result<()> {
        if self.is_connected(device, profile.service) {
            return Ok(());
        }
        let service = device.record.borrow().rfcomm.as_ref().and_then(|s| s.get(&profile.remote).copied());
        let service = service.ok_or_else(|| Error::not_available("service absent de l'appareil"))?;
        let open = Socket::rfcomm(device.adapter.addr, device.addr(), service.channel, Security::Medium);
        let result = timeout(CONNECT_TIMEOUT, open).await.unwrap_or_else(|e| Err(e.into()));
        let socket = result.map_err(|e| connection_error(&e))?;
        if self.is_connected(device, profile.service) {
            // L'appareil a été plus rapide : sa connexion suffit.
            return Ok(());
        }
        self.hand_over(device, profile, socket).await
    }

    pub fn disconnect(&self, device: &Rc<Device>, service: Uuid) -> Result<()> {
        let remote = self.list.borrow().iter().find(|p| p.remote == service).map(|p| p.service);
        let connections = self.connections.borrow();
        let found = connections
            .iter()
            .find(|c| c.device == device.path && (c.service == service || Some(c.service) == remote))
            .cloned();
        drop(connections);
        let connection = found.ok_or_else(|| Error::not_connected("profil non connecté"))?;
        let daemon = device.adapter.daemon.clone();
        let path = object_path(&device.path);
        // Le programme ferme lui-même le canal ; à défaut, le démon le coupe.
        device.tasks.spawn(async move {
            let bus: &Bus = &daemon.bus;
            let _ = bus.call(CALL_TIMEOUT, &connection.target, INTERFACE, "RequestDisconnection", &path).await;
            Socket::shutdown_fd(&connection.fd);
        });
        Ok(())
    }
}

fn service_record(service: Uuid, channel: u8, version: u16, features: u16, name: Option<&str>) -> Record {
    let obex = service == uuid::OBEX_PUSH;
    let port = [Element::u8(channel)];
    let mut stack: Vec<(Uuid, &[Element])> = vec![(uuid::L2CAP, &[]), (RFCOMM, &port)];
    if obex {
        stack.push((OBEX, &[]));
    }
    let telephony = [uuid::HANDSFREE, uuid::HANDSFREE_AG, uuid::HEADSET, uuid::HEADSET_AG].contains(&service);
    let classes = if telephony { vec![service, uuid::GENERIC_AUDIO] } else { vec![service] };
    // La norme décrit les deux côtés de HFP et de HSP sous le même identifiant de profil.
    let profile = match service {
        uuid::HANDSFREE_AG => uuid::HANDSFREE,
        uuid::HEADSET_AG => uuid::HEADSET,
        other => other,
    };
    let mut record = RecordBuilder::new(&classes).protocols(&stack).profile(profile, version);
    if telephony {
        // Les codecs large bande ne sont annoncés qu'à cet endroit, dans les cinq bits de poids faible.
        record = record.attribute(attr::FEATURES, Element::u16(features));
    }
    if service == uuid::HANDSFREE_AG {
        const NETWORK: u16 = 0x0301;
        record = record.attribute(NETWORK, Element::u8(1));
    }
    if obex {
        const FORMATS: u16 = 0x0303;
        const ANY: u8 = 0xFF;
        record = record.attribute(FORMATS, Element::Sequence(vec![Element::u8(ANY)]));
    }
    record.name(name.unwrap_or("hdg-bluetooth")).build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handsfree_gateway_record() {
        let record = service_record(uuid::HANDSFREE_AG, 13, 0x0107, 0x20, Some("Hands-Free"));
        assert_eq!(record.protocol_port(RFCOMM), Some(13));
        assert_eq!(record.profile_version(uuid::HANDSFREE), Some(0x0107));
        assert_eq!(record.uint(attr::FEATURES), Some(0x20));
        assert!(record.has_class(uuid::GENERIC_AUDIO));
    }

    #[test]
    fn object_push_record_accepts_any_file() {
        let record = service_record(uuid::OBEX_PUSH, 9, 0x0102, 0, None);
        assert!(record.mentions(OBEX));
        assert_eq!(record.get(0x0303).unwrap().items(), [Element::u8(0xFF)]);
    }
}
