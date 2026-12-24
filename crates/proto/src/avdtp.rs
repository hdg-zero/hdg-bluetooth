//! Signalisation AVDTP : négociation des flux audio A2DP.

use crate::reader::{ParseError, Reader};

pub const PSM: u16 = 25;
/// Version annoncée : 1.3, la première avec `Get All Capabilities` et le retour de délai.
pub const VERSION: u16 = 0x0103;

/// Commande de signalisation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Signal {
    Discover = 0x01,
    GetCapabilities = 0x02,
    SetConfiguration = 0x03,
    GetConfiguration = 0x04,
    Reconfigure = 0x05,
    Open = 0x06,
    Start = 0x07,
    Close = 0x08,
    Suspend = 0x09,
    Abort = 0x0A,
    SecurityControl = 0x0B,
    GetAllCapabilities = 0x0C,
    DelayReport = 0x0D,
}

impl Signal {
    fn from_u8(value: u8) -> Option<Self> {
        Some(match value {
            0x01 => Self::Discover,
            0x02 => Self::GetCapabilities,
            0x03 => Self::SetConfiguration,
            0x04 => Self::GetConfiguration,
            0x05 => Self::Reconfigure,
            0x06 => Self::Open,
            0x07 => Self::Start,
            0x08 => Self::Close,
            0x09 => Self::Suspend,
            0x0A => Self::Abort,
            0x0B => Self::SecurityControl,
            0x0C => Self::GetAllCapabilities,
            0x0D => Self::DelayReport,
            _ => return None,
        })
    }
}

/// Codes d'erreur renvoyés à l'autre côté.
pub mod error {
    pub const BAD_LENGTH: u8 = 0x11;
    pub const BAD_ACP_SEID: u8 = 0x12;
    pub const SEP_IN_USE: u8 = 0x13;
    pub const BAD_SERVICE_CATEGORY: u8 = 0x17;
    pub const NOT_SUPPORTED_COMMAND: u8 = 0x19;
    pub const UNSUPPORTED_CONFIGURATION: u8 = 0x29;
    pub const BAD_STATE: u8 = 0x31;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Command,
    GeneralReject,
    Accept,
    Reject,
}

/// Message complet, réassemblé si besoin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub label: u8,
    pub kind: Kind,
    /// Identifiant brut, conservé pour refuser proprement une commande inconnue.
    pub signal_id: u8,
    pub payload: Vec<u8>,
}

impl Message {
    #[must_use]
    pub fn command(label: u8, signal: Signal, payload: Vec<u8>) -> Self {
        Self { label, kind: Kind::Command, signal_id: signal as u8, payload }
    }

    #[must_use]
    pub fn accept(&self, payload: Vec<u8>) -> Self {
        Self { label: self.label, kind: Kind::Accept, signal_id: self.signal_id, payload }
    }

    #[must_use]
    pub fn reject(&self, payload: Vec<u8>) -> Self {
        Self { label: self.label, kind: Kind::Reject, signal_id: self.signal_id, payload }
    }

    #[must_use]
    pub fn general_reject(&self) -> Self {
        Self { label: self.label, kind: Kind::GeneralReject, signal_id: self.signal_id, payload: Vec::new() }
    }

    #[must_use]
    pub fn signal(&self) -> Option<Signal> {
        Signal::from_u8(self.signal_id)
    }

    /// Découpe le message en paquets d'au plus `mtu` octets.
    #[must_use]
    pub fn encode(&self, mtu: usize) -> Vec<Vec<u8>> {
        let mtu = mtu.max(8);
        let kind = match self.kind {
            Kind::Command => 0,
            Kind::GeneralReject => 1,
            Kind::Accept => 2,
            Kind::Reject => 3,
        };
        let header = |packet: u8| (self.label << 4) | (packet << 2) | kind;
        if self.payload.len() + 2 <= mtu {
            let mut out = vec![header(0), self.signal_id];
            out.extend_from_slice(&self.payload);
            return vec![out];
        }
        let (first, rest) = self.payload.split_at(mtu - 3);
        let chunks: Vec<&[u8]> = rest.chunks(mtu - 1).collect();
        let mut packets = vec![[&[header(1), (chunks.len() + 1) as u8, self.signal_id], first].concat()];
        for (i, chunk) in chunks.iter().enumerate() {
            let packet = if i + 1 == chunks.len() { 3 } else { 2 };
            packets.push([&[header(packet)], *chunk].concat());
        }
        packets
    }
}

/// Réassemble les messages fragmentés.
#[derive(Debug, Default)]
pub struct Assembler {
    pending: Option<(Message, u8)>,
}

impl Assembler {
    /// Rend un message dès qu'il est complet.
    pub fn push(&mut self, packet: &[u8]) -> Result<Option<Message>, ParseError> {
        let mut r = Reader::new(packet);
        let header = r.u8()?;
        let label = header >> 4;
        let kind = match header & 0x03 {
            0 => Kind::Command,
            1 => Kind::GeneralReject,
            2 => Kind::Accept,
            _ => Kind::Reject,
        };
        match (header >> 2) & 0x03 {
            0 => {
                self.pending = None;
                let signal_id = r.u8()? & 0x3F;
                Ok(Some(Message { label, kind, signal_id, payload: r.rest().to_vec() }))
            }
            1 => {
                let count = r.u8()?;
                let signal_id = r.u8()? & 0x3F;
                let message = Message { label, kind, signal_id, payload: r.rest().to_vec() };
                self.pending = Some((message, count.saturating_sub(1)));
                Ok(None)
            }
            packet => {
                let (mut message, left) = self.pending.take().ok_or(ParseError("fragment AVDTP orphelin"))?;
                if message.label != label || left == 0 || (packet == 3) != (left == 1) {
                    return Err(ParseError("fragment AVDTP inattendu"));
                }
                message.payload.extend_from_slice(r.rest());
                if packet == 3 {
                    return Ok(Some(message));
                }
                self.pending = Some((message, left - 1));
                Ok(None)
            }
        }
    }
}

/// Rôle d'un point de terminaison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Source,
    Sink,
}

/// Point de terminaison découvert ou annoncé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Endpoint {
    pub seid: u8,
    pub in_use: bool,
    pub audio: bool,
    pub role: Role,
}

#[must_use]
pub fn encode_endpoints(endpoints: &[Endpoint]) -> Vec<u8> {
    endpoints
        .iter()
        .flat_map(|e| {
            let media = if e.audio { 0 } else { 1 << 4 };
            [(e.seid << 2) | (u8::from(e.in_use) << 1), media | (u8::from(e.role == Role::Sink) << 3)]
        })
        .collect()
}

#[must_use]
pub fn parse_endpoints(data: &[u8]) -> Vec<Endpoint> {
    let (entries, _) = data.as_chunks();
    entries
        .iter()
        .map(|&[seid, media]| Endpoint {
            seid: seid >> 2,
            in_use: seid & 0x02 != 0,
            audio: media >> 4 == 0,
            role: if media & 0x08 != 0 { Role::Sink } else { Role::Source },
        })
        .filter(|e| (1..=0x3E).contains(&e.seid))
        .collect()
}

pub mod category {
    pub const MEDIA_TRANSPORT: u8 = 1;
    pub const MEDIA_CODEC: u8 = 7;
    pub const DELAY_REPORTING: u8 = 8;
}

/// Codec et ses paramètres, tels que PipeWire les manipule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Codec {
    pub kind: u8,
    pub info: Vec<u8>,
}

impl Codec {
    pub const VENDOR: u8 = 0xFF;

    /// Même algorithme de compression, sans comparer les paramètres.
    #[must_use]
    pub fn same_format(&self, other: &Self) -> bool {
        self.kind == other.kind && (self.kind != Self::VENDOR || self.info.get(..6) == other.info.get(..6))
    }
}

/// Capacités ou configuration d'un flux.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub codec: Option<Codec>,
    pub delay_reporting: bool,
    pub media_transport: bool,
}

impl Capabilities {
    #[must_use]
    pub fn new(codec: Codec, delay_reporting: bool) -> Self {
        Self { codec: Some(codec), delay_reporting, media_transport: true }
    }

    pub fn parse(data: &[u8]) -> Result<Self, ParseError> {
        let mut r = Reader::new(data);
        let mut caps = Self::default();
        while !r.is_empty() {
            let kind = r.u8()?;
            let len = r.u8()?;
            let value = r.bytes(len.into())?;
            match (kind, value) {
                (category::MEDIA_TRANSPORT, _) => caps.media_transport = true,
                (category::DELAY_REPORTING, _) => caps.delay_reporting = true,
                (category::MEDIA_CODEC, [media, codec, info @ ..]) if media >> 4 == 0 => {
                    caps.codec = Some(Codec { kind: *codec, info: info.to_vec() });
                }
                _ => {}
            }
        }
        Ok(caps)
    }

    /// `all` ajoute les catégories inconnues des appareils antérieurs à AVDTP 1.3.
    #[must_use]
    pub fn encode(&self, all: bool) -> Vec<u8> {
        let mut out = Vec::new();
        if self.media_transport {
            out.extend([category::MEDIA_TRANSPORT, 0]);
        }
        if let Some(codec) = &self.codec {
            out.extend([category::MEDIA_CODEC, codec.info.len() as u8 + 2, 0, codec.kind]);
            out.extend_from_slice(&codec.info);
        }
        if all && self.delay_reporting {
            out.extend([category::DELAY_REPORTING, 0]);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capabilities_round_trip() {
        let caps = Capabilities::new(Codec { kind: 0, info: vec![0xFF, 0xFF, 2, 53] }, true);
        assert_eq!(caps.encode(true), [1, 0, 7, 6, 0, 0, 0xFF, 0xFF, 2, 53, 8, 0]);
        assert_eq!(Capabilities::parse(&caps.encode(true)), Ok(caps.clone()));
        assert!(!Capabilities::parse(&caps.encode(false)).unwrap().delay_reporting);
        assert!(Capabilities::parse(&[7, 9, 0]).is_err());
    }

    #[test]
    fn fragmentation_round_trip() {
        for len in [0, 5, 46, 47, 48, 93, 94, 500] {
            let message = Message::command(5, Signal::SetConfiguration, (0..len).map(|i| i as u8).collect());
            let packets = message.encode(48);
            assert!(packets.iter().all(|p| p.len() <= 48));
            let mut assembler = Assembler::default();
            let (last, head) = packets.split_last().unwrap();
            for packet in head {
                assert_eq!(assembler.push(packet), Ok(None));
            }
            assert_eq!(assembler.push(last), Ok(Some(message)));
        }
    }

    #[test]
    fn orphan_fragments_are_rejected() {
        assert!(Assembler::default().push(&[0x08, 1, 2]).is_err());
    }

    #[test]
    fn vendor_codecs_compare_their_identifier() {
        let ldac = Codec { kind: 0xFF, info: vec![0x2D, 1, 0, 0, 0xAA, 0, 1, 2] };
        let aptx = Codec { kind: 0xFF, info: vec![0x4F, 0, 0, 0, 1, 0, 1] };
        assert!(ldac.same_format(&ldac.clone()) && !ldac.same_format(&aptx));
    }

    #[test]
    fn endpoints_round_trip() {
        let list = [
            Endpoint { seid: 1, in_use: false, audio: true, role: Role::Sink },
            Endpoint { seid: 2, in_use: true, audio: true, role: Role::Source },
        ];
        assert_eq!(parse_endpoints(&encode_endpoints(&list)), list);
    }
}
