//! Appareils LE : découverte des attributs, batterie, claviers et souris (HOGP).

use crate::{
    bus::{Error, Result},
    device::{Bearer, Device},
    services::connection_error,
    store::{GattCache, Hex, HogpReport, HogpService, Product},
    sys::{
        hci,
        socket::{ATT_CID, Port, Security, Socket},
        uhid::{Identity, Request, Uhid},
    },
    tasks::Tasks,
};
use hdg_bluetooth_proto::{
    ParseError, Reader, Uuid,
    att::{self, Characteristic, chr, error as code, op, prop},
    eir,
    mgmt::{op as mgmt_op, param},
    uuid,
};
use std::{
    cell::{Cell, RefCell},
    io,
    rc::Rc,
    time::Duration,
};
use tokio::{
    sync::{Mutex, Notify, oneshot},
    time::{sleep, timeout},
};

/// Le noyau cherche l'appareil pendant 20 secondes.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(25);
/// Délai imposé par la norme : au-delà, la liaison est inutilisable.
const REPLY_TIMEOUT: Duration = Duration::from_secs(30);
const ENCRYPTION_TIMEOUT: Duration = Duration::from_secs(10);
const PACKET: usize = 1024;
/// Taille maximale d'un attribut, d'après la norme.
const MAX_VALUE: usize = 512;
/// Apparence annoncée : ordinateur.
const APPEARANCE: u16 = 0x0080;

const INPUT: u8 = 1;
const OUTPUT: u8 = 2;

/// Échec d'une requête.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// Code d'erreur ATT.
    Refused(u8),
    Malformed,
    Lost,
}

impl From<ParseError> for Fault {
    fn from(_: ParseError) -> Self {
        Self::Malformed
    }
}

type Answer<T> = std::result::Result<T, Fault>;

/// Périphérique de saisie LE présenté au noyau.
pub struct Input {
    service: HogpService,
    device: Rc<Uhid>,
}

impl Input {
    /// Les rapports ne portent un identifiant que si le périphérique en a plusieurs.
    fn numbered(&self) -> bool {
        self.service.reports.iter().any(|r| r.id != 0)
    }
}

pub struct Session {
    device: Rc<Device>,
    socket: Socket,
    server: att::Server,
    mtu: Cell<u16>,
    /// Liaison chiffrée avec la clé d'appairage : l'appareil est bien celui qu'il prétend être.
    secured: Cell<bool>,
    /// Une requête à la fois, comme l'impose le protocole.
    gate: Mutex<()>,
    reply: RefCell<Option<oneshot::Sender<Vec<u8>>>>,
    /// Premier inventaire terminé.
    ready: Cell<bool>,
    ready_changed: Notify,
    /// L'appareil a changé de services.
    stale: Notify,
    /// Demandes du noyau à transmettre aux périphériques de saisie.
    inputs: Tasks,
}

/// Connexion demandée par l'utilisateur.
pub async fn connect(device: &Rc<Device>) -> Result<()> {
    let _pause = device.adapter.pause_discovery().await;
    // Une déconnexion volontaire avait retiré l'appareil des connexions automatiques.
    device.sync_with_kernel().await;
    let current = || device.sessions.gatt.borrow().clone();
    let session = match current() {
        Some(session) => session,
        None => {
            let open =
                Socket::l2cap(device.adapter.addr, device.peer(Bearer::Le), Port::Cid(ATT_CID), Security::Low, None);
            let result = timeout(CONNECT_TIMEOUT, open).await.unwrap_or_else(|e| Err(e.into()));
            match (current(), result) {
                // Le noyau a établi la liaison de son côté.
                (Some(session), _) => session,
                (None, Ok(socket)) => accept(device, socket),
                (None, Err(error)) => return Err(connection_error(&error)),
            }
        }
    };
    let ready = async {
        while !session.ready.get() && current().is_some() {
            let changed = session.ready_changed.notified();
            if !session.ready.get() {
                changed.await;
            }
        }
    };
    let _ = timeout(CONNECT_TIMEOUT, ready).await;
    if session.ready.get() { Ok(()) } else { Err(Error::connection_failed("l'appareil a raccroché")) }
}

pub fn accept(device: &Rc<Device>, socket: Socket) -> Rc<Session> {
    let session = Rc::new(Session {
        device: device.clone(),
        socket,
        server: att::Server::new(&device.adapter_name(), APPEARANCE),
        mtu: Cell::new(att::DEFAULT_MTU),
        secured: Cell::default(),
        gate: Mutex::default(),
        reply: RefCell::default(),
        ready: Cell::default(),
        ready_changed: Notify::new(),
        stale: Notify::new(),
        inputs: Tasks::default(),
    });
    let previous = device.sessions.gatt.borrow_mut().replace(session.clone());
    if let Some(previous) = previous {
        previous.close();
    }
    let me = session.clone();
    device.tasks.spawn(async move {
        tokio::select! {
            () = me.read() => {}
            result = me.serve() => {
                if let Err(fault) = result {
                    tracing::debug!(addr = %me.device.addr(), ?fault, "session LE");
                }
                // La liaison reste ouverte tant que l'appareil la garde.
                std::future::pending::<()>().await;
            }
        }
        me.close();
    });
    session
}

impl Session {
    pub fn close(&self) {
        self.socket.shutdown();
        self.reply.borrow_mut().take();
        self.inputs.abort_all();
        self.device.sessions.gatt.borrow_mut().take_if(|s| std::ptr::eq(s.as_ref(), self));
        self.ready_changed.notify_waiters();
    }

    async fn read(&self) {
        while let Ok(packet) = self.socket.recv(PACKET).await {
            let Some(opcode) = packet.first().copied() else { continue };
            match opcode {
                op::NOTIFICATION | op::INDICATION => {
                    if let [_, low, high, data @ ..] = packet.as_slice() {
                        self.on_value(u16::from_le_bytes([*low, *high]), data);
                    }
                    if opcode == op::INDICATION {
                        let _ = self.socket.send(&[op::CONFIRMATION]).await;
                    }
                }
                _ => {
                    if let Some(answer) = self.server.handle(&packet, self.mtu.get()) {
                        let _ = self.socket.send(&answer).await;
                    } else if let Some(sender) = self.reply.borrow_mut().take() {
                        let _ = sender.send(packet);
                    }
                }
            }
        }
    }

    /// Envoie un paquet. Pendant le chiffrement de la liaison, le noyau refuse les envois : il suffit d'attendre.
    async fn send(&self, data: &[u8]) -> io::Result<()> {
        const PAUSE: Duration = Duration::from_millis(20);
        let attempt = async {
            loop {
                match self.socket.send(data).await {
                    Err(error) if error.kind() == io::ErrorKind::NotConnected && !self.socket.is_hung_up() => {
                        sleep(PAUSE).await;
                    }
                    result => return result,
                }
            }
        };
        timeout(ENCRYPTION_TIMEOUT, attempt).await?
    }

    async fn request(&self, packet: Vec<u8>) -> Answer<Vec<u8>> {
        let _turn = self.gate.lock().await;
        let expected = att::response_to(packet[0]);
        let mut upgraded = false;
        loop {
            let (sender, receiver) = oneshot::channel();
            *self.reply.borrow_mut() = Some(sender);
            self.send(&packet).await.map_err(|_| Fault::Lost)?;
            let Ok(Ok(reply)) = timeout(REPLY_TIMEOUT, receiver).await else {
                self.socket.shutdown();
                return Err(Fault::Lost);
            };
            match reply.first() {
                Some(opcode) if *opcode == expected => return Ok(reply),
                Some(&op::ERROR) => {
                    let (_, error) = att::parse_error(&reply)?;
                    let protected = [code::INSUFFICIENT_AUTHENTICATION, code::INSUFFICIENT_ENCRYPTION];
                    if protected.contains(&error) && self.device.bonded_on(Bearer::Le) && !upgraded {
                        upgraded = true;
                        self.request_encryption();
                        continue;
                    }
                    return Err(Fault::Refused(error));
                }
                _ => return Err(Fault::Malformed),
            }
        }
    }

    /// Attend le chiffrement de la liaison. Un appareil qui a repris l'adresse d'un autre n'a pas sa clé : rien de
    /// ce qu'il envoie ne doit être cru, et rien ne doit lui être confié.
    async fn secure(&self) -> Answer<()> {
        const PAUSE: Duration = Duration::from_millis(20);
        self.request_encryption();
        let encrypted = async {
            while !self.is_secured() {
                if self.socket.is_hung_up() {
                    return false;
                }
                sleep(PAUSE).await;
            }
            true
        };
        if timeout(ENCRYPTION_TIMEOUT, encrypted).await.unwrap_or(false) {
            return Ok(());
        }
        tracing::warn!(addr = %self.device.addr(), "liaison LE non chiffrée malgré l'appairage : fermée");
        self.socket.shutdown();
        Err(Fault::Lost)
    }

    fn is_secured(&self) -> bool {
        if !self.secured.get() && self.device.bonded_on(Bearer::Le) {
            let encrypted = hci::is_le_encrypted(self.device.adapter.index, self.device.addr());
            self.secured.set(encrypted.unwrap_or_else(|error| {
                tracing::error!(%error, "état de la liaison LE");
                false
            }));
        }
        self.secured.get()
    }

    fn request_encryption(&self) {
        // Le noyau rend `EINVAL` quand la liaison est déjà assez protégée.
        if let Err(error) = self.socket.set_security(Security::Medium)
            && error.raw_os_error() != Some(libc::EINVAL)
        {
            tracing::debug!(addr = %self.device.addr(), %error, "chiffrement");
        }
    }

    async fn read_value(&self, handle: u16) -> Answer<Vec<u8>> {
        let mut value = self.request(att::read(handle)).await?.split_off(1);
        let full = usize::from(self.mtu.get()) - 1;
        let mut last = value.len();
        while last == full && value.len() < MAX_VALUE {
            match self.request(att::read_blob(handle, value.len() as u16)).await {
                Ok(reply) => {
                    last = reply.len() - 1;
                    value.extend_from_slice(&reply[1..]);
                }
                // L'attribut s'arrêtait exactement à la fin du paquet précédent.
                Err(Fault::Refused(_)) => break,
                Err(fault) => return Err(fault),
            }
        }
        Ok(value)
    }

    async fn write(&self, handle: u16, value: &[u8]) -> Answer<()> {
        self.request(att::write(op::WRITE_REQUEST, handle, value)).await.map(drop)
    }

    /// Vie de la session : inventaire, puis fonctions réservées aux appareils appairés.
    async fn serve(&self) -> Answer<()> {
        if self.device.bonded_on(Bearer::Le) {
            self.secure().await?;
        }
        if let Ok(reply) = self.request(att::mtu_request(att::PREFERRED_MTU)).await {
            let theirs = Reader::new(&reply[1..]).u16_le()?;
            self.mtu.set(theirs.clamp(att::DEFAULT_MTU, att::PREFERRED_MTU));
        }
        loop {
            // L'échange des clés occupe la liaison : les lectures protégées échoueraient.
            while self.device.pairing.borrow().is_some() {
                let changed = self.device.changed.notified();
                if self.device.pairing.borrow().is_some() {
                    changed.await;
                }
            }
            let bonded = self.device.bonded_on(Bearer::Le);
            if bonded {
                self.secure().await?;
            }
            let cached = self.device.record.borrow().gatt.clone().filter(|_| bonded);
            let result = match cached {
                Some(cache) => match self.activate(&cache).await {
                    // Les poignées ne correspondent plus : nouvel inventaire.
                    Err(Fault::Refused(_) | Fault::Malformed) => self.discover(bonded).await,
                    result => result,
                },
                None => self.discover(bonded).await,
            };
            result?;
            self.device.set_resolved(true);
            self.ready.set(true);
            self.ready_changed.notify_waiters();
            loop {
                tokio::select! {
                    () = self.stale.notified() => {
                        tracing::info!(addr = %self.device.addr(), "services LE modifiés");
                        self.device.record.borrow_mut().gatt = None;
                        break;
                    }
                    () = self.device.changed.notified() => {
                        if self.device.bonded_on(Bearer::Le) != bonded || self.device.pairing.borrow().is_some() {
                            break;
                        }
                    }
                }
            }
        }
    }

    async fn services(&self) -> Answer<Vec<(u16, u16, Uuid)>> {
        let (mut services, mut start) = (Vec::new(), 1u16);
        loop {
            let page = match self.request(att::read_by_group(start)).await {
                Ok(reply) => att::parse_services(&reply)?,
                Err(Fault::Refused(code::ATTRIBUTE_NOT_FOUND)) => return Ok(services),
                Err(fault) => return Err(fault),
            };
            let last = page.last().map_or(0xFFFF, |(_, end, _)| *end);
            services.extend(page);
            // Une réponse qui ne progresse pas tournerait sans fin.
            if last == 0xFFFF || last < start {
                return Ok(services);
            }
            start = last + 1;
        }
    }

    async fn characteristics(&self, start: u16, end: u16) -> Answer<Vec<Characteristic>> {
        let (mut found, mut from) = (Vec::<Characteristic>::new(), start);
        while from <= end {
            let page = match self.request(att::read_characteristics(from, end)).await {
                Ok(reply) => att::parse_characteristics(&reply)?,
                Err(Fault::Refused(code::ATTRIBUTE_NOT_FOUND)) => break,
                Err(fault) => return Err(fault),
            };
            let last = page.last().map_or(end, |c| c.value);
            found.extend(page);
            if last < from || last == 0xFFFF {
                break;
            }
            from = last + 1;
        }
        Ok(found)
    }

    /// Descripteurs placés entre deux poignées.
    async fn descriptors(&self, start: u16, end: u16) -> Answer<Vec<(u16, Uuid)>> {
        let (mut found, mut from) = (Vec::new(), start);
        while from <= end {
            let page = match self.request(att::find_info(from, end)).await {
                Ok(reply) => att::parse_info(&reply)?,
                Err(Fault::Refused(code::ATTRIBUTE_NOT_FOUND)) => break,
                Err(fault) => return Err(fault),
            };
            let last = page.last().map_or(end, |(handle, _)| *handle);
            found.extend(page);
            if last < from || last == 0xFFFF {
                break;
            }
            from = last + 1;
        }
        Ok(found)
    }

    /// Lit les services de l'appareil. Seuls ceux que le démon utilise sont détaillés.
    async fn discover(&self, bonded: bool) -> Answer<()> {
        let services = self.services().await?;
        tracing::debug!(addr = %self.device.addr(), count = services.len(), "services LE lus");
        self.device.add_uuids(services.iter().map(|(_, _, uuid)| *uuid));
        self.device.record_changed();
        let mut cache = GattCache::default();
        for (start, end, service) in services {
            // Ces services exigent un lien chiffré : ils attendent l'appairage.
            if !bonded && [uuid::HOGP, uuid::BATTERY].contains(&service) {
                continue;
            }
            let result = match service {
                uuid::GENERIC_ACCESS => self.read_identity(start, end).await,
                uuid::DEVICE_INFORMATION => self.read_product(start, end).await,
                uuid::BATTERY if cache.battery.is_none() => {
                    self.notifying(start, end, chr::BATTERY_LEVEL).await.map(|b| cache.battery = b)
                }
                uuid::GENERIC_ATTRIBUTE => self.notifying(start, end, chr::SERVICE_CHANGED).await.map(|c| {
                    cache.service_changed = c.and_then(|(value, config)| Some((value, config?)));
                }),
                uuid::HOGP => self.read_hogp(start, end).await.map(|h| cache.hid.extend(h)),
                _ => continue,
            };
            match result {
                Err(Fault::Lost) => return Err(Fault::Lost),
                Err(fault) => tracing::info!(addr = %self.device.addr(), %service, ?fault, "service LE illisible"),
                Ok(()) => {}
            }
        }
        if bonded {
            self.device.record.borrow_mut().gatt = Some(cache.clone());
            match self.activate(&cache).await {
                Err(Fault::Lost) => return Err(Fault::Lost),
                Err(fault) => tracing::info!(addr = %self.device.addr(), ?fault, "activation partielle"),
                Ok(()) => {}
            }
        }
        self.device.record_changed();
        Ok(())
    }

    async fn read_identity(&self, start: u16, end: u16) -> Answer<()> {
        for characteristic in self.characteristics(start, end).await? {
            match characteristic.uuid.as_u16() {
                Some(chr::DEVICE_NAME) => {
                    let name = eir::text(&self.read_value(characteristic.value).await?);
                    let mut record = self.device.record.borrow_mut();
                    record.name = name.or(record.name.take());
                }
                Some(chr::APPEARANCE) => {
                    if let [a, b] = *self.read_value(characteristic.value).await? {
                        self.device.record.borrow_mut().appearance = Some(u16::from_le_bytes([a, b]));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    async fn read_product(&self, start: u16, end: u16) -> Answer<()> {
        let characteristics = self.characteristics(start, end).await?;
        let Some(id) = characteristics.iter().find(|c| c.uuid.as_u16() == Some(chr::PNP_ID)) else { return Ok(()) };
        let value = self.read_value(id.value).await?;
        let mut r = Reader::new(&value);
        let product =
            Product { source: r.u8()?.into(), vendor: r.u16_le()?, product: r.u16_le()?, version: r.u16_le()? };
        self.device.record.borrow_mut().product = Some(product);
        Ok(())
    }

    /// Caractéristique qui notifie ses changements : valeur et descripteur d'activation.
    async fn notifying(&self, start: u16, end: u16, id: u16) -> Answer<Option<(u16, Option<u16>)>> {
        let characteristics = self.characteristics(start, end).await?;
        let Some(position) = characteristics.iter().position(|c| c.uuid.as_u16() == Some(id)) else { return Ok(None) };
        let last = characteristics.get(position + 1).map_or(end, |next| next.declaration.saturating_sub(1));
        let found = characteristics[position];
        let config = if found.properties & (prop::NOTIFY | prop::INDICATE) != 0 {
            let descriptors = self.descriptors(found.value.saturating_add(1), last).await?;
            descriptors.iter().find(|(_, u)| u.as_u16() == Some(att::CLIENT_CONFIG)).map(|(handle, _)| *handle)
        } else {
            None
        };
        Ok(Some((found.value, config)))
    }

    async fn read_hogp(&self, start: u16, end: u16) -> Answer<Option<HogpService>> {
        let characteristics = self.characteristics(start, end).await?;
        let (mut descriptor, mut country, mut reports) = (Vec::new(), 0, Vec::new());
        for (i, characteristic) in characteristics.iter().enumerate() {
            match characteristic.uuid.as_u16() {
                Some(chr::REPORT_MAP) => descriptor = self.read_value(characteristic.value).await?,
                Some(chr::HID_INFORMATION) => {
                    country = self.read_value(characteristic.value).await?.get(2).copied().unwrap_or(0);
                }
                Some(chr::REPORT) => {
                    let last = characteristics.get(i + 1).map_or(end, |next| next.declaration.saturating_sub(1));
                    let (mut config, mut reference) = (None, None);
                    for (handle, kind) in self.descriptors(characteristic.value.saturating_add(1), last).await? {
                        match kind.as_u16() {
                            Some(att::CLIENT_CONFIG) => config = Some(handle),
                            Some(att::REPORT_REFERENCE) => reference = Some(self.read_value(handle).await?),
                            _ => {}
                        }
                    }
                    if let Some([id, kind]) = reference.as_deref() {
                        let handle = characteristic.value;
                        reports.push(HogpReport { handle, config, id: *id, kind: *kind });
                    }
                }
                _ => {}
            }
        }
        if descriptor.is_empty() {
            return Ok(None);
        }
        Ok(Some(HogpService { descriptor: Hex(descriptor), country, reports }))
    }

    /// Met en marche les fonctions connues.
    async fn activate(&self, cache: &GattCache) -> Answer<()> {
        const NOTIFY: [u8; 2] = [1, 0];
        const INDICATE: [u8; 2] = [2, 0];
        // Avant toute requête : la première touche arrive dès que la liaison est chiffrée.
        self.create_inputs(&cache.hid);
        for config in cache.hid.iter().flat_map(|s| &s.reports).filter(|r| r.kind == INPUT).filter_map(|r| r.config) {
            self.write(config, &NOTIFY).await?;
        }
        if let Some((_, config)) = cache.service_changed {
            self.write(config, &INDICATE).await?;
        }
        if let Some((value, config)) = cache.battery {
            if let Some(config) = config {
                self.write(config, &NOTIFY).await?;
            }
            if let [level, ..] = *self.read_value(value).await? {
                self.device.set_battery(level, "GATT");
            }
        }
        Ok(())
    }

    fn create_inputs(&self, services: &[HogpService]) {
        let same = |inputs: &[Input]| inputs.iter().map(|i| &i.service).eq(services);
        if !same(&self.device.sessions.hogp.borrow()) {
            let (name, address) = (self.device.alias(), self.device.addr().to_string().to_lowercase());
            let product = self.device.record.borrow().product;
            let inputs = services.iter().filter_map(|service| {
                let identity = Identity {
                    name: &name,
                    address: &address,
                    vendor: product.map_or(0, |p| p.vendor),
                    product: product.map_or(0, |p| p.product),
                    version: product.map_or(0, |p| p.version),
                    country: service.country,
                };
                let device = Uhid::create(identity, &service.descriptor.0);
                let device = device.inspect_err(|error| tracing::error!(%error, "/dev/uhid")).ok()?;
                Some(Input { service: service.clone(), device: Rc::new(device) })
            });
            let inputs = inputs.collect();
            *self.device.sessions.hogp.borrow_mut() = inputs;
        }
        let count = self.device.sessions.hogp.borrow().len();
        let current = self.device.sessions.gatt.borrow().clone();
        let Some(me) = current.filter(|s| std::ptr::eq(s.as_ref(), self)) else { return };
        self.inputs.abort_all();
        for index in 0..count {
            let me = me.clone();
            self.inputs.spawn(async move { me.serve_input(index).await });
        }
    }

    /// Transmet à l'appareil les demandes du noyau, comme l'allumage d'un voyant.
    async fn serve_input(&self, index: usize) {
        let uhid = self.device.sessions.hogp.borrow().get(index).map(|i| i.device.clone());
        let Some(uhid) = uhid else { return };
        while let Ok(request) = uhid.next().await {
            let find = |kind: u8, id: u8| {
                let inputs = self.device.sessions.hogp.borrow();
                let input = inputs.get(index)?;
                let report = input.service.reports.iter().find(|r| r.kind == kind && r.id == id);
                report.map(|r| (r.handle, input.numbered()))
            };
            match request {
                Request::Output { kind, data } => {
                    let numbered = self.device.sessions.hogp.borrow().get(index).is_some_and(Input::numbered);
                    let (id, data) = match (numbered, data.as_slice()) {
                        (true, [id, rest @ ..]) => (*id, rest),
                        (_, data) => (0, data),
                    };
                    if let Some((handle, _)) = find(wire_kind(kind), id) {
                        let _ = self.write(handle, data).await;
                    }
                }
                Request::Set { id, report, kind, data } => {
                    let done = match find(wire_kind(kind), report) {
                        Some((handle, numbered)) => {
                            let data = if numbered { data.get(1..).unwrap_or_default() } else { &data };
                            self.write(handle, data).await.is_ok()
                        }
                        None => false,
                    };
                    let _ = uhid.reply_set(id, done);
                }
                Request::Get { id, report, kind } => {
                    let value = match find(wire_kind(kind), report) {
                        Some((handle, _)) => self.read_value(handle).await.ok(),
                        None => None,
                    };
                    let _ = uhid.reply_get(id, report, value.as_deref());
                }
                Request::Other => {}
            }
        }
    }

    fn on_value(&self, handle: u16, data: &[u8]) {
        if !self.is_secured() {
            return tracing::debug!(addr = %self.device.addr(), handle, "valeur reçue en clair, ignorée");
        }
        for input in self.device.sessions.hogp.borrow().iter() {
            if let Some(report) = input.service.reports.iter().find(|r| r.handle == handle) {
                if let Err(error) = input.device.input(report.id, data) {
                    tracing::debug!(%error, "rapport ignoré par le noyau");
                }
                return;
            }
        }
        let (battery, service_changed) = {
            let record = self.device.record.borrow();
            let cache = record.gatt.as_ref();
            (cache.and_then(|c| c.battery).map(|b| b.0), cache.and_then(|c| c.service_changed).map(|s| s.0))
        };
        if battery == Some(handle) {
            if let [level, ..] = *data {
                self.device.set_battery(level, "GATT");
            }
        } else if service_changed == Some(handle) {
            self.stale.notify_one();
        }
    }
}

/// Le noyau numérote les types de rapports autrement que la norme LE : réglage, sortie, entrée.
fn wire_kind(kernel: u8) -> u8 {
    match kernel {
        0 => 3,
        1 => OUTPUT,
        _ => INPUT,
    }
}

/// Retire l'appareil des connexions automatiques du noyau.
pub async fn forget_background(device: &Device) {
    let peer = param::address(device.peer(Bearer::Le));
    let _ = device.adapter.command(mgmt_op::REMOVE_DEVICE, &peer).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_report_kinds() {
        assert_eq!([0, 1, 2].map(wire_kind), [3, 2, 1]);
    }
}
