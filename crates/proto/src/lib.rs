//! Protocoles Bluetooth utilisés par hdg-bluetooth.
//!
//! Tout ce qui vient de la radio passe par cette bibliothèque avant d'atteindre le démon. Elle ne fait donc
//! aucune entrée/sortie, n'utilise pas `unsafe`, et ne panique sur aucune entrée : chaque décodeur rend une
//! [`ParseError`] quand les octets sont incomplets ou incohérents.
#![forbid(unsafe_code)]

pub mod addr;
pub mod att;
pub mod avctp;
pub mod avdtp;
pub mod class;
pub mod eir;
pub mod mgmt;
pub mod obex;
pub mod reader;
pub mod sdp;
mod text;
pub mod uuid;

pub use addr::{AddrType, BdAddr};
pub use reader::{ParseError, Reader};
pub use uuid::Uuid;
