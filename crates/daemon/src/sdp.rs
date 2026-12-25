//! Services BR/EDR : fiches publiées par la machine et lecture de celles des appareils.

use crate::{
    adapter::PRODUCT,
    daemon::Daemon,
    sys::socket::{Port, Security, Socket},
};
use hdg_bluetooth_proto::{
    AddrType, BdAddr, Uuid,
    sdp::{self, Element, Record, RecordBuilder, attr},
    uuid,
};
use std::{
    cell::{Cell, RefCell},
    io,
    time::Duration,
};
use tokio::time::timeout;

pub const PSM: u16 = 1;
/// Appel radio d'un appareil éteint ou hors de portée : le contrôleur renonce avant.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
/// Taille maximale des fiches d'un appareil.
const MAX_REPLY: usize = 256 * 1024;

/// Fiches publiées par la machine.
pub struct Database {
    records: RefCell<Vec<Record>>,
    /// Bits « service » de la classe d'appareil, par identifiant de fiche.
    hints: RefCell<Vec<(u32, u8)>>,
    next: Cell<u32>,
}

impl Default for Database {
    fn default() -> Self {
        // Les identifiants inférieurs à 0x10000 sont réservés par la norme.
        Self { records: RefCell::default(), hints: RefCell::default(), next: Cell::new(0x1_0001) }
    }
}

impl Database {
    /// Fiche d'identification du produit.
    pub fn add_identity(&self) {
        let [source, vendor, product, version] = PRODUCT;
        let record = RecordBuilder::new(&[uuid::PNP_INFORMATION])
            .profile(uuid::PNP_INFORMATION, 0x0103)
            .attribute(0x0200, Element::u16(0x0103))
            .attribute(attr::DID_VENDOR, Element::u16(vendor))
            .attribute(attr::DID_PRODUCT, Element::u16(product))
            .attribute(attr::DID_VERSION, Element::u16(version))
            .attribute(0x0204, Element::Bool(true))
            .attribute(attr::DID_SOURCE, Element::u16(source))
            .build();
        self.insert(record, 0);
    }

    fn insert(&self, mut record: Record, hint: u8) -> u32 {
        let handle = self.next.get();
        self.next.set(handle + 1);
        record.set(attr::HANDLE, Element::u32(handle));
        self.records.borrow_mut().push(record);
        self.hints.borrow_mut().push((handle, hint));
        handle
    }

    /// Publie une fiche et l'annonce sur tous les adaptateurs.
    pub fn add(&self, daemon: &Daemon, record: Record, hint: u8) -> u32 {
        let class = record.classes().next();
        let handle = self.insert(record, hint);
        if let Some(class) = class {
            daemon.adapters().iter().for_each(|adapter| adapter.service_changed(class, Some(hint)));
        }
        handle
    }

    pub fn remove(&self, daemon: &Daemon, handle: u32) {
        let mut records = self.records.borrow_mut();
        let Some(position) = records.iter().position(|r| r.uint(attr::HANDLE) == Some(handle)) else { return };
        let class = records.remove(position).classes().next();
        drop(records);
        self.hints.borrow_mut().retain(|(h, _)| *h != handle);
        if let Some(class) = class {
            daemon.adapters().iter().for_each(|adapter| adapter.service_changed(class, None));
        }
    }

    /// Classe principale et bits « service » de chaque fiche.
    pub fn services(&self) -> Vec<(Uuid, u8)> {
        let records = self.records.borrow();
        let hints = self.hints.borrow();
        records.iter().zip(hints.iter()).filter_map(|(r, (_, hint))| Some((r.classes().next()?, *hint))).collect()
    }

    pub fn uuids(&self) -> Vec<String> {
        self.services().iter().map(|(uuid, _)| uuid.to_string()).collect()
    }

    /// Répond aux questions d'un appareil jusqu'à ce qu'il raccroche.
    pub async fn serve(&self, socket: &Socket) -> io::Result<()> {
        let (imtu, omtu) = socket.l2cap_mtu()?;
        loop {
            let request = socket.recv(imtu.into()).await?;
            let reply = sdp::serve(&self.records.borrow(), omtu.into(), &request);
            socket.send(&reply).await?;
        }
    }
}

/// Lit toutes les fiches d'un appareil.
pub async fn browse(local: BdAddr, remote: BdAddr) -> io::Result<Vec<Record>> {
    /// Un appareil qui répond octet par octet respecterait chaque délai, sans jamais finir.
    const LIMIT: Duration = Duration::from_secs(60);
    timeout(LIMIT, read_all(local, remote)).await?
}

async fn read_all(local: BdAddr, remote: BdAddr) -> io::Result<Vec<Record>> {
    let connect = Socket::l2cap(local, (remote, AddrType::BrEdr), Port::Psm(PSM), Security::Low, None);
    let socket = timeout(CONNECT_TIMEOUT, connect).await??;
    let mut transaction = 0;
    let mut records = query(&socket, &mut transaction, uuid::L2CAP).await?;
    // Quelques appareils ne rattachent pas leur fiche d'identité au protocole L2CAP.
    for record in query(&socket, &mut transaction, uuid::PNP_INFORMATION).await.unwrap_or_default() {
        if !records.contains(&record) {
            records.push(record);
        }
    }
    Ok(records)
}

async fn query(socket: &Socket, transaction: &mut u16, uuid: Uuid) -> io::Result<Vec<Record>> {
    let invalid = |error| io::Error::new(io::ErrorKind::InvalidData, error);
    let (imtu, _) = socket.l2cap_mtu()?;
    let (mut data, mut continuation) = (Vec::new(), Vec::new());
    loop {
        *transaction = transaction.wrapping_add(1);
        socket.send(&sdp::search_attribute_request(*transaction, uuid, &continuation)).await?;
        let reply = timeout(REPLY_TIMEOUT, socket.recv(imtu.into())).await??;
        let (body, more) = sdp::parse_search_attribute_response(*transaction, &reply).map_err(invalid)?;
        // Un fragment vide suivi d'une continuation tournerait sans fin.
        if data.len() + body.len() > MAX_REPLY || (body.is_empty() && !more.is_empty()) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "fiches de service démesurées"));
        }
        data.extend_from_slice(body);
        if more.is_empty() {
            return sdp::parse_records(&data).map_err(invalid);
        }
        continuation = more.to_vec();
    }
}
