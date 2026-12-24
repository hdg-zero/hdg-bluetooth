//! Claviers et souris LE : périphérique d'entrée alimenté depuis l'espace utilisateur (`/dev/uhid`).

use super::{fill, watch};
use std::{fs::OpenOptions, io, io::Write, os::unix::fs::OpenOptionsExt};
use tokio::io::{Interest, unix::AsyncFd};

const DESTROY: u32 = 1;
const OUTPUT: u32 = 6;
const GET_REPORT: u32 = 9;
const GET_REPORT_REPLY: u32 = 10;
const CREATE2: u32 = 11;
const INPUT2: u32 = 12;
const SET_REPORT: u32 = 13;
const SET_REPORT_REPLY: u32 = 14;

const DATA_MAX: usize = 4096;
/// Taille de `struct uhid_event`, dictée par `uhid_create2_req`.
const EVENT_SIZE: usize = 4 + 128 + 64 + 64 + 2 + 2 + 16 + DATA_MAX;
const BUS_BLUETOOTH: u16 = 5;

/// Demande du noyau.
#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    /// Rapport de sortie, comme les voyants d'un clavier. Le premier octet est l'identifiant du rapport.
    Output {
        kind: u8,
        data: Vec<u8>,
    },
    Get {
        id: u32,
        report: u8,
        kind: u8,
    },
    Set {
        id: u32,
        report: u8,
        kind: u8,
        data: Vec<u8>,
    },
    Other,
}

#[derive(Debug)]
pub struct Uhid(AsyncFd<std::fs::File>);

/// Identité présentée au noyau.
#[derive(Debug, Clone, Copy)]
pub struct Identity<'a> {
    pub name: &'a str,
    pub address: &'a str,
    pub vendor: u16,
    pub product: u16,
    pub version: u16,
    pub country: u8,
}

impl Uhid {
    pub fn create(identity: Identity<'_>, descriptor: &[u8]) -> io::Result<Self> {
        if descriptor.is_empty() || descriptor.len() > DATA_MAX {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "descripteur de rapports HID"));
        }
        let file = OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK).open("/dev/uhid")?;
        let device = Self(watch(file, Interest::READABLE)?);
        device.write(CREATE2, |event| {
            fill(&mut event[..128], identity.name);
            fill(&mut event[128..192], "bluetooth");
            fill(&mut event[192..256], identity.address);
            event[256..258].copy_from_slice(&(descriptor.len() as u16).to_ne_bytes());
            event[258..260].copy_from_slice(&BUS_BLUETOOTH.to_ne_bytes());
            event[260..264].copy_from_slice(&u32::from(identity.vendor).to_ne_bytes());
            event[264..268].copy_from_slice(&u32::from(identity.product).to_ne_bytes());
            event[268..272].copy_from_slice(&u32::from(identity.version).to_ne_bytes());
            event[272..276].copy_from_slice(&u32::from(identity.country).to_ne_bytes());
            event[276..276 + descriptor.len()].copy_from_slice(descriptor);
        })?;
        Ok(device)
    }

    fn write(&self, kind: u32, body: impl FnOnce(&mut [u8])) -> io::Result<()> {
        let mut event = vec![0u8; EVENT_SIZE];
        event[..4].copy_from_slice(&kind.to_ne_bytes());
        body(&mut event[4..]);
        // uhid accepte toute écriture immédiatement : inutile d'attendre.
        self.0.get_ref().write_all(&event)
    }

    /// Transmet un rapport d'entrée, précédé de son identifiant s'il n'est pas nul.
    pub fn input(&self, report: u8, data: &[u8]) -> io::Result<()> {
        self.write(INPUT2, |event| {
            let prefix = usize::from(report != 0);
            let len = data.len().min(DATA_MAX - prefix);
            event[..2].copy_from_slice(&((len + prefix) as u16).to_ne_bytes());
            event[2] = report;
            event[2 + prefix..2 + prefix + len].copy_from_slice(&data[..len]);
        })
    }

    /// Répond à [`Request::Get`] ; `None` signale un échec.
    pub fn reply_get(&self, id: u32, report: u8, data: Option<&[u8]>) -> io::Result<()> {
        self.write(GET_REPORT_REPLY, |event| {
            event[..4].copy_from_slice(&id.to_ne_bytes());
            let Some(data) = data else {
                event[4..6].copy_from_slice(&(libc::EIO as u16).to_ne_bytes());
                return;
            };
            let prefix = usize::from(report != 0);
            let len = data.len().min(DATA_MAX - prefix);
            event[6..8].copy_from_slice(&((len + prefix) as u16).to_ne_bytes());
            event[8] = report;
            event[8 + prefix..8 + prefix + len].copy_from_slice(&data[..len]);
        })
    }

    pub fn reply_set(&self, id: u32, success: bool) -> io::Result<()> {
        self.write(SET_REPORT_REPLY, |event| {
            event[..4].copy_from_slice(&id.to_ne_bytes());
            let error = if success { 0 } else { libc::EIO as u16 };
            event[4..6].copy_from_slice(&error.to_ne_bytes());
        })
    }

    /// Attend la prochaine demande du noyau.
    pub async fn next(&self) -> io::Result<Request> {
        let mut event = vec![0u8; EVENT_SIZE];
        let len = self.0.async_io(Interest::READABLE, |file| io::Read::read(&mut &*file, &mut event)).await?;
        Ok(parse(&event[..len]).unwrap_or(Request::Other))
    }
}

impl Drop for Uhid {
    fn drop(&mut self) {
        // La fermeture détruirait aussi le périphérique ; la demande explicite évite un délai.
        let _ = self.write(DESTROY, |_| {});
    }
}

fn parse(event: &[u8]) -> Option<Request> {
    let u32_at = |at: usize| Some(u32::from_ne_bytes(event.get(at..at + 4)?.try_into().ok()?));
    let u16_at = |at: usize| Some(usize::from(u16::from_ne_bytes(event.get(at..at + 2)?.try_into().ok()?)));
    Some(match u32_at(0)? {
        OUTPUT => {
            let size = u16_at(4 + DATA_MAX)?;
            Request::Output { kind: *event.get(4 + DATA_MAX + 2)?, data: event.get(4..4 + size)?.to_vec() }
        }
        GET_REPORT => Request::Get { id: u32_at(4)?, report: *event.get(8)?, kind: *event.get(9)? },
        SET_REPORT => {
            let size = u16_at(10)?;
            Request::Set {
                id: u32_at(4)?,
                report: *event.get(8)?,
                kind: *event.get(9)?,
                data: event.get(12..12 + size)?.to_vec(),
            }
        }
        _ => Request::Other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_report() {
        let mut event = vec![0u8; EVENT_SIZE];
        event[..4].copy_from_slice(&OUTPUT.to_ne_bytes());
        event[4..6].copy_from_slice(&[1, 2]);
        event[4 + DATA_MAX..4 + DATA_MAX + 2].copy_from_slice(&2u16.to_ne_bytes());
        event[4 + DATA_MAX + 2] = 1;
        assert_eq!(parse(&event), Some(Request::Output { kind: 1, data: vec![1, 2] }));
        assert_eq!(parse(&event[..10]), None);
    }
}
