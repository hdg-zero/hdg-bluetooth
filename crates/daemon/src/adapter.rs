//! Adaptateur Bluetooth : mise en service, réglages et inventaire des appareils.

use crate::{
    battery,
    bus::{self, Call, Error, Properties, Result, value},
    daemon::{self, Daemon},
    device::Device,
    discovery::Discovery,
    import,
    media::{self, Endpoints},
    mgmt, policy,
    store::{AdapterConfig, DeviceRecord, Store},
    sys::rfkill,
    tasks::Tasks,
};
use anyhow::Context;
use hdg_bluetooth_proto::{
    AddrType, BdAddr, Uuid,
    mgmt::{ControllerInfo, Event, Status, op, param, setting},
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    time::Duration,
};
use tokio::{sync::Mutex, time::sleep};
use zbus::{Message, OwnedObjectPath, OwnedVariant};

pub const INTERFACE: &str = "org.bluez.Adapter1";
const ALL: (BdAddr, AddrType) = (BdAddr::ANY, AddrType::BrEdr);
/// Identité annoncée : celle de la pile Bluetooth de Linux, que certains appareils reconnaissent.
pub const PRODUCT: [u16; 4] = [0x0002, 0x1D6B, 0x0246, 0x0558];
const MODALIAS: &str = "usb:v1D6Bp0246d0558";
/// Commande `Read Local OOB Data` : sans effet, elle oblige le contrôleur à répondre.
const PROBE: u16 = 0x0020;

pub struct Adapter {
    pub daemon: Rc<Daemon>,
    pub index: u16,
    pub path: String,
    pub addr: BdAddr,
    supported: u32,
    settings: Cell<u32>,
    config: RefCell<AdapterConfig>,
    pub store: Store,
    devices: RefCell<HashMap<BdAddr, Rc<Device>>>,
    pub discovery: Discovery,
    pub endpoints: Endpoints,
    /// Les changements d'état de l'adaptateur se font un par un.
    changes: Mutex<()>,
    /// L'extinction est en cours : les appareils partent parce qu'on les coupe, pas parce qu'ils le veulent.
    pub closing: Cell<bool>,
    /// Les réglages de départ sont faits : le contrôleur peut être allumé.
    configured: Cell<bool>,
    /// Une passe de [`policy::services_added`] est prévue.
    pub completing: Cell<bool>,
    pub tasks: Tasks,
}

impl Adapter {
    /// Met un contrôleur en service.
    pub async fn start(daemon: &Rc<Daemon>, index: u16) -> anyhow::Result<()> {
        let info = daemon.mgmt.call(index, op::READ_INFO, &[]).await.context("lecture du contrôleur")?;
        let info = ControllerInfo::parse(&info)?;
        anyhow::ensure!(info.addr != BdAddr::ANY, "contrôleur sans adresse");

        let store = Store::new(&daemon.options.state_dir, info.addr);
        let (config, records) = load(&store, daemon, info.addr);
        let path = format!("{}/hci{index}", daemon::ROOT);
        let adapter = Rc::new(Self {
            daemon: daemon.clone(),
            index,
            path,
            addr: info.addr,
            supported: info.supported,
            settings: Cell::new(info.current),
            config: RefCell::new(config),
            store,
            devices: RefCell::default(),
            discovery: Discovery::default(),
            endpoints: Endpoints::default(),
            changes: Mutex::default(),
            closing: Cell::default(),
            configured: Cell::default(),
            completing: Cell::default(),
            tasks: Tasks::default(),
        });
        daemon.register(adapter.clone());
        adapter.publish(&info);
        for (addr, record) in records {
            let device = Device::new(&adapter, addr, record);
            adapter.devices.borrow_mut().insert(addr, device.clone());
            device.publish();
        }
        tracing::info!(index, addr = %info.addr, devices = adapter.devices.borrow().len(), "contrôleur pris en charge");

        adapter.configure().await?;
        let me = adapter.clone();
        adapter.tasks.spawn(async move { me.run_discovery().await });
        adapter.configured.set(true);
        adapter.restore_power().await;
        Ok(())
    }

    /// Allume le contrôleur si l'utilisateur l'avait laissé allumé.
    pub async fn restore_power(&self) {
        let wanted = self.daemon.options.auto_power && self.config.borrow().powered;
        if wanted
            && self.configured.get()
            && let Err(error) = self.power(true, false).await
        {
            // Mode avion : le contrôleur s'allumera quand l'utilisateur le quittera.
            if error.is(Status::RFKILLED) {
                tracing::info!(index = self.index, "radio coupée, contrôleur laissé éteint");
            } else {
                tracing::error!(index = self.index, %error, "mise sous tension impossible");
            }
        }
    }

    fn publish(&self, info: &ControllerInfo) {
        let bus = &self.daemon.bus;
        let mut properties = Properties::from([
            ("Address", value(self.addr.to_string())),
            ("AddressType", value("public")),
            ("Name", value(self.name())),
            ("Alias", value(self.name())),
            ("Class", value(info.class)),
            ("DiscoverableTimeout", value(self.config.borrow().discoverable_timeout)),
            ("PairableTimeout", value(0u32)),
            ("Discovering", value(false)),
            ("UUIDs", value(self.daemon.sdp.uuids())),
            ("Modalias", value(MODALIAS)),
            ("Roles", value(vec!["central"])),
            ("Manufacturer", value(info.manufacturer)),
            ("Version", value(info.version)),
        ]);
        properties.extend(self.state().into_iter().filter_map(|(name, v)| Some((name, v?))));
        bus.add(&self.path, INTERFACE, properties);
        bus.add(&self.path, media::MEDIA, Endpoints::properties());
        bus.add(&self.path, battery::MANAGER, Properties::new());
    }

    /// Propriétés tirées des réglages du noyau.
    fn state(&self) -> [(&'static str, Option<OwnedVariant>); 5] {
        let powered = self.powered();
        [
            ("Powered", Some(value(powered))),
            ("PowerState", Some(value(if powered { "on" } else { "off" }))),
            ("Discoverable", Some(value(self.has(setting::DISCOVERABLE)))),
            ("Connectable", Some(value(self.has(setting::CONNECTABLE)))),
            ("Pairable", Some(value(self.has(setting::BONDABLE)))),
        ]
    }

    fn has(&self, setting: u32) -> bool {
        self.settings.get() & setting != 0
    }

    pub fn powered(&self) -> bool {
        self.has(setting::POWERED)
    }

    pub fn name(&self) -> String {
        self.config.borrow().alias.clone().unwrap_or_else(host_name)
    }

    fn save_config(&self) {
        if let Err(error) = self.store.save_adapter(&self.config.borrow()) {
            tracing::error!(%error, "réglages de l'adaptateur non enregistrés");
        }
    }

    /// Commande adressée à ce contrôleur. Une absence de réponse déclenche sa réinitialisation.
    pub async fn command(&self, opcode: u16, params: &[u8]) -> std::result::Result<Vec<u8>, mgmt::Error> {
        let result = self.daemon.mgmt.call(self.index, opcode, params).await;
        if matches!(result, Err(mgmt::Error::Timeout)) {
            tracing::error!(index = self.index, opcode, "le contrôleur ne répond plus");
            self.daemon.recover(self.index);
        }
        result
    }

    /// Commande dont l'échec est sans gravité.
    async fn try_command(&self, opcode: u16, params: &[u8]) {
        /// Le noyau refuse certains réglages tant qu'il en applique un autre.
        const BUSY_DELAY: Duration = Duration::from_millis(200);
        for attempt in 1.. {
            match self.command(opcode, params).await {
                Err(error) if error.is(Status::BUSY) && attempt < 10 => sleep(BUSY_DELAY).await,
                Err(error) => {
                    let opcode = format!("{opcode:#06x}");
                    return tracing::warn!(index = self.index, opcode, %error, "commande refusée");
                }
                Ok(_) => return,
            }
        }
    }

    /// Change un réglage. Le noyau rend les nouveaux réglages dans sa réponse, sans événement.
    async fn set(&self, opcode: u16, params: &[u8]) -> std::result::Result<(), mgmt::Error> {
        let reply = self.command(opcode, params).await?;
        if let Some(settings) = reply.first_chunk() {
            self.apply(u32::from_le_bytes(*settings));
        }
        Ok(())
    }

    async fn configure(&self) -> anyhow::Result<()> {
        // Connexions et réglages laissés par un démon précédent : on repart d'un état connu.
        if self.powered() {
            self.set(op::SET_POWERED, &[0]).await.context("mise hors tension initiale")?;
        }
        for (bit, opcode) in [
            (setting::LE, op::SET_LE),
            (setting::BREDR, op::SET_BREDR),
            (setting::SSP, op::SET_SSP),
            (setting::SECURE_CONN, op::SET_SECURE_CONN),
            (setting::BONDABLE, op::SET_BONDABLE),
            (setting::WIDEBAND_SPEECH, op::SET_WIDEBAND_SPEECH),
        ] {
            if self.supported & bit != 0
                && !self.has(bit)
                && let Err(error) = self.set(opcode, &[1]).await
            {
                tracing::warn!(index = self.index, opcode = format!("{opcode:#06x}"), %error, "réglage refusé");
            }
        }
        // Le contrôleur n'accepte que les appareils connus, sauf quand l'utilisateur le rend visible.
        if self.has(setting::CONNECTABLE) {
            self.try_command(op::SET_CONNECTABLE, &[0]).await;
        }
        self.try_command(op::SET_LOCAL_NAME, &param::local_name(&self.name())).await;
        self.try_command(op::SET_DEV_CLASS, &device_class()).await;
        let [source, vendor, product, version] = PRODUCT;
        self.try_command(op::SET_DEVICE_ID, &param::device_id(source, vendor, product, version)).await;
        self.try_command(op::REMOVE_UUID, &param::uuid(Uuid(0), None)).await;
        for (uuid, hint) in self.daemon.sdp.services() {
            self.try_command(op::ADD_UUID, &param::uuid(uuid, Some(hint))).await;
        }
        self.try_command(op::SET_IO_CAPABILITY, &[self.daemon.agents.capability() as u8]).await;
        self.load_keys().await;
        self.try_command(op::REMOVE_DEVICE, &param::address(ALL)).await;
        for device in self.devices() {
            device.sync_with_kernel().await;
        }
        Ok(())
    }

    async fn load_keys(&self) {
        let (mut links, mut long_term, mut identities, mut params) = (vec![], vec![], vec![], vec![]);
        for device in self.devices() {
            let keys = device.record.borrow().kernel_keys(device.addr());
            links.extend(keys.link);
            long_term.extend(keys.long_term);
            identities.extend(keys.identity);
            params.extend(keys.conn_param);
        }
        if self.supported & setting::BREDR != 0 {
            self.try_command(op::LOAD_LINK_KEYS, &param::link_keys(&links)).await;
        }
        if self.supported & setting::LE != 0 {
            self.try_command(op::LOAD_LONG_TERM_KEYS, &param::long_term_keys(&long_term)).await;
            self.try_command(op::LOAD_IRKS, &param::identity_keys(&identities)).await;
            self.try_command(op::LOAD_CONN_PARAM, &param::conn_params(&params)).await;
        }
    }

    /// Prend acte des réglages du noyau.
    fn apply(&self, settings: u32) {
        let was_powered = self.powered();
        self.settings.set(settings);
        self.daemon.bus.update(&self.path, INTERFACE, self.state());
        if was_powered != self.powered() {
            tracing::info!(index = self.index, powered = self.powered(), "alimentation");
            if self.powered() {
                policy::powered_on(self);
            } else {
                self.discovery.reset();
                self.publish_discovering();
                self.devices().iter().for_each(|device| device.links_lost());
            }
            self.discovery.changed();
        }
        // L'adaptateur n'est joignable par des inconnus que tant qu'il est visible.
        if self.powered() && self.has(setting::CONNECTABLE) && !self.has(setting::DISCOVERABLE) {
            let Some(me) = self.daemon.adapter(self.index) else { return };
            self.tasks.spawn(async move {
                let _turn = me.changes.lock().await;
                if me.has(setting::CONNECTABLE) && !me.has(setting::DISCOVERABLE) {
                    let _ = me.set(op::SET_CONNECTABLE, &[0]).await;
                }
            });
        }
    }

    /// Allume ou éteint le contrôleur. `unblock` lève aussi le mode avion : seul l'utilisateur en décide.
    async fn power(&self, on: bool, unblock: bool) -> std::result::Result<(), mgmt::Error> {
        let _turn = self.changes.lock().await;
        if self.powered() == on {
            return Ok(());
        }
        self.closing.set(!on);
        let result = self.set(op::SET_POWERED, &[on.into()]).await;
        self.closing.set(false);
        match result {
            Err(error) if unblock && error.is(Status::RFKILLED) => {
                match rfkill::unblock(self.index) {
                    Ok(true) => {}
                    Ok(false) => {
                        tracing::warn!(index = self.index, "radio coupée par un interrupteur physique");
                        return Err(error);
                    }
                    Err(io) => {
                        tracing::warn!(index = self.index, error = %io, "rfkill");
                        return Err(error);
                    }
                }
                self.set(op::SET_POWERED, &[1]).await
            }
            result => result,
        }
    }

    async fn set_discoverable(&self, on: bool) -> std::result::Result<(), mgmt::Error> {
        let _turn = self.changes.lock().await;
        if !on {
            return self.set(op::SET_DISCOVERABLE, &[0, 0, 0]).await;
        }
        if !self.has(setting::CONNECTABLE) {
            let reply = self.command(op::SET_CONNECTABLE, &[1]).await?;
            // Sans passer par `apply`, qui refermerait aussitôt l'accès.
            if let Some(settings) = reply.first_chunk() {
                self.settings.set(u32::from_le_bytes(*settings));
            }
        }
        let timeout = u16::try_from(self.config.borrow().discoverable_timeout).unwrap_or(u16::MAX);
        let [low, high] = timeout.to_le_bytes();
        self.set(op::SET_DISCOVERABLE, &[1, low, high]).await
    }

    pub fn update_capability(&self) {
        let Some(me) = self.daemon.adapter(self.index) else { return };
        self.tasks.spawn(async move {
            me.try_command(op::SET_IO_CAPABILITY, &[me.daemon.agents.capability() as u8]).await;
        });
    }

    /// Un service local apparaît ou disparaît.
    pub fn service_changed(&self, uuid: Uuid, hint: Option<u8>) {
        self.daemon.bus.set(&self.path, INTERFACE, "UUIDs", self.daemon.sdp.uuids());
        let Some(me) = self.daemon.adapter(self.index) else { return };
        self.tasks.spawn(async move {
            // Chacun son tour : un retrait suivi d'un ajout doit atteindre le noyau dans cet ordre.
            let _turn = me.changes.lock().await;
            let opcode = if hint.is_some() { op::ADD_UUID } else { op::REMOVE_UUID };
            me.try_command(opcode, &param::uuid(uuid, hint)).await;
        });
    }

    pub fn devices(&self) -> Vec<Rc<Device>> {
        self.devices.borrow().values().cloned().collect()
    }

    pub fn device(&self, addr: BdAddr) -> Option<Rc<Device>> {
        self.devices.borrow().get(&addr).cloned()
    }

    pub fn device_at(&self, path: &str) -> Option<Rc<Device>> {
        let is_at = |device: &Rc<Device>| {
            path.strip_prefix(device.path.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        self.devices.borrow().values().find(|device| is_at(device)).cloned()
    }

    /// Rend l'appareil, créé au besoin.
    pub fn device_or_new(self: &Rc<Self>, addr: BdAddr, kind: AddrType) -> Rc<Device> {
        if let Some(device) = self.device(addr) {
            return device;
        }
        let device = Device::new(self, addr, DeviceRecord::default());
        device.note_bearer(kind);
        self.devices.borrow_mut().insert(addr, device.clone());
        device.publish();
        device
    }

    /// L'identité stable d'un appareil LE remplace son adresse temporaire.
    pub fn rename_device(&self, device: &Rc<Device>, identity: BdAddr) {
        let old = device.addr();
        if old == identity {
            return;
        }
        let mut devices = self.devices.borrow_mut();
        devices.remove(&old);
        let replaced = devices.insert(identity, device.clone());
        drop(devices);
        // L'appareil était déjà connu sous son identité : l'ancien objet disparaît.
        if let Some(replaced) = replaced {
            replaced.dispose();
        }
        device.set_addr(identity);
    }

    /// Oublie un appareil : clés, réglages et objet D-Bus.
    pub async fn remove_device(&self, device: &Rc<Device>) {
        device.set_kept(false);
        device.disconnect_quietly().await;
        let addr = device.addr();
        let (bredr, le) = {
            let record = device.record.borrow();
            (record.bredr, record.le_type())
        };
        for peer in [bredr.then_some((addr, AddrType::BrEdr)), le.map(|kind| (addr, kind))].into_iter().flatten() {
            // Le troisième paramètre demande au noyau de couper aussi la liaison.
            match self.command(op::UNPAIR_DEVICE, &param::address_with(peer, &[1])).await {
                Err(error) if !error.is(Status::NOT_PAIRED) => tracing::debug!(%addr, %error, "oubli"),
                _ => {}
            }
            let _ = self.command(op::REMOVE_DEVICE, &param::address(peer)).await;
        }
        self.drop_device(device);
        if let Err(error) = self.store.remove_device(addr) {
            tracing::error!(%addr, %error, "fichier de l'appareil non supprimé");
        }
    }

    /// Retire l'objet sans toucher au noyau ni au disque.
    pub fn drop_device(&self, device: &Rc<Device>) {
        self.devices.borrow_mut().remove(&device.addr());
        device.dispose();
    }

    pub fn dispose(&self) {
        let devices: Vec<_> = self.devices.borrow_mut().drain().map(|(_, device)| device).collect();
        devices.iter().for_each(|device| device.dispose());
        self.endpoints.clear(&self.daemon);
        self.daemon.bus.remove(&self.path);
        self.tasks.abort_all();
    }

    /// Fin du démon : les appareils à reconnecter sont déjà notés, il reste à couper proprement les liaisons.
    pub async fn shutdown(&self) {
        if self.powered() {
            let limit = Duration::from_secs(5);
            self.closing.set(true);
            let _ = self.daemon.mgmt.call_within(limit, self.index, op::SET_POWERED, &[0]).await;
        }
    }

    pub fn client_left(&self, client: &str) {
        self.discovery.forget_client(client);
        self.publish_discovering();
        media::client_left(self, client);
    }

    pub fn on_event(self: &Rc<Self>, event: Event) {
        match event {
            Event::NewSettings(settings) => self.apply(settings),
            Event::ClassChanged(class) => self.daemon.bus.set(&self.path, INTERFACE, "Class", class),
            Event::NameChanged(name) => self.daemon.bus.set(&self.path, INTERFACE, "Name", name),
            Event::Found { peer, rssi, flags, eir } => self.on_found(peer, rssi, flags, &eir),
            Event::Discovering { active, .. } => self.discovery.set_active(active),
            Event::Connected { peer, flags, eir } => {
                self.device_or_new(peer.0, peer.1).on_connected(peer.1, flags, &eir);
            }
            Event::Disconnected { peer, reason } => {
                if let Some(device) = self.device(peer.0) {
                    device.on_disconnected(peer.1, reason);
                }
            }
            Event::Suspend => tracing::info!(index = self.index, "mise en veille"),
            Event::Resume => self.on_resume(),
            Event::ControllerError(code) => {
                tracing::error!(index = self.index, code, "erreur matérielle du contrôleur");
                self.probe(Duration::from_secs(3));
            }
            event => self.on_pairing_event(event),
        }
    }

    fn on_resume(&self) {
        tracing::info!(index = self.index, "sortie de veille");
        self.probe(Duration::from_secs(2));
        policy::powered_on(self);
    }

    /// Vérifie, après un délai, que le contrôleur répond encore.
    fn probe(&self, delay: Duration) {
        let Some(me) = self.daemon.adapter(self.index) else { return };
        self.tasks.spawn(async move {
            sleep(delay).await;
            if !me.powered() {
                return;
            }
            match me.command(PROBE, &[]).await {
                // 0x03 : la commande est partie, mais le contrôleur n'a rien répondu d'utile.
                Err(error) if error.is(Status(0x03)) || error.is(Status::TIMEOUT) => {
                    tracing::error!(index = me.index, %error, "contrôleur figé");
                    me.daemon.recover(me.index);
                }
                _ => {}
            }
        });
    }

    pub async fn handle(self: &Rc<Self>, call: &Call) -> Result<Message> {
        if call.path != self.path {
            let device = self.device_at(&call.path).ok_or_else(|| Error::unknown_object("appareil inconnu"))?;
            return device.handle(call).await;
        }
        match (call.interface.as_str(), call.member.as_str()) {
            ("org.freedesktop.DBus.Properties", "Set") => {
                let (interface, name, v): (String, String, OwnedVariant) = call.args()?;
                if interface != INTERFACE {
                    return Err(Error::read_only("propriété en lecture seule"));
                }
                self.set_property(&name, v).await?;
            }
            (INTERFACE, "StartDiscovery") => {
                if !self.powered() {
                    return Err(Error::not_ready("adaptateur éteint"));
                }
                self.discovery.add_client(&call.sender)?;
                self.publish_discovering();
                self.daemon.bus.watch(&call.sender).await;
            }
            (INTERFACE, "StopDiscovery") => {
                if !self.discovery.remove_client(&call.sender) {
                    return Err(Error::failed("aucune recherche en cours"));
                }
                self.publish_discovering();
            }
            (INTERFACE, "SetDiscoveryFilter") => {
                let filter: HashMap<String, OwnedVariant> = call.args()?;
                self.discovery.set_filter(&call.sender, &bus::Options(filter))?;
                self.daemon.bus.watch(&call.sender).await;
            }
            (INTERFACE, "GetDiscoveryFilters") => return call.reply(&vec!["Transport"]),
            (INTERFACE, "RemoveDevice") => {
                let path: OwnedObjectPath = call.args()?;
                let device = self.devices().into_iter().find(|device| device.path == path.as_str());
                let device = device.ok_or_else(|| Error::does_not_exist("appareil inconnu"))?;
                self.remove_device(&device).await;
            }
            (media::MEDIA, _) => return media::handle_media(self, call).await,
            (battery::MANAGER, _) => return self.daemon.batteries.handle(&self.daemon, call).await,
            _ => return Err(daemon::unknown(call)),
        }
        call.reply(&())
    }

    async fn set_property(&self, name: &str, v: OwnedVariant) -> Result<()> {
        let invalid = || Error::invalid_arguments(format!("valeur invalide pour {name}"));
        let failed = |error: mgmt::Error| Error::failed(error.to_string());
        match name {
            "Powered" => {
                let on: bool = v.try_into().map_err(|_| invalid())?;
                self.config.borrow_mut().powered = on;
                self.save_config();
                self.power(on, on).await.map_err(failed)?;
            }
            "Discoverable" => {
                let on: bool = v.try_into().map_err(|_| invalid())?;
                if on && !self.powered() {
                    return Err(Error::not_ready("adaptateur éteint"));
                }
                if on != self.has(setting::DISCOVERABLE) {
                    self.set_discoverable(on).await.map_err(failed)?;
                }
            }
            "DiscoverableTimeout" => {
                let timeout: u32 = v.try_into().map_err(|_| invalid())?;
                self.config.borrow_mut().discoverable_timeout = timeout;
                self.save_config();
                self.daemon.bus.set(&self.path, INTERFACE, "DiscoverableTimeout", timeout);
            }
            "Pairable" => {
                let on: bool = v.try_into().map_err(|_| invalid())?;
                self.set(op::SET_BONDABLE, &[on.into()]).await.map_err(failed)?;
            }
            "Alias" => {
                let alias: String = v.try_into().map_err(|_| invalid())?;
                self.config.borrow_mut().alias = Some(alias.trim().to_owned()).filter(|a| !a.is_empty());
                self.save_config();
                let name = self.name();
                self.command(op::SET_LOCAL_NAME, &param::local_name(&name)).await.map_err(failed)?;
                let names = [("Name", Some(value(name.clone()))), ("Alias", Some(value(name)))];
                self.daemon.bus.update(&self.path, INTERFACE, names);
            }
            "PairableTimeout" => {
                let timeout: u32 = v.try_into().map_err(|_| invalid())?;
                if timeout != 0 {
                    return Err(Error::not_supported("délai d'appairage"));
                }
            }
            _ => return Err(Error::read_only(format!("{name} est en lecture seule"))),
        }
        Ok(())
    }

    pub fn publish_discovering(&self) {
        let discovering = self.powered() && self.discovery.wanted();
        self.daemon.bus.set(&self.path, INTERFACE, "Discovering", discovering);
        if !discovering {
            self.devices().iter().for_each(|device| device.forget_rssi());
        }
    }
}

/// Charge les données de l'adaptateur, ou reprend celles de BlueZ la première fois.
fn load(store: &Store, daemon: &Daemon, addr: BdAddr) -> (AdapterConfig, HashMap<BdAddr, DeviceRecord>) {
    if store.exists() {
        return (store.load_adapter(), store.load_devices());
    }
    let imported = daemon.options.import_dir.as_deref().and_then(|root| import::load(root, addr));
    let (config, devices) = imported.unwrap_or_default();
    let mut result = devices.iter().try_for_each(|(addr, record)| store.save_device(*addr, record));
    // En dernier : si l'importation est interrompue, elle recommencera.
    result = result.and_then(|()| store.save_adapter(&config));
    match result {
        Ok(()) if !devices.is_empty() => tracing::info!(count = devices.len(), "appareils repris de BlueZ"),
        Ok(()) => {}
        Err(error) => tracing::error!(%error, "premier enregistrement impossible"),
    }
    (config, devices)
}

pub fn host_name() -> String {
    let name = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    let name = name.trim();
    if name.is_empty() { "Linux".to_owned() } else { name.to_owned() }
}

/// Classe annoncée : ordinateur, portable si le boîtier en est un.
fn device_class() -> [u8; 2] {
    const COMPUTER: u8 = 0x01;
    const DESKTOP: u8 = 0x01 << 2;
    const LAPTOP: u8 = 0x03 << 2;
    let chassis = std::fs::read_to_string("/sys/class/dmi/id/chassis_type").unwrap_or_default();
    let portable = matches!(chassis.trim(), "8" | "9" | "10" | "14" | "30" | "31" | "32");
    [COMPUTER, if portable { LAPTOP } else { DESKTOP }]
}
