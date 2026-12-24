//! Télécommande audio : transport AVCTP, trames AV/C et commandes AVRCP.

use crate::reader::{ParseError, Reader};

pub const PSM: u16 = 23;
/// Identifiant de profil AVRCP porté par chaque paquet.
const PROFILE_ID: u16 = 0x110E;
/// Identifiant du Bluetooth SIG dans les trames « vendor dependent ».
const COMPANY_SIG: [u8; 3] = [0x00, 0x19, 0x58];
/// Taille maximale d'un message réassemblé.
const MAX_MESSAGE: usize = 4096;

/// Nature d'une trame AV/C.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Ctype {
    Control = 0x0,
    Status = 0x1,
    Notify = 0x3,
    NotImplemented = 0x8,
    Accepted = 0x9,
    Rejected = 0xA,
    Stable = 0xC,
    Changed = 0xD,
    Interim = 0xF,
}

impl Ctype {
    fn from_u8(value: u8) -> Result<Self, ParseError> {
        Ok(match value {
            0x0 => Self::Control,
            0x1 => Self::Status,
            0x3 => Self::Notify,
            0x8 => Self::NotImplemented,
            0x9 => Self::Accepted,
            0xA => Self::Rejected,
            0xC => Self::Stable,
            0xD => Self::Changed,
            0xF => Self::Interim,
            _ => return Err(ParseError("type de trame AV/C")),
        })
    }
}

/// Commandes AVRCP.
pub mod pdu {
    pub const GET_CAPABILITIES: u8 = 0x10;
    pub const GET_ELEMENT_ATTRIBUTES: u8 = 0x20;
    pub const GET_PLAY_STATUS: u8 = 0x30;
    pub const REGISTER_NOTIFICATION: u8 = 0x31;
    pub const SET_ABSOLUTE_VOLUME: u8 = 0x50;
}

/// Événements AVRCP.
pub mod event {
    pub const PLAYBACK_STATUS_CHANGED: u8 = 0x01;
    pub const TRACK_CHANGED: u8 = 0x02;
    pub const VOLUME_CHANGED: u8 = 0x0D;
}

/// Codes d'erreur AVRCP.
pub mod error {
    pub const INVALID_COMMAND: u8 = 0x00;
    pub const INVALID_PARAMETER: u8 = 0x01;
}

/// Contenu d'une trame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    UnitInfo,
    SubunitInfo,
    /// Touche de télécommande et son état.
    PassThrough {
        key: u8,
        pressed: bool,
    },
    Avrcp {
        pdu: u8,
        params: Vec<u8>,
    },
    /// Commande non reconnue, renvoyée telle quelle avec « non pris en charge ».
    Other {
        opcode: u8,
        operands: Vec<u8>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub label: u8,
    pub response: bool,
    pub ctype: Ctype,
    pub subunit: u8,
    pub body: Body,
}

const PANEL: u8 = 0x48;
const UNIT: u8 = 0xFF;

impl Frame {
    #[must_use]
    pub fn command(label: u8, ctype: Ctype, pdu: u8, params: Vec<u8>) -> Self {
        Self { label, response: false, ctype, subunit: PANEL, body: Body::Avrcp { pdu, params } }
    }

    #[must_use]
    pub fn reply(&self, ctype: Ctype, body: Body) -> Self {
        Self { label: self.label, response: true, ctype, subunit: self.subunit, body }
    }

    /// Réponse AVRCP à cette commande.
    #[must_use]
    pub fn reply_avrcp(&self, ctype: Ctype, pdu: u8, params: Vec<u8>) -> Self {
        self.reply(ctype, Body::Avrcp { pdu, params })
    }

    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![(self.label << 4) | (u8::from(self.response) << 1)];
        out.extend_from_slice(&PROFILE_ID.to_be_bytes());
        out.push(self.ctype as u8);
        out.push(self.subunit);
        match &self.body {
            Body::UnitInfo => out.extend([0x30, 0x07, PANEL, 0x00, 0x19, 0x58]),
            Body::SubunitInfo => out.extend([0x31, 0x07, PANEL, 0xFF, 0xFF, 0xFF]),
            Body::PassThrough { key, pressed } => out.extend([0x7C, (key & 0x7F) | (u8::from(!pressed) << 7), 0]),
            Body::Avrcp { pdu, params } => {
                out.push(0x00);
                out.extend_from_slice(&COMPANY_SIG);
                out.extend([*pdu, 0]);
                out.extend_from_slice(&(params.len() as u16).to_be_bytes());
                out.extend_from_slice(params);
            }
            Body::Other { opcode, operands } => {
                out.push(*opcode);
                out.extend_from_slice(operands);
            }
        }
        out
    }

    fn parse(label: u8, response: bool, data: &[u8]) -> Result<Self, ParseError> {
        let mut r = Reader::new(data);
        let ctype = Ctype::from_u8(r.u8()? & 0x0F)?;
        let subunit = r.u8()?;
        let opcode = r.u8()?;
        let body = match opcode {
            0x30 if subunit == UNIT => Body::UnitInfo,
            0x31 if subunit == UNIT => Body::SubunitInfo,
            0x7C => {
                let key = r.u8()?;
                Body::PassThrough { key: key & 0x7F, pressed: key & 0x80 == 0 }
            }
            0x00 if r.remaining() >= 7 && data[3..6] == COMPANY_SIG => {
                r.bytes(3)?;
                let pdu = r.u8()?;
                r.u8()?; // fragmentation AVRCP : jamais utilisée par les commandes prises en charge
                let len = r.u16_be()?;
                Body::Avrcp { pdu, params: r.bytes(len.into())?.to_vec() }
            }
            _ => Body::Other { opcode, operands: r.rest().to_vec() },
        };
        Ok(Self { label, response, ctype, subunit, body })
    }
}

/// Réassemble les paquets AVCTP.
#[derive(Debug, Default)]
pub struct Assembler {
    pending: Option<(u8, bool, Vec<u8>)>,
}

/// Résultat du décodage d'un paquet.
#[derive(Debug, PartialEq, Eq)]
pub enum Incoming {
    Frame(Frame),
    /// Le message continue dans le paquet suivant.
    Partial,
    /// Commande destinée à un autre profil : réponse à renvoyer.
    WrongProfile(Vec<u8>),
}

impl Assembler {
    pub fn push(&mut self, packet: &[u8]) -> Result<Incoming, ParseError> {
        let mut r = Reader::new(packet);
        let header = r.u8()?;
        let (label, response) = (header >> 4, header & 0x02 != 0);
        let kind = (header >> 2) & 0x03;
        if kind <= 1 {
            if kind == 1 {
                r.u8()?; // nombre de paquets
            }
            let profile = r.u16_be()?;
            if profile != PROFILE_ID {
                let [a, b] = profile.to_be_bytes();
                return Ok(Incoming::WrongProfile(vec![(label << 4) | 0x03, a, b]));
            }
            if kind == 0 {
                return Frame::parse(label, response, r.rest()).map(Incoming::Frame);
            }
            self.pending = Some((label, response, r.rest().to_vec()));
            return Ok(Incoming::Partial);
        }
        let (start, response, mut data) = self.pending.take().ok_or(ParseError("fragment AVCTP orphelin"))?;
        data.extend_from_slice(r.rest());
        if start != label || data.len() > MAX_MESSAGE {
            return Err(ParseError("fragment AVCTP inattendu"));
        }
        if kind == 3 {
            return Frame::parse(label, response, &data).map(Incoming::Frame);
        }
        self.pending = Some((label, response, data));
        Ok(Incoming::Partial)
    }
}

/// Touche du noyau correspondant à une touche de télécommande.
#[must_use]
pub fn key_code(key: u8) -> Option<u16> {
    Some(match key {
        0x41 => 115, // KEY_VOLUMEUP
        0x42 => 114, // KEY_VOLUMEDOWN
        0x43 => 113, // KEY_MUTE
        0x44 => 200, // KEY_PLAYCD
        0x45 => 166, // KEY_STOPCD
        0x46 => 201, // KEY_PAUSECD
        0x48 => 168, // KEY_REWIND
        0x49 => 208, // KEY_FASTFORWARD
        0x4B => 163, // KEY_NEXTSONG
        0x4C => 165, // KEY_PREVIOUSSONG
        _ => return None,
    })
}

/// Toutes les touches que [`key_code`] peut rendre.
pub const KEY_CODES: [u16; 10] = [113, 114, 115, 163, 165, 166, 168, 200, 201, 208];

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(packet: &[u8]) -> Frame {
        match Assembler::default().push(packet) {
            Ok(Incoming::Frame(frame)) => frame,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn key_press_and_reply() {
        let press = parse(&[0x20, 0x11, 0x0E, 0x00, 0x48, 0x7C, 0x44, 0x00]);
        assert_eq!(press.body, Body::PassThrough { key: 0x44, pressed: true });
        let reply = press.reply(Ctype::Accepted, press.body.clone());
        assert_eq!(reply.encode(), [0x22, 0x11, 0x0E, 0x09, 0x48, 0x7C, 0x44, 0x00]);
        let release = parse(&[0x20, 0x11, 0x0E, 0x00, 0x48, 0x7C, 0xC4, 0x00]);
        assert_eq!(release.body, Body::PassThrough { key: 0x44, pressed: false });
    }

    #[test]
    fn avrcp_round_trip() {
        let frame =
            Frame::command(3, Ctype::Notify, pdu::REGISTER_NOTIFICATION, vec![event::VOLUME_CHANGED, 0, 0, 0, 0]);
        assert_eq!(parse(&frame.encode()), frame);
    }

    #[test]
    fn fragmented_message() {
        let whole = Frame::command(1, Ctype::Status, pdu::GET_CAPABILITIES, vec![3]).encode();
        let mut assembler = Assembler::default();
        let mut start = vec![0x14, 2];
        start.extend_from_slice(&whole[1..8]);
        assert_eq!(assembler.push(&start), Ok(Incoming::Partial));
        let mut end = vec![0x1C];
        end.extend_from_slice(&whole[8..]);
        assert!(matches!(assembler.push(&end), Ok(Incoming::Frame(_))));
    }

    #[test]
    fn other_profiles_are_refused() {
        assert_eq!(
            Assembler::default().push(&[0x20, 0x11, 0x17, 0]),
            Ok(Incoming::WrongProfile(vec![0x23, 0x11, 0x17]))
        );
    }

    #[test]
    fn every_key_is_declared() {
        for key in 0..=0x7F {
            if let Some(code) = key_code(key) {
                assert!(KEY_CODES.contains(&code));
            }
        }
    }
}
