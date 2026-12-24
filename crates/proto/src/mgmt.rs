//! Protocole de gestion du noyau (`HCI_CHANNEL_CONTROL`), décrit dans `mgmt-protocol(7)` de BlueZ.

use crate::{
    addr::{AddrType, BdAddr},
    reader::{ParseError, Reader},
    uuid::Uuid,
};
use std::fmt;

/// Index des commandes qui ne visent aucun contrôleur.
pub const INDEX_NONE: u16 = 0xFFFF;
/// Taille maximale d'un message du noyau.
pub const MAX_MESSAGE: usize = 6 + 65535;

pub mod op {
    pub const READ_VERSION: u16 = 0x0001;
    pub const READ_INDEX_LIST: u16 = 0x0003;
    pub const READ_INFO: u16 = 0x0004;
    pub const SET_POWERED: u16 = 0x0005;
    pub const SET_DISCOVERABLE: u16 = 0x0006;
    pub const SET_CONNECTABLE: u16 = 0x0007;
    pub const SET_BONDABLE: u16 = 0x0009;
    pub const SET_SSP: u16 = 0x000B;
    pub const SET_LE: u16 = 0x000D;
    pub const SET_DEV_CLASS: u16 = 0x000E;
    pub const SET_LOCAL_NAME: u16 = 0x000F;
    pub const ADD_UUID: u16 = 0x0010;
    pub const REMOVE_UUID: u16 = 0x0011;
    pub const LOAD_LINK_KEYS: u16 = 0x0012;
    pub const LOAD_LONG_TERM_KEYS: u16 = 0x0013;
    pub const DISCONNECT: u16 = 0x0014;
    pub const GET_CONNECTIONS: u16 = 0x0015;
    pub const PIN_CODE_REPLY: u16 = 0x0016;
    pub const PIN_CODE_NEG_REPLY: u16 = 0x0017;
    pub const SET_IO_CAPABILITY: u16 = 0x0018;
    pub const PAIR_DEVICE: u16 = 0x0019;
    pub const CANCEL_PAIR_DEVICE: u16 = 0x001A;
    pub const UNPAIR_DEVICE: u16 = 0x001B;
    pub const USER_CONFIRM_REPLY: u16 = 0x001C;
    pub const USER_CONFIRM_NEG_REPLY: u16 = 0x001D;
    pub const USER_PASSKEY_REPLY: u16 = 0x001E;
    pub const USER_PASSKEY_NEG_REPLY: u16 = 0x001F;
    pub const START_DISCOVERY: u16 = 0x0023;
    pub const STOP_DISCOVERY: u16 = 0x0024;
    pub const CONFIRM_NAME: u16 = 0x0025;
    pub const BLOCK_DEVICE: u16 = 0x0026;
    pub const UNBLOCK_DEVICE: u16 = 0x0027;
    pub const SET_DEVICE_ID: u16 = 0x0028;
    pub const SET_BREDR: u16 = 0x002A;
    pub const SET_SECURE_CONN: u16 = 0x002D;
    pub const LOAD_IRKS: u16 = 0x0030;
    pub const GET_CONN_INFO: u16 = 0x0031;
    pub const ADD_DEVICE: u16 = 0x0033;
    pub const REMOVE_DEVICE: u16 = 0x0034;
    pub const LOAD_CONN_PARAM: u16 = 0x0035;
    pub const SET_WIDEBAND_SPEECH: u16 = 0x0047;
    pub const SET_DEVICE_FLAGS: u16 = 0x0050;
}

/// Réglages d'un contrôleur, un bit chacun.
pub mod setting {
    pub const POWERED: u32 = 1 << 0;
    pub const CONNECTABLE: u32 = 1 << 1;
    pub const DISCOVERABLE: u32 = 1 << 3;
    pub const BONDABLE: u32 = 1 << 4;
    pub const SSP: u32 = 1 << 6;
    pub const BREDR: u32 = 1 << 7;
    pub const LE: u32 = 1 << 9;
    pub const SECURE_CONN: u32 = 1 << 11;
    pub const WIDEBAND_SPEECH: u32 = 1 << 17;
}

/// Drapeau de l'événement `Device Found` : le noyau attend `Confirm Name`.
pub const FOUND_CONFIRM_NAME: u32 = 1 << 0;
/// Drapeau de `Device Found` et `Device Connected` : appairage d'avant Bluetooth 2.1.
pub const FOUND_LEGACY_PAIRING: u32 = 1 << 1;
/// Drapeau de `Set Device Flags` : l'appareil peut réveiller la machine.
pub const DEVICE_FLAG_REMOTE_WAKEUP: u32 = 1 << 0;

/// Code d'état d'une commande.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status(pub u8);

impl Status {
    pub const SUCCESS: Self = Self(0x00);
    pub const NOT_CONNECTED: Self = Self(0x02);
    pub const FAILED: Self = Self(0x03);
    pub const CONNECT_FAILED: Self = Self(0x04);
    pub const AUTH_FAILED: Self = Self(0x05);
    pub const NOT_PAIRED: Self = Self(0x06);
    pub const TIMEOUT: Self = Self(0x08);
    pub const ALREADY_CONNECTED: Self = Self(0x09);
    pub const BUSY: Self = Self(0x0A);
    pub const REJECTED: Self = Self(0x0B);
    pub const NOT_SUPPORTED: Self = Self(0x0C);
    pub const INVALID_PARAMS: Self = Self(0x0D);
    pub const DISCONNECTED: Self = Self(0x0E);
    pub const NOT_POWERED: Self = Self(0x0F);
    pub const CANCELLED: Self = Self(0x10);
    pub const INVALID_INDEX: Self = Self(0x11);
    pub const RFKILLED: Self = Self(0x12);
    pub const ALREADY_PAIRED: Self = Self(0x13);
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self.0 {
            0x00 => "succès",
            0x01 => "commande inconnue",
            0x02 => "appareil non connecté",
            0x03 => "échec du contrôleur",
            0x04 => "appareil injoignable",
            0x05 => "authentification refusée",
            0x06 => "appareil non appairé",
            0x07 => "ressources insuffisantes",
            0x08 => "délai dépassé",
            0x09 => "déjà connecté",
            0x0A => "opération déjà en cours",
            0x0B => "refusé",
            0x0C => "non pris en charge",
            0x0D => "paramètres invalides",
            0x0E => "déconnecté",
            0x0F => "adaptateur éteint",
            0x10 => "annulé",
            0x11 => "adaptateur absent",
            0x12 => "bloqué par rfkill",
            0x13 => "déjà appairé",
            0x14 => "permission refusée",
            code => return write!(f, "état inconnu 0x{code:02x}"),
        };
        f.write_str(text)
    }
}

/// Clé de liaison BR/EDR.
#[derive(Clone, PartialEq, Eq)]
pub struct LinkKey {
    pub addr: BdAddr,
    pub addr_type: AddrType,
    pub kind: u8,
    pub value: [u8; 16],
    pub pin_len: u8,
}

/// Clé à long terme LE.
#[derive(Clone, PartialEq, Eq)]
pub struct LongTermKey {
    pub addr: BdAddr,
    pub addr_type: AddrType,
    pub kind: u8,
    pub central: bool,
    pub enc_size: u8,
    pub ediv: u16,
    pub rand: u64,
    pub value: [u8; 16],
}

/// Clé de résolution d'identité LE.
#[derive(Clone, PartialEq, Eq)]
pub struct IdentityKey {
    pub addr: BdAddr,
    pub addr_type: AddrType,
    pub value: [u8; 16],
}

// Les clés n'apparaissent jamais dans les journaux.
macro_rules! redacted {
    ($($name:ident),*) => {$(
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self.addr)
            }
        }
    )*};
}
redacted!(LinkKey, LongTermKey, IdentityKey);

/// Paramètres de connexion LE préférés par un appareil.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnParam {
    pub addr: BdAddr,
    pub addr_type: AddrType,
    pub min_interval: u16,
    pub max_interval: u16,
    pub latency: u16,
    pub timeout: u16,
}

/// Raison d'une déconnexion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisconnectReason {
    Unknown,
    Timeout,
    LocalHost,
    Remote,
    AuthFailure,
    LocalSuspend,
}

impl From<u8> for DisconnectReason {
    fn from(value: u8) -> Self {
        match value {
            1 => Self::Timeout,
            2 => Self::LocalHost,
            3 => Self::Remote,
            4 => Self::AuthFailure,
            5 => Self::LocalSuspend,
            _ => Self::Unknown,
        }
    }
}

type Peer = (BdAddr, AddrType);

/// Événement émis par le noyau.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    ControllerError(u8),
    IndexAdded,
    IndexRemoved,
    NewSettings(u32),
    ClassChanged(u32),
    NameChanged(String),
    NewLinkKey { store: bool, key: LinkKey },
    NewLongTermKey { store: bool, key: LongTermKey },
    NewIdentityKey { store: bool, rpa: BdAddr, key: IdentityKey },
    NewConnParam { store: bool, param: ConnParam },
    Connected { peer: Peer, flags: u32, eir: Vec<u8> },
    Disconnected { peer: Peer, reason: DisconnectReason },
    ConnectFailed { peer: Peer, status: Status },
    PinRequest { peer: Peer, secure: bool },
    ConfirmRequest { peer: Peer, hint: bool, passkey: u32 },
    PasskeyRequest { peer: Peer },
    PasskeyNotify { peer: Peer, passkey: u32, entered: u8 },
    AuthFailed { peer: Peer, status: Status },
    Found { peer: Peer, rssi: i8, flags: u32, eir: Vec<u8> },
    Discovering { kind: u8, active: bool },
    Blocked(Peer),
    Unblocked(Peer),
    Unpaired(Peer),
    Suspend,
    Resume,
    Other(u16),
}

/// Message reçu du noyau.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// Fin d'une commande, réussie ou non.
    Reply {
        opcode: u16,
        status: Status,
        data: Vec<u8>,
    },
    Event(Event),
}

fn peer(r: &mut Reader<'_>) -> Result<Peer, ParseError> {
    Ok((BdAddr(r.array()?), AddrType::try_from(r.u8()?)?))
}

fn sized<'a>(r: &mut Reader<'a>) -> Result<&'a [u8], ParseError> {
    let len = r.u16_le()?;
    r.bytes(len.into())
}

fn class(r: &mut Reader<'_>) -> Result<u32, ParseError> {
    let [a, b, c] = r.array()?;
    Ok(u32::from_le_bytes([a, b, c, 0]))
}

/// Décode un message complet et rend l'index du contrôleur concerné.
pub fn parse(data: &[u8]) -> Result<(u16, Message), ParseError> {
    let mut r = Reader::new(data);
    let code = r.u16_le()?;
    let index = r.u16_le()?;
    let len = r.u16_le()?;
    let mut r = Reader::new(r.bytes(len.into())?);
    let event = match code {
        0x0001 => {
            let opcode = r.u16_le()?;
            let status = Status(r.u8()?);
            return Ok((index, Message::Reply { opcode, status, data: r.rest().to_vec() }));
        }
        0x0002 => {
            let opcode = r.u16_le()?;
            let status = Status(r.u8()?);
            return Ok((index, Message::Reply { opcode, status, data: Vec::new() }));
        }
        0x0003 => Event::ControllerError(r.u8()?),
        0x0004 => Event::IndexAdded,
        0x0005 => Event::IndexRemoved,
        0x0006 => Event::NewSettings(r.u32_le()?),
        0x0007 => Event::ClassChanged(class(&mut r)?),
        0x0008 => Event::NameChanged(crate::eir::text(r.bytes(249)?).unwrap_or_default()),
        0x0009 => {
            let store = r.u8()? != 0;
            let (addr, addr_type) = peer(&mut r)?;
            let key = LinkKey { addr, addr_type, kind: r.u8()?, value: r.array()?, pin_len: r.u8()? };
            Event::NewLinkKey { store, key }
        }
        0x000A => {
            let store = r.u8()? != 0;
            let (addr, addr_type) = peer(&mut r)?;
            let key = LongTermKey {
                addr,
                addr_type,
                kind: r.u8()?,
                central: r.u8()? != 0,
                enc_size: r.u8()?,
                ediv: r.u16_le()?,
                rand: r.u64_le()?,
                value: r.array()?,
            };
            Event::NewLongTermKey { store, key }
        }
        0x000B => {
            let peer = peer(&mut r)?;
            Event::Connected { peer, flags: r.u32_le()?, eir: sized(&mut r)?.to_vec() }
        }
        0x000C => Event::Disconnected { peer: peer(&mut r)?, reason: r.u8()?.into() },
        0x000D => Event::ConnectFailed { peer: peer(&mut r)?, status: Status(r.u8()?) },
        0x000E => Event::PinRequest { peer: peer(&mut r)?, secure: r.u8()? != 0 },
        0x000F => Event::ConfirmRequest { peer: peer(&mut r)?, hint: r.u8()? != 0, passkey: r.u32_le()? },
        0x0010 => Event::PasskeyRequest { peer: peer(&mut r)? },
        0x0011 => Event::AuthFailed { peer: peer(&mut r)?, status: Status(r.u8()?) },
        0x0012 => {
            let peer = peer(&mut r)?;
            Event::Found { peer, rssi: r.i8()?, flags: r.u32_le()?, eir: sized(&mut r)?.to_vec() }
        }
        0x0013 => Event::Discovering { kind: r.u8()?, active: r.u8()? != 0 },
        0x0014 => Event::Blocked(peer(&mut r)?),
        0x0015 => Event::Unblocked(peer(&mut r)?),
        0x0016 => Event::Unpaired(peer(&mut r)?),
        0x0017 => Event::PasskeyNotify { peer: peer(&mut r)?, passkey: r.u32_le()?, entered: r.u8()? },
        0x0018 => {
            let store = r.u8()? != 0;
            let rpa = BdAddr(r.array()?);
            let (addr, addr_type) = peer(&mut r)?;
            Event::NewIdentityKey { store, rpa, key: IdentityKey { addr, addr_type, value: r.array()? } }
        }
        0x001C => {
            let (addr, addr_type) = peer(&mut r)?;
            let store = r.u8()? != 0;
            let param = ConnParam {
                addr,
                addr_type,
                min_interval: r.u16_le()?,
                max_interval: r.u16_le()?,
                latency: r.u16_le()?,
                timeout: r.u16_le()?,
            };
            Event::NewConnParam { store, param }
        }
        0x002D => Event::Suspend,
        0x002E => Event::Resume,
        other => Event::Other(other),
    };
    Ok((index, Message::Event(event)))
}

/// État d'un contrôleur, réponse à `Read Controller Information`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControllerInfo {
    pub addr: BdAddr,
    pub version: u8,
    pub manufacturer: u16,
    pub supported: u32,
    pub current: u32,
    pub class: u32,
    pub name: String,
}

impl ControllerInfo {
    pub fn parse(data: &[u8]) -> Result<Self, ParseError> {
        let mut r = Reader::new(data);
        Ok(Self {
            addr: BdAddr(r.array()?),
            version: r.u8()?,
            manufacturer: r.u16_le()?,
            supported: r.u32_le()?,
            current: r.u32_le()?,
            class: class(&mut r)?,
            name: crate::eir::text(r.bytes(249)?).unwrap_or_default(),
        })
    }
}

/// Liste d'index, réponse à `Read Controller Index List`.
pub fn parse_index_list(data: &[u8]) -> Result<Vec<u16>, ParseError> {
    let mut r = Reader::new(data);
    let count = r.u16_le()?;
    (0..count).map(|_| r.u16_le()).collect()
}

/// Appareils connectés, réponse à `Get Connections`.
pub fn parse_connections(data: &[u8]) -> Result<Vec<Peer>, ParseError> {
    let mut r = Reader::new(data);
    let count = r.u16_le()?;
    (0..count).map(|_| peer(&mut r)).collect()
}

/// Assemble une commande prête à écrire sur la socket.
#[must_use]
pub fn command(opcode: u16, index: u16, params: &[u8]) -> Vec<u8> {
    let len = u16::try_from(params.len()).expect("les paramètres mgmt tiennent sur 16 bits");
    let mut out = Vec::with_capacity(6 + params.len());
    out.extend_from_slice(&opcode.to_le_bytes());
    out.extend_from_slice(&index.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(params);
    out
}

/// Paramètres des commandes.
pub mod param {
    use super::*;

    /// Nombre d'éléments qui tiennent dans une seule commande de chargement.
    const MAX_LIST: usize = 1000;

    #[must_use]
    pub fn address((addr, kind): Peer) -> Vec<u8> {
        let mut out = addr.0.to_vec();
        out.push(kind as u8);
        out
    }

    #[must_use]
    pub fn address_with(peer: Peer, extra: &[u8]) -> Vec<u8> {
        let mut out = address(peer);
        out.extend_from_slice(extra);
        out
    }

    /// Tronque un nom à la taille d'un champ, sans couper un caractère UTF-8.
    fn padded(name: &str, size: usize, out: &mut Vec<u8>) {
        let mut end = name.len().min(size - 1);
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        let start = out.len();
        out.extend_from_slice(&name.as_bytes()[..end]);
        out.resize(start + size, 0);
    }

    #[must_use]
    pub fn local_name(name: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(260);
        padded(name, 249, &mut out);
        padded(name, 11, &mut out);
        out
    }

    #[must_use]
    pub fn uuid(uuid: Uuid, service_hint: Option<u8>) -> Vec<u8> {
        let mut out = uuid.0.to_le_bytes().to_vec();
        out.extend(service_hint);
        out
    }

    #[must_use]
    pub fn device_id(source: u16, vendor: u16, product: u16, version: u16) -> Vec<u8> {
        [source, vendor, product, version].iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    #[must_use]
    pub fn pin(peer: Peer, pin: &str) -> Vec<u8> {
        let digits = &pin.as_bytes()[..pin.len().min(16)];
        let mut out = address(peer);
        out.push(digits.len() as u8);
        out.extend_from_slice(digits);
        out.resize(7 + 1 + 16, 0);
        out
    }

    fn list<T>(out: &mut Vec<u8>, items: &[T], mut each: impl FnMut(&mut Vec<u8>, &T)) {
        let items = &items[..items.len().min(MAX_LIST)];
        out.extend_from_slice(&(items.len() as u16).to_le_bytes());
        for item in items {
            each(out, item);
        }
    }

    #[must_use]
    pub fn link_keys(keys: &[LinkKey]) -> Vec<u8> {
        let mut out = vec![0]; // clés de débogage refusées
        list(&mut out, keys, |out, key| {
            out.extend(address((key.addr, key.addr_type)));
            out.push(key.kind);
            out.extend_from_slice(&key.value);
            out.push(key.pin_len);
        });
        out
    }

    #[must_use]
    pub fn long_term_keys(keys: &[LongTermKey]) -> Vec<u8> {
        let mut out = Vec::new();
        list(&mut out, keys, |out, key| {
            out.extend(address((key.addr, key.addr_type)));
            out.extend_from_slice(&[key.kind, key.central.into(), key.enc_size]);
            out.extend_from_slice(&key.ediv.to_le_bytes());
            out.extend_from_slice(&key.rand.to_le_bytes());
            out.extend_from_slice(&key.value);
        });
        out
    }

    #[must_use]
    pub fn identity_keys(keys: &[IdentityKey]) -> Vec<u8> {
        let mut out = Vec::new();
        list(&mut out, keys, |out, key| {
            out.extend(address((key.addr, key.addr_type)));
            out.extend_from_slice(&key.value);
        });
        out
    }

    #[must_use]
    pub fn conn_params(params: &[ConnParam]) -> Vec<u8> {
        let mut out = Vec::new();
        list(&mut out, params, |out, p| {
            out.extend(address((p.addr, p.addr_type)));
            for value in [p.min_interval, p.max_interval, p.latency, p.timeout] {
                out.extend_from_slice(&value.to_le_bytes());
            }
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PEER: Peer = (BdAddr([1, 2, 3, 4, 5, 6]), AddrType::LeRandom);

    fn event(code: u16, body: &[u8]) -> Result<(u16, Message), ParseError> {
        parse(&command(code, 3, body))
    }

    #[test]
    fn reply_and_status() {
        let expected = Message::Reply { opcode: op::SET_POWERED, status: Status::SUCCESS, data: vec![9] };
        assert_eq!(event(1, &[5, 0, 0, 9]), Ok((3, expected)));
        let expected = Message::Reply { opcode: op::PAIR_DEVICE, status: Status::BUSY, data: vec![] };
        assert_eq!(event(2, &[0x19, 0, 0x0A]), Ok((3, expected)));
    }

    #[test]
    fn device_found() {
        let mut body = param::address(PEER);
        body.extend([0xC4, 1, 0, 0, 0, 2, 0, 7, 8]);
        let expected = Event::Found { peer: PEER, rssi: -60, flags: 1, eir: vec![7, 8] };
        assert_eq!(event(0x12, &body), Ok((3, Message::Event(expected))));
        assert!(event(0x12, &body[..body.len() - 1]).is_err());
    }

    #[test]
    fn long_term_key_round_trip() {
        let key = LongTermKey {
            addr: PEER.0,
            addr_type: PEER.1,
            kind: 2,
            central: true,
            enc_size: 16,
            ediv: 0x1234,
            rand: 0x1122_3344_5566_7788,
            value: [7; 16],
        };
        let mut body = vec![1];
        body.extend(&param::long_term_keys(std::slice::from_ref(&key))[2..]);
        assert_eq!(event(0x0A, &body), Ok((3, Message::Event(Event::NewLongTermKey { store: true, key }))));
    }

    #[test]
    fn keys_never_reach_the_logs() {
        let key = LinkKey { addr: PEER.0, addr_type: AddrType::BrEdr, kind: 4, value: [0xAB; 16], pin_len: 0 };
        assert_eq!(format!("{key:?}"), "LinkKey(06:05:04:03:02:01)");
    }

    #[test]
    fn local_name_respects_utf8_boundaries() {
        let out = param::local_name("ééééééé");
        assert_eq!(out.len(), 260);
        assert_eq!(std::str::from_utf8(&out[249..259]), Ok("ééééé"));
        assert_eq!(out[259], 0);
    }

    #[test]
    fn pin_has_a_fixed_size() {
        assert_eq!(param::pin(PEER, "0000").len(), 24);
        assert_eq!(param::pin(PEER, "12345678901234567890").len(), 24);
    }
}
