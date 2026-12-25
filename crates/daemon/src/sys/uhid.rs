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
        let (mut name, mut bus, mut address) = ([0; 128], [0; 64], [0; 64]);
        fill(&mut name, identity.name);
        fill(&mut bus, "bluetooth");
        fill(&mut address, identity.address);
        let numbers = [identity.vendor, identity.product, identity.version, identity.country.into()];
        let body = [
            &name[..],
            &bus,
            &address,
            &(descriptor.len() as u16).to_ne_bytes(),
            &BUS_BLUETOOTH.to_ne_bytes(),
            &numbers.map(|n| u32::from(n).to_ne_bytes()).concat(),
            descriptor,
        ];
        device.write(CREATE2, &body)?;
        Ok(device)
    }

    /// Écrit un événement. Le noyau complète de zéros ce qui manque à `struct uhid_event` : une touche n'en copie donc
    /// pas les quatre mille octets.
    fn write(&self, kind: u32, body: &[&[u8]]) -> io::Result<()> {
        let event = [&kind.to_ne_bytes(), body.concat().as_slice()].concat();
        // uhid accepte toute écriture immédiatement : inutile d'attendre.
        self.0.get_ref().write_all(&event)
    }

    /// Transmet un rapport d'entrée, précédé de son identifiant s'il n'est pas nul.
    pub fn input(&self, report: u8, data: &[u8]) -> io::Result<()> {
        let data = numbered(report, data);
        self.write(INPUT2, &[&(data.len() as u16).to_ne_bytes(), &data])
    }

    /// Répond à [`Request::Get`] ; `None` signale un échec.
    pub fn reply_get(&self, id: u32, report: u8, data: Option<&[u8]>) -> io::Result<()> {
        let (error, data) = data.map_or((libc::EIO as u16, vec![]), |data| (0, numbered(report, data)));
        let size = data.len() as u16;
        self.write(GET_REPORT_REPLY, &[&id.to_ne_bytes(), &error.to_ne_bytes(), &size.to_ne_bytes(), &data])
    }

    pub fn reply_set(&self, id: u32, success: bool) -> io::Result<()> {
        let error = if success { 0 } else { libc::EIO as u16 };
        self.write(SET_REPORT_REPLY, &[&id.to_ne_bytes(), &error.to_ne_bytes()])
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
        let _ = self.write(DESTROY, &[]);
    }
}

/// Données d'un rapport, précédées de son identifiant s'il n'est pas nul.
fn numbered(report: u8, data: &[u8]) -> Vec<u8> {
    let prefix: &[u8] = if report == 0 { &[] } else { &[report] };
    let data = &data[..data.len().min(DATA_MAX - prefix.len())];
    [prefix, data].concat()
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
    fn numbered_reports() {
        assert_eq!(numbered(0, &[7, 8]), [7, 8]);
        assert_eq!(numbered(3, &[7, 8]), [3, 7, 8]);
        assert_eq!(numbered(3, &[0; 2 * DATA_MAX]).len(), DATA_MAX);
    }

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
