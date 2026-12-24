//! Adresses Bluetooth.

use crate::reader::ParseError;
use std::{fmt, str::FromStr};

/// Adresse sur 48 bits, dans l'ordre du noyau (octet de poids faible en premier).
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct BdAddr(pub [u8; 6]);

impl BdAddr {
    pub const ANY: Self = Self([0; 6]);

    /// Forme utilisée dans les chemins D-Bus : `AA_BB_CC_DD_EE_FF`.
    #[must_use]
    pub fn path_segment(&self) -> String {
        self.to_string().replace(':', "_")
    }
}

impl fmt::Display for BdAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d, e, g] = self.0;
        write!(f, "{g:02X}:{e:02X}:{d:02X}:{c:02X}:{b:02X}:{a:02X}")
    }
}

impl fmt::Debug for BdAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl FromStr for BdAddr {
    type Err = ParseError;

    fn from_str(text: &str) -> Result<Self, ParseError> {
        const INVALID: ParseError = ParseError("adresse Bluetooth");
        let mut addr = [0; 6];
        let mut parts = text.split([':', '_', '-']);
        for byte in addr.iter_mut().rev() {
            let part = parts.next().ok_or(INVALID)?;
            if part.len() != 2 || !part.bytes().all(|c| c.is_ascii_hexdigit()) {
                return Err(INVALID);
            }
            *byte = u8::from_str_radix(part, 16).map_err(|_| INVALID)?;
        }
        match parts.next() {
            None => Ok(Self(addr)),
            Some(_) => Err(INVALID),
        }
    }
}

/// Transport et nature d'une adresse, avec les valeurs du noyau (`BDADDR_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum AddrType {
    BrEdr = 0,
    LePublic = 1,
    LeRandom = 2,
}

impl AddrType {
    #[must_use]
    pub fn is_le(self) -> bool {
        self != Self::BrEdr
    }

    /// Valeur de la propriété D-Bus `AddressType`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BrEdr | Self::LePublic => "public",
            Self::LeRandom => "random",
        }
    }
}

impl TryFrom<u8> for AddrType {
    type Error = ParseError;

    fn try_from(value: u8) -> Result<Self, ParseError> {
        match value {
            0 => Ok(Self::BrEdr),
            1 => Ok(Self::LePublic),
            2 => Ok(Self::LeRandom),
            _ => Err(ParseError("type d'adresse")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_round_trip() {
        let addr: BdAddr = "00:1A:7D:DA:71:0F".parse().unwrap();
        assert_eq!(addr.0, [0x0F, 0x71, 0xDA, 0x7D, 0x1A, 0x00]);
        assert_eq!(addr.to_string(), "00:1A:7D:DA:71:0F");
        assert_eq!(addr.path_segment(), "00_1A_7D_DA_71_0F");
        assert_eq!("00_1a_7d_da_71_0f".parse(), Ok(addr));
    }

    #[test]
    fn invalid_addresses_are_rejected() {
        for text in ["", "00:11:22:33:44", "00:11:22:33:44:55:66", "00:11:22:33:44:+5", "zz:11:22:33:44:55"] {
            assert!(text.parse::<BdAddr>().is_err(), "{text}");
        }
    }
}
