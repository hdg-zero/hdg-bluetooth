//! Identifiants de services.

use crate::reader::{ParseError, Reader};
use std::{fmt, str::FromStr};

/// UUID sur 128 bits. Les formes courtes (16 et 32 bits) sont étendues avec la base Bluetooth.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Uuid(pub u128);

const BASE: u128 = 0x0000_0000_0000_1000_8000_0080_5F9B_34FB;

impl Uuid {
    #[must_use]
    pub const fn short(value: u32) -> Self {
        Self(((value as u128) << 96) | BASE)
    }

    /// Valeur courte sur 16 bits, si l'UUID appartient à la base Bluetooth.
    #[must_use]
    pub fn as_u16(self) -> Option<u16> {
        self.as_u32().and_then(|v| u16::try_from(v).ok())
    }

    #[must_use]
    pub fn as_u32(self) -> Option<u32> {
        (self.0 & ((1 << 96) - 1) == BASE).then_some((self.0 >> 96) as u32)
    }

    /// Lit un UUID petit-boutiste de 2, 4 ou 16 octets (EIR, ATT).
    pub fn from_le(data: &[u8]) -> Result<Self, ParseError> {
        let mut r = Reader::new(data);
        match data.len() {
            2 => Ok(Self::short(r.u16_le()?.into())),
            4 => Ok(Self::short(r.u32_le()?)),
            16 => Ok(Self(u128::from_le_bytes(r.array()?))),
            _ => Err(ParseError("longueur d'UUID")),
        }
    }

    /// Lit un UUID gros-boutiste de 2, 4 ou 16 octets (SDP).
    pub fn from_be(data: &[u8]) -> Result<Self, ParseError> {
        let mut r = Reader::new(data);
        match data.len() {
            2 => Ok(Self::short(r.u16_be()?.into())),
            4 => Ok(Self::short(r.u32_be()?)),
            16 => Ok(Self(u128::from_be_bytes(r.array()?))),
            _ => Err(ParseError("longueur d'UUID")),
        }
    }
}

impl fmt::Display for Uuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let v = self.0;
        write!(
            f,
            "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
            (v >> 96) as u32,
            (v >> 80) as u16,
            (v >> 64) as u16,
            (v >> 48) as u16,
            v & 0xFFFF_FFFF_FFFF
        )
    }
}

impl fmt::Debug for Uuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl FromStr for Uuid {
    type Err = ParseError;

    fn from_str(text: &str) -> Result<Self, ParseError> {
        const INVALID: ParseError = ParseError("UUID");
        let digits: String = text.chars().filter(|c| *c != '-').collect();
        if !digits.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(INVALID);
        }
        match digits.len() {
            4 | 8 => u32::from_str_radix(&digits, 16).map(Self::short).map_err(|_| INVALID),
            32 => u128::from_str_radix(&digits, 16).map(Self).map_err(|_| INVALID),
            _ => Err(INVALID),
        }
    }
}

macro_rules! known {
    ($($(#[$doc:meta])* $name:ident = $value:literal, $label:literal;)*) => {
        $($(#[$doc])* pub const $name: Uuid = Uuid::short($value);)*

        /// Nom lisible d'un service connu.
        #[must_use]
        pub fn label(uuid: Uuid) -> Option<&'static str> {
            $(if uuid == $name { return Some($label); })*
            None
        }
    };
}

known! {
    L2CAP = 0x0100, "L2CAP";
    PUBLIC_BROWSE_GROUP = 0x1002, "Groupe public";
    SERIAL_PORT = 0x1101, "Port série";
    OBEX_PUSH = 0x1105, "Envoi de fichiers";
    HEADSET = 0x1108, "Casque (HSP)";
    AUDIO_SOURCE = 0x110A, "Source audio";
    AUDIO_SINK = 0x110B, "Sortie audio";
    AVRCP_TARGET = 0x110C, "Cible télécommande";
    ADVANCED_AUDIO = 0x110D, "Audio avancé (A2DP)";
    AVRCP = 0x110E, "Télécommande (AVRCP)";
    AVRCP_CONTROLLER = 0x110F, "Télécommande";
    HEADSET_AG = 0x1112, "Passerelle casque (HSP)";
    PAN_USER = 0x1115, "Réseau (PANU)";
    PAN_NAP = 0x1116, "Point d'accès réseau";
    HANDSFREE = 0x111E, "Mains libres (HFP)";
    HANDSFREE_AG = 0x111F, "Passerelle mains libres (HFP)";
    HID = 0x1124, "Périphérique de saisie";
    HEADSET_HS = 0x1131, "Casque (HSP)";
    PNP_INFORMATION = 0x1200, "Identification";
    GENERIC_AUDIO = 0x1203, "Audio générique";
    GENERIC_ACCESS = 0x1800, "Accès générique";
    GENERIC_ATTRIBUTE = 0x1801, "Attribut générique";
    DEVICE_INFORMATION = 0x180A, "Informations";
    BATTERY = 0x180F, "Batterie";
    HOGP = 0x1812, "Périphérique de saisie (LE)";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_uuid_round_trip() {
        assert_eq!(AUDIO_SINK.to_string(), "0000110b-0000-1000-8000-00805f9b34fb");
        assert_eq!("0000110b-0000-1000-8000-00805f9b34fb".parse(), Ok(AUDIO_SINK));
        assert_eq!(AUDIO_SINK.as_u16(), Some(0x110B));
        assert_eq!(Uuid(1).as_u16(), None);
        assert_eq!(Uuid::from_le(&[0x0B, 0x11]), Ok(AUDIO_SINK));
        assert_eq!(Uuid::from_be(&[0x11, 0x0B]), Ok(AUDIO_SINK));
        assert!(Uuid::from_le(&[1, 2, 3]).is_err());
    }
}
