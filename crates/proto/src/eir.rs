//! Données d'annonce (EIR en BR/EDR, AD en LE).

use crate::{text::is_deceptive, uuid::Uuid};

/// Champs utiles d'une annonce.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Eir {
    pub name: Option<String>,
    /// Le nom reçu est complet, et non abrégé.
    pub name_complete: bool,
    pub flags: Option<u8>,
    pub class: Option<u32>,
    pub appearance: Option<u16>,
    pub tx_power: Option<i8>,
    pub uuids: Vec<Uuid>,
    pub manufacturer: Vec<(u16, Vec<u8>)>,
    pub service_data: Vec<(Uuid, Vec<u8>)>,
}

impl Eir {
    /// Lit les champs reconnus. Une fin tronquée met fin à la lecture : les annonces mal formées sont
    /// courantes, et ce qui précède reste exploitable.
    #[must_use]
    pub fn parse(mut data: &[u8]) -> Self {
        let mut eir = Self::default();
        while let Some((&len, rest)) = data.split_first() {
            let Some((field, next)) = rest.split_at_checked(len.into()) else { break };
            let Some((&kind, value)) = field.split_first() else { break };
            data = next;
            eir.field(kind, value);
        }
        eir
    }

    fn field(&mut self, kind: u8, value: &[u8]) {
        match kind {
            0x01 => self.flags = value.first().copied(),
            0x02 | 0x03 => self.add_uuids(value, 2),
            0x04 | 0x05 => self.add_uuids(value, 4),
            0x06 | 0x07 => self.add_uuids(value, 16),
            0x08 if !self.name_complete => self.name = text(value),
            0x09 => {
                self.name = text(value);
                self.name_complete = self.name.is_some();
            }
            0x0A => self.tx_power = value.first().map(|v| i8::from_le_bytes([*v])),
            0x0D => {
                if let [a, b, c] = *value {
                    self.class = Some(u32::from_le_bytes([a, b, c, 0]));
                }
            }
            0x16 => self.add_service_data(value, 2),
            0x20 => self.add_service_data(value, 4),
            0x21 => self.add_service_data(value, 16),
            0x19 => {
                if let [a, b] = *value {
                    self.appearance = Some(u16::from_le_bytes([a, b]));
                }
            }
            0xFF => {
                if let Some((id, payload)) = value.split_first_chunk::<2>() {
                    self.manufacturer.push((u16::from_le_bytes(*id), payload.to_vec()));
                }
            }
            _ => {}
        }
    }

    fn add_uuids(&mut self, value: &[u8], size: usize) {
        for chunk in value.chunks_exact(size) {
            if let Ok(uuid) = Uuid::from_le(chunk)
                && !self.uuids.contains(&uuid)
            {
                self.uuids.push(uuid);
            }
        }
    }

    fn add_service_data(&mut self, value: &[u8], size: usize) {
        if let Some((id, payload)) = value.split_at_checked(size)
            && let Ok(uuid) = Uuid::from_le(id)
        {
            self.service_data.push((uuid, payload.to_vec()));
        }
    }
}

/// Nettoie un nom reçu par radio : zéros finaux et caractères trompeurs retirés.
#[must_use]
pub fn text(value: &[u8]) -> Option<String> {
    let end = value.iter().position(|b| *b == 0).unwrap_or(value.len());
    let name: String = String::from_utf8_lossy(&value[..end]).chars().filter(|c| !is_deceptive(*c)).collect();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uuid;

    #[test]
    fn typical_advertisement() {
        let data = [
            2, 0x01, 0x06, 5, 0x03, 0x12, 0x18, 0x0F, 0x18, 4, 0x09, b'K', b'e', b'y', 3, 0x19, 0xC1, 0x03, 5, 0xFF,
            0x4C, 0x00, 1, 2,
        ];
        let eir = Eir::parse(&data);
        assert_eq!(eir.name.as_deref(), Some("Key"));
        assert!(eir.name_complete);
        assert_eq!(eir.uuids, [uuid::HOGP, uuid::BATTERY]);
        assert_eq!(eir.appearance, Some(961));
        assert_eq!(eir.manufacturer, [(0x004C, vec![1, 2])]);
    }

    #[test]
    fn complete_name_wins_over_short_name() {
        let eir = Eir::parse(&[3, 0x09, b'A', b'B', 2, 0x08, b'A']);
        assert_eq!(eir.name.as_deref(), Some("AB"));
    }

    #[test]
    fn truncated_data_keeps_what_was_read() {
        assert_eq!(Eir::parse(&[2, 0x0A, 0xFC, 9, 0x09, b'x']).tx_power, Some(-4));
        assert_eq!(Eir::parse(&[0, 0, 0]), Eir::default());
    }

    #[test]
    fn names_are_sanitised() {
        assert_eq!(text(b"Casque\x1b[31m\0abc").as_deref(), Some("Casque[31m"));
        assert_eq!(text("Casque\u{202E}\u{2028}".as_bytes()).as_deref(), Some("Casque"));
        assert_eq!(text(b"\0\0"), None);
    }
}
