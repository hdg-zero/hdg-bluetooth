//! Forme textuelle des adresses et des UUID dans les fichiers JSON, et textes reçus par radio.

use crate::{addr::BdAddr, uuid::Uuid};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

macro_rules! as_text {
    ($($name:ty),*) => {$(
        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                String::deserialize(deserializer)?.parse().map_err(D::Error::custom)
            }
        }
    )*};
}
as_text!(BdAddr, Uuid);

/// Caractère sans forme visible, capable de tromper sur le texte qui l'entoure : commandes de terminal, sauts de ligne,
/// et inversions du sens de lecture, qui font passer `photo\u{202E}gpj.exe` pour une image.
#[must_use]
pub fn is_deceptive(c: char) -> bool {
    const DIRECTIONS: [char; 3] = ['\u{061C}', '\u{200E}', '\u{200F}'];
    c.is_control() || DIRECTIONS.contains(&c) || matches!(c, '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}
