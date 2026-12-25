//! Appareil distant : état, propriétés D-Bus et cycle de vie.

use crate::{
    a2dp,
    adapter::{self, Adapter},
    avrcp, battery,
    bus::{Call, Error, Properties, Result, path as object_path, value},
    daemon, gatt, hid, media, mgmt,
    pairing::Pairing,
    policy,
    store::DeviceRecord,
    sys::socket::Socket,
    tasks::Tasks,
};
use hdg_bluetooth_proto::{
    AddrType, BdAddr, Uuid, class,
    eir::Eir,
    mgmt::{DEVICE_FLAG_REMOTE_WAKEUP, DisconnectReason, FOUND_LEGACY_PAIRING, Status, op, param},
    uuid,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    time::Duration,
};
use tokio::{
    sync::{Mutex, Notify},
    time::{Instant, sleep_until},
};
use zbus::{Message, OwnedObjectPath, OwnedVariant, Variant};

pub const INTERFACE: &str = "org.bluez.Device1";
/// Durée de vie d'un appareil trouvé puis disparu.
const EXPIRY: Duration = Duration::from_secs(30);
/// Variation de signal, en dB, sous laquelle les clients ne sont pas réveillés.
const RSSI_STEP: i16 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bearer {
    BrEdr,
    Le,
}

impl From<AddrType> for Bearer {
    fn from(kind: AddrType) -> Self {
        if kind.is_le() { Self::Le } else { Self::BrEdr }
    }
}

/// Sessions ouvertes avec l'appareil.
#[derive(Default)]
pub struct Sessions {
    pub audio: RefCell<Option<Rc<a2dp::Session>>>,
    pub remote: RefCell<Option<Rc<avrcp::Session>>>,
    pub hid: RefCell<Option<hid::Session>>,
    pub gatt: RefCell<Option<Rc<gatt::Session>>>,
    /// Canal HID de contrôle déjà ouvert par l'appareil, en attente du second.
    pub hid_control: RefCell<Option<Socket>>,
    /// Les canaux HID ouverts par l'appareil sont traités dans l'ordre.
    pub hid_turn: Mutex<()>,
    /// Clavier ou souris LE, conservé entre deux connexions pour ne pas perdre la première touche.
    pub hogp: RefCell<Vec<gatt::Input>>,
}

impl Sessions {
    fn any(&self) -> bool {
        self.audio.borrow().is_some()
            || self.remote.borrow().is_some()
            || self.hid.borrow().is_some()
            || self.gatt.borrow().is_some()
    }
}

pub struct Device {
    pub adapter: Rc<Adapter>,
    pub path: String,
    addr: Cell<BdAddr>,
    pub record: RefCell<DeviceRecord>,
    bredr_up: Cell<bool>,
    le_up: Cell<bool>,
    /// Voulu par l'utilisateur, donc jamais expiré.
    kept: Cell<bool>,
    last_seen: Cell<Instant>,
    expiring: Cell<bool>,
    /// Des essais de reconnexion sont en cours.
    pub reconnecting: Cell<bool>,
    pub pairing: RefCell<Option<Pairing>>,
    pub sessions: Sessions,
    /// Connexions et déconnexions se font une par une.
    pub operation: Mutex<()>,
    /// Une déconnexion est demandée : la connexion en cours doit s'arrêter.
    pub cancel: Notify,
    /// L'appareil est parti pendant l'ouverture de ses services.
    pub left_early: Cell<bool>,
    /// Les liaisons ou l'appairage ont changé.
    pub changed: Notify,
    pub tasks: Tasks,
}

impl Device {
    pub fn new(adapter: &Rc<Adapter>, addr: BdAddr, record: DeviceRecord) -> Rc<Self> {
        Rc::new(Self {
            adapter: adapter.clone(),
            path: format!("{}/dev_{}", adapter.path, addr.path_segment()),
            addr: Cell::new(addr),
            kept: Cell::new(record.bonded() || record.blocked),
            record: RefCell::new(record),
            bredr_up: Cell::default(),
            le_up: Cell::default(),
            last_seen: Cell::new(Instant::now()),
            expiring: Cell::default(),
            reconnecting: Cell::default(),
            pairing: RefCell::default(),
            sessions: Sessions::default(),
            operation: Mutex::default(),
            cancel: Notify::new(),
            left_early: Cell::new(false),
            changed: Notify::new(),
            tasks: Tasks::default(),
        })
    }

    pub fn addr(&self) -> BdAddr {
        self.addr.get()
    }

    pub fn set_addr(&self, addr: BdAddr) {
        self.addr.set(addr);
        self.set("Address", addr.to_string());
    }

    pub fn is_up(&self, bearer: Bearer) -> bool {
        match bearer {
            Bearer::BrEdr => self.bredr_up.get(),
            Bearer::Le => self.le_up.get(),
        }
    }

    pub fn connected(&self) -> bool {
        self.bredr_up.get() || self.le_up.get()
    }

    pub fn bonded(&self) -> bool {
        self.record.borrow().bonded()
    }

    pub fn bonded_on(&self, bearer: Bearer) -> bool {
        self.record.borrow().bonded_on(bearer)
    }

    pub fn has_service(&self, service: Uuid) -> bool {
        self.record.borrow().uuids.contains(&service)
    }

    /// Nom affiché : celui de l'utilisateur, celui de l'appareil, ou son adresse.
    pub fn alias(&self) -> String {
        let record = self.record.borrow();
        record
            .alias
            .clone()
            .or_else(|| record.name.clone())
            .unwrap_or_else(|| self.addr().path_segment().replace('_', "-"))
    }

    /// Adresse à utiliser sur un transport donné.
    pub fn peer(&self, bearer: Bearer) -> (BdAddr, AddrType) {
        let kind = match bearer {
            Bearer::BrEdr => AddrType::BrEdr,
            Bearer::Le => self.record.borrow().le_type().unwrap_or(AddrType::LePublic),
        };
        (self.addr(), kind)
    }

    pub fn is_input(&self) -> bool {
        self.has_service(uuid::HID) || self.has_service(uuid::HOGP)
    }

    fn icon(&self) -> Option<&'static str> {
        let record = self.record.borrow();
        let by_class = record.class.and_then(class::icon_from_class);
        by_class.or_else(|| record.appearance.and_then(class::icon_from_appearance))
    }

    fn wake_allowed(&self) -> bool {
        self.record.borrow().wake.unwrap_or_else(|| self.is_input())
    }

    pub fn note_bearer(&self, kind: AddrType) {
        let mut record = self.record.borrow_mut();
        // Une annonce n'est pas signée : elle ne change pas la nature d'une adresse dont la clé est connue.
        if kind.is_le() && record.bonded_on(Bearer::Le) {
            return;
        }
        match kind {
            AddrType::BrEdr => record.bredr = true,
            AddrType::LePublic => record.le_random = Some(false),
            AddrType::LeRandom => record.le_random = Some(true),
        }
    }

    pub fn publish(self: &Rc<Self>) {
        let mut properties = Properties::from([
            ("Address", value(self.addr().to_string())),
            ("Adapter", value(object_path(&self.adapter.path))),
            ("Connected", value(self.connected())),
            ("ServicesResolved", value(false)),
            ("LegacyPairing", value(false)),
        ]);
        properties.extend(self.descriptive().into_iter().filter_map(|(name, v)| Some((name, v?))));
        self.adapter.daemon.bus.add(&self.path, INTERFACE, properties);
        self.expire_later();
    }

    /// Propriétés tirées des données conservées.
    fn descriptive(&self) -> Vec<(&'static str, Option<OwnedVariant>)> {
        let bonded = self.bonded();
        let kind = self.peer(if self.record.borrow().bredr { Bearer::BrEdr } else { Bearer::Le }).1;
        let record = self.record.borrow();
        vec![
            ("AddressType", Some(value(kind.as_str()))),
            ("Name", record.name.as_deref().map(value)),
            ("Alias", Some(value(self.alias()))),
            ("Class", record.class.map(value)),
            ("Appearance", record.appearance.map(value)),
            ("Icon", self.icon().map(value)),
            ("Paired", Some(value(bonded))),
            ("Bonded", Some(value(bonded))),
            ("Trusted", Some(value(record.trusted))),
            ("Blocked", Some(value(record.blocked))),
            ("WakeAllowed", self.is_input().then(|| value(self.wake_allowed()))),
            ("UUIDs", Some(value(record.uuids.iter().map(ToString::to_string).collect::<Vec<_>>()))),
            ("Modalias", record.product.map(|p| value(p.modalias()))),
        ]
    }

    /// Signale les changements des données conservées et les enregistre si l'appareil est appairé.
    pub fn record_changed(&self) {
        self.adapter.daemon.bus.update(&self.path, INTERFACE, self.descriptive());
        self.save();
    }

    pub fn save(&self) {
        let record = self.record.borrow();
        if !record.bonded() && !record.blocked {
            return;
        }
        if let Err(error) = self.adapter.store.save_device(self.addr(), &record) {
            tracing::error!(addr = %self.addr(), %error, "appareil non enregistré");
        }
    }

    fn set<'a>(&self, name: &'static str, v: impl Into<Variant<'a>>) {
        self.adapter.daemon.bus.set(&self.path, INTERFACE, name, v);
    }

    pub fn set_resolved(&self, resolved: bool) {
        self.set("ServicesResolved", resolved);
    }

    /// Ajoute les services encore inconnus. Rend vrai s'il y en avait.
    pub fn add_uuids(&self, uuids: impl IntoIterator<Item = Uuid>) -> bool {
        let mut record = self.record.borrow_mut();
        let known = record.uuids.len();
        for uuid in uuids {
            if !record.uuids.contains(&uuid) {
                record.uuids.push(uuid);
            }
        }
        let changed = record.uuids.len() != known;
        if changed {
            record.uuids.sort_unstable();
        }
        changed
    }

    pub fn on_found(self: &Rc<Self>, kind: AddrType, rssi: i8, flags: u32, eir: Eir, listed: bool) {
        self.last_seen.set(Instant::now());
        self.note_bearer(kind);
        self.learn(&eir);
        let bus = &self.adapter.daemon.bus;
        // Hors recherche, l'annonce d'un appareil connu ne réveille aucun client.
        if listed {
            // 127 signifie « inconnu ».
            if rssi != 127 {
                bus.update_if(&self.path, INTERFACE, "RSSI", |old: Option<i16>| {
                    let new = i16::from(rssi);
                    old.is_none_or(|old| old.abs_diff(new) >= RSSI_STEP as u16).then_some(new)
                });
            }
            self.set("LegacyPairing", flags & FOUND_LEGACY_PAIRING != 0);
            // Ces données changent parfois plusieurs fois par seconde : seule la première version est publiée.
            if !eir.manufacturer.is_empty() {
                let data: HashMap<u16, OwnedVariant> =
                    eir.manufacturer.into_iter().map(|(id, data)| (id, value(data))).collect();
                bus.update_if(&self.path, INTERFACE, "ManufacturerData", |old: Option<OwnedVariant>| {
                    old.is_none().then_some(data)
                });
            }
        }
        self.expire_later();
    }

    /// Retient ce qu'une annonce apprend de l'appareil.
    fn learn(&self, eir: &Eir) {
        // Une annonce arrive plusieurs fois par seconde et n'apprend presque jamais rien : la comparer sans copie.
        let changed = {
            let mut record = self.record.borrow_mut();
            let mut changed = false;
            // Un nom abrégé ne remplace pas un nom complet.
            if let Some(name) = &eir.name
                && (eir.name_complete || record.name.is_none())
                && record.name.as_ref() != Some(name)
            {
                record.name = Some(name.clone());
                changed = true;
            }
            let class = eir.class.filter(|c| *c != 0).or(record.class);
            changed |= std::mem::replace(&mut record.class, class) != class;
            let appearance = eir.appearance.or(record.appearance);
            changed |= std::mem::replace(&mut record.appearance, appearance) != appearance;
            changed
        };
        if self.add_uuids(eir.uuids.iter().copied()) || changed {
            self.record_changed();
        }
    }

    pub fn forget_rssi(&self) {
        self.adapter.daemon.bus.update(&self.path, INTERFACE, [("RSSI", None)]);
    }

    pub fn set_kept(self: &Rc<Self>, kept: bool) {
        self.kept.set(kept);
        self.expire_later();
    }

    /// Un appareil ni appairé ni connecté disparaît quand il n'est plus à portée.
    fn expire_later(self: &Rc<Self>) {
        let temporary = |d: &Self| !d.kept.get() && !d.connected() && d.pairing.borrow().is_none();
        if self.expiring.get() || !temporary(self) {
            return;
        }
        self.expiring.set(true);
        let me = self.clone();
        // Portée par l'adaptateur : la tâche retire l'appareil, dont les propres tâches sont alors annulées.
        self.adapter.tasks.spawn(async move {
            loop {
                let deadline = me.last_seen.get() + EXPIRY;
                if Instant::now() >= deadline {
                    break;
                }
                sleep_until(deadline).await;
            }
            me.expiring.set(false);
            let current = me.adapter.device(me.addr()).is_some_and(|d| Rc::ptr_eq(&d, &me));
            if current && temporary(&me) {
                me.adapter.drop_device(&me);
            }
        });
    }

    pub fn on_connected(self: &Rc<Self>, kind: AddrType, flags: u32, eir: &[u8]) {
        /// Drapeau : la machine est à l'origine de la connexion.
        const INITIATED: u32 = 1 << 3;
        tracing::info!(addr = %self.addr(), ?kind, "connecté");
        self.note_bearer(kind);
        self.learn(&Eir::parse(eir));
        self.set_link(kind.into(), true);
        if self.bonded() {
            self.record.borrow_mut().reconnect = true;
            self.record_changed();
        }
        let ours = flags & INITIATED != 0;
        let left_early = self.left_early.take();
        if ours && left_early {
            // Un canal demandé juste avant l'annonce de son départ l'a rappelé malgré lui.
            let me = self.clone();
            self.tasks.spawn(async move { me.disconnect_quietly().await });
        } else if kind == AddrType::BrEdr && !ours {
            policy::incoming(self);
        }
    }

    fn set_link(&self, bearer: Bearer, up: bool) {
        match bearer {
            Bearer::BrEdr => self.bredr_up.set(up),
            Bearer::Le => self.le_up.set(up),
        }
        self.last_seen.set(Instant::now());
        self.set("Connected", self.connected());
        self.changed.notify_waiters();
    }

    pub fn on_disconnected(self: &Rc<Self>, kind: AddrType, reason: DisconnectReason) {
        tracing::info!(addr = %self.addr(), ?kind, ?reason, "déconnecté");
        // Il est parti pendant l'ouverture de ses services : poursuivre le rappellerait aussitôt.
        if reason == DisconnectReason::Remote && self.sessions.any() {
            self.cancel.notify_waiters();
            // En LE, c'est toujours la machine qui rétablit la liaison : le retour de l'appareil est légitime.
            self.left_early.set(kind == AddrType::BrEdr);
        }
        self.close_sessions(kind.into());
        self.set_link(kind.into(), false);
        if !self.connected() {
            self.set_resolved(false);
            self.end_pairing();
            // L'appareil ou l'utilisateur est parti de lui-même : ne pas insister.
            if reason == DisconnectReason::Remote && !self.adapter.closing.get() {
                self.set_reconnect(false);
            }
        }
        if reason == DisconnectReason::Timeout {
            policy::link_lost(self);
        }
        self.expire_later();
    }

    /// Toutes les liaisons sont tombées avec l'adaptateur.
    pub fn links_lost(self: &Rc<Self>) {
        for bearer in [Bearer::BrEdr, Bearer::Le] {
            if self.is_up(bearer) {
                self.close_sessions(bearer);
                self.set_link(bearer, false);
            }
        }
        self.set_resolved(false);
        self.end_pairing();
        self.expire_later();
    }

    pub fn set_reconnect(&self, reconnect: bool) {
        let changed = self.record.borrow().reconnect != reconnect;
        if changed {
            self.record.borrow_mut().reconnect = reconnect;
            self.save();
        }
    }

    pub fn close_sessions(&self, bearer: Bearer) {
        match bearer {
            Bearer::BrEdr => {
                let audio = self.sessions.audio.take();
                if let Some(audio) = audio {
                    audio.close();
                }
                let remote = self.sessions.remote.take();
                if let Some(remote) = remote {
                    remote.close();
                }
                self.sessions.hid_control.take();
                self.sessions.hid.take();
            }
            Bearer::Le => {
                let gatt = self.sessions.gatt.take();
                if let Some(gatt) = gatt {
                    gatt.close();
                }
            }
        }
    }

    /// Transmet au noyau ce qu'il doit savoir de l'appareil, hors clés.
    pub async fn sync_with_kernel(&self) {
        let (bredr, le, blocked) = {
            let record = self.record.borrow();
            (record.bredr, record.le_type(), record.blocked)
        };
        // 1 : accepter ses connexions ; 2 : se connecter dès qu'il s'annonce.
        let bearers = [bredr.then_some((AddrType::BrEdr, 1)), le.map(|kind| (kind, 2))];
        for (kind, action) in bearers.into_iter().flatten() {
            let peer = (self.addr(), kind);
            let mut result = if blocked {
                self.adapter.command(op::BLOCK_DEVICE, &param::address(peer)).await
            } else if self.bonded_on(kind.into()) {
                self.adapter.command(op::ADD_DEVICE, &param::address_with(peer, &[action])).await
            } else {
                continue;
            };
            // Adaptateur éteint, le noyau retient l'appareil mais annonce un échec : il ne peut pas encore le guetter.
            if !self.adapter.powered() && matches!(result, Err(mgmt::Error::Status(Status::FAILED))) {
                result = Ok(vec![]);
            }
            if let Err(error) = result {
                tracing::warn!(addr = %self.addr(), %error, "appareil refusé par le noyau");
            } else if !blocked && self.is_input() {
                let flags = if self.wake_allowed() { DEVICE_FLAG_REMOTE_WAKEUP } else { 0 };
                let params = param::address_with(peer, &flags.to_le_bytes());
                // Refusé par les contrôleurs qui ne savent pas réveiller la machine : sans gravité.
                let _ = self.adapter.command(op::SET_DEVICE_FLAGS, &params).await;
            }
        }
    }

    pub fn dispose(self: &Rc<Self>) {
        self.end_pairing();
        self.close_sessions(Bearer::BrEdr);
        self.close_sessions(Bearer::Le);
        self.sessions.hogp.take();
        self.cancel.notify_waiters();
        self.adapter.daemon.bus.remove(&self.path);
        self.tasks.abort_all();
    }

    pub async fn handle(self: &Rc<Self>, call: &Call) -> Result<Message> {
        if call.path != self.path {
            return media::handle_object(self, call).await;
        }
        match (call.interface.as_str(), call.member.as_str()) {
            ("org.freedesktop.DBus.Properties", "Set") => {
                let (interface, name, v): (String, String, OwnedVariant) = call.args()?;
                if interface != INTERFACE {
                    return Err(Error::read_only("propriété en lecture seule"));
                }
                self.set_property(&name, v).await?;
            }
            (INTERFACE, "Connect") => self.connect().await?,
            (INTERFACE, "Disconnect") => self.disconnect().await?,
            (INTERFACE, "Pair") => self.pair(&call.sender).await?,
            (INTERFACE, "CancelPairing") => self.cancel_pairing().await?,
            (INTERFACE, "ConnectProfile") => {
                let service: Uuid = call.args::<String>()?.parse().map_err(|_| Error::invalid_arguments("UUID"))?;
                self.connect_profile(service).await?;
            }
            (INTERFACE, "DisconnectProfile") => {
                let service: Uuid = call.args::<String>()?.parse().map_err(|_| Error::invalid_arguments("UUID"))?;
                self.disconnect_profile(service)?;
            }
            _ => return Err(daemon::unknown(call)),
        }
        call.reply(&())
    }

    async fn set_property(self: &Rc<Self>, name: &str, v: OwnedVariant) -> Result<()> {
        let invalid = || Error::invalid_arguments(format!("valeur invalide pour {name}"));
        match name {
            "Alias" => {
                let alias: String = v.try_into().map_err(|_| invalid())?;
                self.record.borrow_mut().alias = Some(alias.trim().to_owned()).filter(|a| !a.is_empty());
                self.record_changed();
            }
            "Trusted" => {
                self.record.borrow_mut().trusted = v.try_into().map_err(|_| invalid())?;
                self.record_changed();
            }
            "WakeAllowed" => {
                self.record.borrow_mut().wake = Some(v.try_into().map_err(|_| invalid())?);
                self.record_changed();
                self.sync_with_kernel().await;
            }
            "Blocked" => self.set_blocked(v.try_into().map_err(|_| invalid())?).await?,
            _ => return Err(Error::read_only(format!("{name} est en lecture seule"))),
        }
        Ok(())
    }

    async fn set_blocked(self: &Rc<Self>, blocked: bool) -> Result<()> {
        if self.record.borrow().blocked == blocked {
            return Ok(());
        }
        if blocked {
            self.disconnect_quietly().await;
        }
        self.record.borrow_mut().blocked = blocked;
        if !blocked {
            for bearer in [Bearer::BrEdr, Bearer::Le] {
                let _ = self.adapter.command(op::UNBLOCK_DEVICE, &param::address(self.peer(bearer))).await;
            }
        }
        self.sync_with_kernel().await;
        self.record_changed();
        if !blocked && !self.bonded() {
            // Plus rien à retenir de cet appareil.
            let _ = self.adapter.store.remove_device(self.addr());
        }
        self.set_kept(blocked || self.bonded());
        Ok(())
    }

    /// Niveau de batterie connu du démon.
    pub fn set_battery(&self, percentage: u8, source: &'static str) {
        battery::publish(&self.adapter.daemon, &self.path, percentage, source);
    }

    pub fn object_path(&self) -> OwnedObjectPath {
        object_path(&self.path)
    }

    pub fn adapter_name(&self) -> String {
        adapter::host_name()
    }
}
