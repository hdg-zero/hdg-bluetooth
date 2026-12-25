//! Échange de fichiers OBEX, limité au profil « Object Push ».

use crate::{
    reader::{ParseError, Reader},
    text::is_deceptive,
};

/// Taille de paquet proposée. RFCOMM découpe ensuite selon son propre MTU.
pub const PREFERRED_PACKET: u16 = 0x7FFF;
/// Plus petite taille permise par la norme.
pub const MIN_PACKET: u16 = 255;

pub mod op {
    pub const CONNECT: u8 = 0x80;
    pub const DISCONNECT: u8 = 0x81;
    pub const PUT: u8 = 0x02;
    pub const PUT_FINAL: u8 = 0x82;
    pub const GET: u8 = 0x03;
    pub const GET_FINAL: u8 = 0x83;
    pub const SET_PATH: u8 = 0x85;
    pub const ABORT: u8 = 0xFF;
}

pub mod status {
    pub const CONTINUE: u8 = 0x90;
    pub const SUCCESS: u8 = 0xA0;
    pub const BAD_REQUEST: u8 = 0xC0;
    pub const FORBIDDEN: u8 = 0xC3;
    pub const NOT_FOUND: u8 = 0xC4;
    pub const NOT_IMPLEMENTED: u8 = 0xD1;
    pub const DATABASE_FULL: u8 = 0xE0;
}

/// En-tête d'un paquet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Header {
    Name(String),
    Length(u32),
    Kind(Vec<u8>),
    Body(Vec<u8>),
    EndOfBody(Vec<u8>),
    ConnectionId(u32),
    Other(u8),
}

impl Header {
    fn encode(&self, out: &mut Vec<u8>) {
        let sized = |out: &mut Vec<u8>, id: u8, data: &[u8]| {
            out.push(id);
            out.extend_from_slice(&(data.len() as u16 + 3).to_be_bytes());
            out.extend_from_slice(data);
        };
        match self {
            Self::Name(name) => {
                let data: Vec<u8> = name.encode_utf16().chain([0]).flat_map(u16::to_be_bytes).collect();
                sized(out, 0x01, &data);
            }
            Self::Kind(data) => sized(out, 0x42, data),
            Self::Body(data) => sized(out, 0x48, data),
            Self::EndOfBody(data) => sized(out, 0x49, data),
            Self::Length(value) => {
                out.push(0xC3);
                out.extend_from_slice(&value.to_be_bytes());
            }
            Self::ConnectionId(value) => {
                out.push(0xCB);
                out.extend_from_slice(&value.to_be_bytes());
            }
            Self::Other(_) => {}
        }
    }

    fn parse(r: &mut Reader<'_>) -> Result<Self, ParseError> {
        let id = r.u8()?;
        match id >> 6 {
            0 | 1 => {
                let len = usize::from(r.u16_be()?).checked_sub(3).ok_or(ParseError("en-tête OBEX"))?;
                let data = r.bytes(len)?;
                Ok(match id {
                    0x01 => {
                        let units = data.as_chunks().0.iter().copied().map(u16::from_be_bytes);
                        let units: Vec<u16> = units.take_while(|u| *u != 0).collect();
                        Self::Name(String::from_utf16_lossy(&units))
                    }
                    0x42 => Self::Kind(data.to_vec()),
                    0x48 => Self::Body(data.to_vec()),
                    0x49 => Self::EndOfBody(data.to_vec()),
                    _ => Self::Other(id),
                })
            }
            2 => r.u8().map(|_| Self::Other(id)),
            _ => {
                let value = r.u32_be()?;
                Ok(match id {
                    0xC3 => Self::Length(value),
                    0xCB => Self::ConnectionId(value),
                    _ => Self::Other(id),
                })
            }
        }
    }
}

/// Requête ou réponse complète.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub code: u8,
    /// Taille maximale annoncée, présente à la connexion seulement.
    pub max_packet: Option<u16>,
    pub headers: Vec<Header>,
}

impl Packet {
    #[must_use]
    pub fn new(code: u8, headers: Vec<Header>) -> Self {
        Self { code, max_packet: None, headers }
    }

    /// Requête ou réponse de connexion.
    #[must_use]
    pub fn connect(code: u8, max_packet: u16) -> Self {
        Self { code, max_packet: Some(max_packet), headers: Vec::new() }
    }

    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![self.code, 0, 0];
        if let Some(max) = self.max_packet {
            out.extend([0x10, 0x00]); // version 1.0, aucun drapeau
            out.extend_from_slice(&max.to_be_bytes());
        }
        for header in &self.headers {
            header.encode(&mut out);
        }
        let len = u16::try_from(out.len()).expect("un paquet OBEX tient sur 16 bits");
        out[1..3].copy_from_slice(&len.to_be_bytes());
        out
    }

    /// Longueur totale annoncée par les trois premiers octets.
    #[must_use]
    pub fn announced_len(head: [u8; 3]) -> usize {
        usize::from(u16::from_be_bytes([head[1], head[2]]))
    }

    /// `connect` indique un paquet de connexion, qui porte quatre octets de plus.
    pub fn parse(data: &[u8], connect: bool) -> Result<Self, ParseError> {
        let mut r = Reader::new(data);
        let code = r.u8()?;
        if usize::from(r.u16_be()?) != data.len() {
            return Err(ParseError("longueur de paquet OBEX"));
        }
        let max_packet = if connect {
            r.bytes(2)?;
            Some(r.u16_be()?.max(MIN_PACKET))
        } else {
            if code == op::SET_PATH {
                r.bytes(2)?;
            }
            None
        };
        let mut headers = Vec::new();
        while !r.is_empty() {
            headers.push(Header::parse(&mut r)?);
        }
        Ok(Self { code, max_packet, headers })
    }

    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.headers.iter().find_map(|h| match h {
            Header::Name(name) => Some(name.as_str()),
            _ => None,
        })
    }

    #[must_use]
    pub fn length(&self) -> Option<u32> {
        self.headers.iter().find_map(|h| match h {
            Header::Length(len) => Some(*len),
            _ => None,
        })
    }

    /// Données du paquet, et si ce sont les dernières.
    #[must_use]
    pub fn body(&self) -> (Vec<u8>, bool) {
        let (mut data, mut last) = (Vec::new(), false);
        for header in &self.headers {
            match header {
                Header::Body(part) => data.extend_from_slice(part),
                Header::EndOfBody(part) => {
                    data.extend_from_slice(part);
                    last = true;
                }
                _ => {}
            }
        }
        (data, last)
    }
}

/// Réduit un nom reçu à un nom de fichier sûr : ni chemin, ni fichier caché, ni caractère trompeur.
#[must_use]
pub fn safe_file_name(name: &str) -> String {
    const MAX_BYTES: usize = 200;
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let mut clean: String = base.chars().map(|c| if is_deceptive(c) { '_' } else { c }).collect();
    clean = clean.trim().trim_start_matches('.').to_owned();
    if clean.len() > MAX_BYTES {
        // L'extension est conservée : elle décide de l'application qui ouvrira le fichier.
        let extension = clean.rfind('.').map(|i| clean[i..].to_owned()).filter(|e| e.len() <= 16).unwrap_or_default();
        let mut end = MAX_BYTES - extension.len();
        while !clean.is_char_boundary(end) {
            end -= 1;
        }
        clean.truncate(end);
        clean.push_str(&extension);
    }
    if clean.is_empty() { "fichier".to_owned() } else { clean }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_round_trip() {
        let packet = Packet::new(
            op::PUT_FINAL,
            vec![Header::Name("été.txt".into()), Header::Length(3), Header::EndOfBody(b"abc".to_vec())],
        );
        let parsed = Packet::parse(&packet.encode(), false).unwrap();
        assert_eq!(parsed, packet);
        assert_eq!(parsed.name(), Some("été.txt"));
        assert_eq!(parsed.body(), (b"abc".to_vec(), true));
    }

    #[test]
    fn connect_round_trip() {
        let packet = Packet::connect(op::CONNECT, 4096);
        assert_eq!(packet.encode(), [0x80, 0, 7, 0x10, 0, 0x10, 0]);
        assert_eq!(Packet::parse(&packet.encode(), true), Ok(packet));
    }

    #[test]
    fn invalid_lengths_are_rejected() {
        assert!(Packet::parse(&[0x82, 0, 9, 0x48, 0, 1], false).is_err());
        assert!(Packet::parse(&[0x82, 0, 6, 0x48, 0, 1], false).is_err());
    }

    #[test]
    fn received_names_cannot_escape_the_folder() {
        assert_eq!(safe_file_name("../../.bashrc"), "bashrc");
        assert_eq!(safe_file_name("C:\\Users\\x\\photo.jpg"), "photo.jpg");
        assert_eq!(safe_file_name("a\nb"), "a_b");
        assert_eq!(safe_file_name("photo\u{202E}gpj.exe"), "photo_gpj.exe");
        for name in ["", "..", "/", ".", "  "] {
            assert_eq!(safe_file_name(name), "fichier");
        }
        let long = safe_file_name(&format!("{}.tar", "é".repeat(300)));
        assert!(long.len() <= 200 && long.ends_with(".tar"));
    }
}
