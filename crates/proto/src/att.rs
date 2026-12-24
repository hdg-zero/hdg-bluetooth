//! Protocole d'attributs LE (ATT), côté client et serveur minimal.

use crate::{
    reader::{ParseError, Reader},
    uuid::{self, Uuid},
};

pub const DEFAULT_MTU: u16 = 23;
/// MTU proposé : le plus grand attribut (512 octets) et son en-tête.
pub const PREFERRED_MTU: u16 = 517;

pub mod op {
    pub const ERROR: u8 = 0x01;
    pub const MTU_REQUEST: u8 = 0x02;
    pub const MTU_RESPONSE: u8 = 0x03;
    pub const FIND_INFO_REQUEST: u8 = 0x04;
    pub const FIND_INFO_RESPONSE: u8 = 0x05;
    pub const FIND_BY_TYPE_REQUEST: u8 = 0x06;
    pub const READ_BY_TYPE_REQUEST: u8 = 0x08;
    pub const READ_BY_TYPE_RESPONSE: u8 = 0x09;
    pub const READ_REQUEST: u8 = 0x0A;
    pub const READ_RESPONSE: u8 = 0x0B;
    pub const READ_BLOB_REQUEST: u8 = 0x0C;
    pub const READ_BLOB_RESPONSE: u8 = 0x0D;
    pub const READ_BY_GROUP_REQUEST: u8 = 0x10;
    pub const READ_BY_GROUP_RESPONSE: u8 = 0x11;
    pub const WRITE_REQUEST: u8 = 0x12;
    pub const WRITE_RESPONSE: u8 = 0x13;
    pub const WRITE_COMMAND: u8 = 0x52;
    pub const NOTIFICATION: u8 = 0x1B;
    pub const INDICATION: u8 = 0x1D;
    pub const CONFIRMATION: u8 = 0x1E;
}

pub mod error {
    pub const INVALID_HANDLE: u8 = 0x01;
    pub const READ_NOT_PERMITTED: u8 = 0x02;
    pub const WRITE_NOT_PERMITTED: u8 = 0x03;
    pub const INVALID_PDU: u8 = 0x04;
    pub const INSUFFICIENT_AUTHENTICATION: u8 = 0x05;
    pub const REQUEST_NOT_SUPPORTED: u8 = 0x06;
    pub const INVALID_OFFSET: u8 = 0x07;
    pub const ATTRIBUTE_NOT_FOUND: u8 = 0x0A;
    pub const INSUFFICIENT_ENCRYPTION: u8 = 0x0F;
    pub const UNSUPPORTED_GROUP: u8 = 0x10;
}

pub const PRIMARY_SERVICE: Uuid = Uuid::short(0x2800);
pub const CHARACTERISTIC: Uuid = Uuid::short(0x2803);
pub const CLIENT_CONFIG: u16 = 0x2902;
pub const REPORT_REFERENCE: u16 = 0x2908;

pub mod chr {
    pub const DEVICE_NAME: u16 = 0x2A00;
    pub const APPEARANCE: u16 = 0x2A01;
    pub const SERVICE_CHANGED: u16 = 0x2A05;
    pub const BATTERY_LEVEL: u16 = 0x2A19;
    pub const HID_INFORMATION: u16 = 0x2A4A;
    pub const REPORT_MAP: u16 = 0x2A4B;
    pub const REPORT: u16 = 0x2A4D;
    pub const PNP_ID: u16 = 0x2A50;
}

pub mod prop {
    pub const WRITE_WITHOUT_RESPONSE: u8 = 0x04;
    pub const WRITE: u8 = 0x08;
    pub const NOTIFY: u8 = 0x10;
    pub const INDICATE: u8 = 0x20;
}

fn handles(opcode: u8, values: &[u16]) -> Vec<u8> {
    let mut out = vec![opcode];
    out.extend(values.iter().flat_map(|v| v.to_le_bytes()));
    out
}

#[must_use]
pub fn mtu_request(mtu: u16) -> Vec<u8> {
    handles(op::MTU_REQUEST, &[mtu])
}

#[must_use]
pub fn read_by_group(start: u16) -> Vec<u8> {
    handles(op::READ_BY_GROUP_REQUEST, &[start, 0xFFFF, 0x2800])
}

#[must_use]
pub fn read_characteristics(start: u16, end: u16) -> Vec<u8> {
    handles(op::READ_BY_TYPE_REQUEST, &[start, end, 0x2803])
}

#[must_use]
pub fn find_info(start: u16, end: u16) -> Vec<u8> {
    handles(op::FIND_INFO_REQUEST, &[start, end])
}

#[must_use]
pub fn read(handle: u16) -> Vec<u8> {
    handles(op::READ_REQUEST, &[handle])
}

#[must_use]
pub fn read_blob(handle: u16, offset: u16) -> Vec<u8> {
    handles(op::READ_BLOB_REQUEST, &[handle, offset])
}

#[must_use]
pub fn write(opcode: u8, handle: u16, value: &[u8]) -> Vec<u8> {
    let mut out = handles(opcode, &[handle]);
    out.extend_from_slice(value);
    out
}

/// Opcode de la réponse attendue pour une requête.
#[must_use]
pub fn response_to(request: u8) -> u8 {
    request + 1
}

/// Erreur renvoyée par l'autre côté : `(opcode de la requête, code)`.
pub fn parse_error(data: &[u8]) -> Result<(u8, u8), ParseError> {
    match *data {
        [op::ERROR, request, _, _, code] => Ok((request, code)),
        _ => Err(ParseError("erreur ATT")),
    }
}

/// Entrées de taille fixe d'une réponse `Read By Type` ou `Read By Group Type`.
fn entries(data: &[u8], min: usize) -> Result<std::slice::ChunksExact<'_, u8>, ParseError> {
    let [_, size, rest @ ..] = data else { return Err(ParseError("liste ATT")) };
    let size = usize::from(*size);
    if size < min || rest.len() < size {
        return Err(ParseError("taille d'entrée ATT"));
    }
    Ok(rest.chunks_exact(size))
}

/// Service découvert : première et dernière poignées, UUID.
pub fn parse_services(data: &[u8]) -> Result<Vec<(u16, u16, Uuid)>, ParseError> {
    entries(data, 6)?
        .map(|entry| {
            let mut r = Reader::new(entry);
            Ok((r.u16_le()?, r.u16_le()?, Uuid::from_le(r.rest())?))
        })
        .collect()
}

/// Caractéristique découverte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Characteristic {
    pub declaration: u16,
    pub properties: u8,
    pub value: u16,
    pub uuid: Uuid,
}

pub fn parse_characteristics(data: &[u8]) -> Result<Vec<Characteristic>, ParseError> {
    entries(data, 7)?
        .map(|entry| {
            let mut r = Reader::new(entry);
            Ok(Characteristic {
                declaration: r.u16_le()?,
                properties: r.u8()?,
                value: r.u16_le()?,
                uuid: Uuid::from_le(r.rest())?,
            })
        })
        .collect()
}

pub fn parse_info(data: &[u8]) -> Result<Vec<(u16, Uuid)>, ParseError> {
    let [_, format, rest @ ..] = data else { return Err(ParseError("liste ATT")) };
    let size = if *format == 1 { 4 } else { 18 };
    rest.chunks_exact(size)
        .map(|entry| {
            let mut r = Reader::new(entry);
            Ok((r.u16_le()?, Uuid::from_le(r.rest())?))
        })
        .collect()
}

/// Base d'attributs locale, réduite à ce que la norme impose : accès générique et attribut générique.
///
/// Certains appareils refusent de fonctionner si l'autre côté ne répond pas à ces questions.
#[derive(Debug, Clone)]
pub struct Server {
    /// `(poignée, type, valeur)`, triés par poignée.
    attributes: Vec<(u16, Uuid, Vec<u8>)>,
}

impl Server {
    #[must_use]
    pub fn new(name: &str, appearance: u16) -> Self {
        let service = |uuid: Uuid| uuid.as_u16().unwrap_or_default().to_le_bytes().to_vec();
        let characteristic = |handle: u16, id: u16| {
            let mut value = vec![0x02];
            value.extend(handle.to_le_bytes());
            value.extend(id.to_le_bytes());
            value
        };
        Self {
            attributes: vec![
                (1, PRIMARY_SERVICE, service(uuid::GENERIC_ACCESS)),
                (2, CHARACTERISTIC, characteristic(3, chr::DEVICE_NAME)),
                (3, Uuid::short(chr::DEVICE_NAME.into()), name.as_bytes().to_vec()),
                (4, CHARACTERISTIC, characteristic(5, chr::APPEARANCE)),
                (5, Uuid::short(chr::APPEARANCE.into()), appearance.to_le_bytes().to_vec()),
                (6, PRIMARY_SERVICE, service(uuid::GENERIC_ATTRIBUTE)),
            ],
        }
    }

    /// Dernière poignée du service qui commence à `handle`.
    fn group_end(&self, handle: u16) -> u16 {
        let next = self.attributes.iter().find(|(h, kind, _)| *h > handle && *kind == PRIMARY_SERVICE);
        next.map_or(0xFFFF, |(h, ..)| h - 1)
    }

    /// Répond à une requête, ou rend `None` si le message n'attend pas de réponse.
    #[must_use]
    pub fn handle(&self, request: &[u8], mtu: u16) -> Option<Vec<u8>> {
        let opcode = *request.first()?;
        // Les commandes (bit 6), réponses et confirmations n'appellent pas de réponse.
        if opcode & 0x40 != 0 || opcode % 2 == 1 || opcode == op::CONFIRMATION {
            return None;
        }
        Some(self.answer(opcode, &request[1..], usize::from(mtu)).unwrap_or_else(|(handle, code)| {
            let [low, high] = handle.to_le_bytes();
            vec![op::ERROR, opcode, low, high, code]
        }))
    }

    fn answer(&self, opcode: u8, params: &[u8], mtu: usize) -> Result<Vec<u8>, (u16, u8)> {
        let invalid = |_: ParseError| (0, error::INVALID_PDU);
        let mut r = Reader::new(params);
        let start = r.u16_le().map_err(invalid)?;
        let not_found = (start, error::ATTRIBUTE_NOT_FOUND);
        match opcode {
            op::MTU_REQUEST => Ok(handles(op::MTU_RESPONSE, &[PREFERRED_MTU])),
            op::READ_REQUEST | op::READ_BLOB_REQUEST => {
                let offset = if opcode == op::READ_REQUEST { 0 } else { r.u16_le().map_err(invalid)? };
                let found = self.attributes.iter().find(|(h, ..)| *h == start);
                let (_, _, value) = found.ok_or((start, error::INVALID_HANDLE))?;
                let rest = value.get(offset.into()..).ok_or((start, error::INVALID_OFFSET))?;
                let mut out = vec![response_to(opcode)];
                out.extend_from_slice(&rest[..rest.len().min(mtu - 1)]);
                Ok(out)
            }
            op::FIND_INFO_REQUEST => {
                let end = r.u16_le().map_err(invalid)?;
                let mut out = vec![op::FIND_INFO_RESPONSE, 1];
                for (handle, kind, _) in self.range(start, end) {
                    if out.len() + 4 > mtu {
                        break;
                    }
                    out.extend(handle.to_le_bytes());
                    out.extend(kind.as_u16().unwrap_or_default().to_le_bytes());
                }
                if out.len() == 2 { Err(not_found) } else { Ok(out) }
            }
            op::READ_BY_TYPE_REQUEST | op::READ_BY_GROUP_REQUEST => {
                let end = r.u16_le().map_err(invalid)?;
                let kind = Uuid::from_le(r.rest()).map_err(invalid)?;
                let group = opcode == op::READ_BY_GROUP_REQUEST;
                if group && kind != PRIMARY_SERVICE {
                    return Err((start, error::UNSUPPORTED_GROUP));
                }
                self.list(opcode, start, end, kind, mtu).ok_or(not_found)
            }
            op::FIND_BY_TYPE_REQUEST => Err(not_found),
            op::WRITE_REQUEST => Err((start, error::WRITE_NOT_PERMITTED)),
            _ => Err((0, error::REQUEST_NOT_SUPPORTED)),
        }
    }

    fn range(&self, start: u16, end: u16) -> impl Iterator<Item = &(u16, Uuid, Vec<u8>)> {
        self.attributes.iter().filter(move |(h, ..)| (start..=end).contains(h))
    }

    /// Entrées de même taille, comme l'impose le format de la réponse.
    fn list(&self, opcode: u8, start: u16, end: u16, kind: Uuid, mtu: usize) -> Option<Vec<u8>> {
        let mut out = vec![response_to(opcode), 0];
        let mut size = None;
        for (handle, _, value) in self.range(start, end).filter(|(_, k, _)| *k == kind) {
            let mut entry = handle.to_le_bytes().to_vec();
            if opcode == op::READ_BY_GROUP_REQUEST {
                entry.extend(self.group_end(*handle).to_le_bytes());
            }
            entry.extend_from_slice(value);
            entry.truncate((mtu - 2).min(255));
            if *size.get_or_insert(entry.len()) != entry.len() || out.len() + entry.len() > mtu {
                break;
            }
            out.extend(entry);
        }
        out[1] = size? as u8;
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_answers_a_discovery() {
        let server = Server::new("PC", 0x0080);
        let services = server.handle(&read_by_group(1), 23).unwrap();
        assert_eq!(
            parse_services(&services),
            Ok(vec![(1, 5, uuid::GENERIC_ACCESS), (6, 0xFFFF, uuid::GENERIC_ATTRIBUTE)])
        );
        let characteristics = server.handle(&read_characteristics(1, 5), 23).unwrap();
        let characteristics = parse_characteristics(&characteristics).unwrap();
        assert_eq!(characteristics.iter().map(|c| c.value).collect::<Vec<_>>(), [3, 5]);
        assert_eq!(server.handle(&read(3), 23).unwrap(), [op::READ_RESPONSE, b'P', b'C']);
        assert_eq!(parse_info(&server.handle(&find_info(5, 6), 23).unwrap()).unwrap().len(), 2);
    }

    #[test]
    fn server_refuses_what_it_does_not_know() {
        let server = Server::new("PC", 0);
        let refused = |request: &[u8]| parse_error(&server.handle(request, 23).unwrap()).unwrap().1;
        assert_eq!(refused(&read(9)), error::INVALID_HANDLE);
        assert_eq!(refused(&read_by_group(7)), error::ATTRIBUTE_NOT_FOUND);
        assert_eq!(refused(&write(op::WRITE_REQUEST, 3, b"x")), error::WRITE_NOT_PERMITTED);
        assert_eq!(refused(&[op::READ_REQUEST]), error::INVALID_PDU);
        assert_eq!(server.handle(&write(op::WRITE_COMMAND, 3, b"x"), 23), None);
        assert_eq!(server.handle(&[op::CONFIRMATION], 23), None);
    }

    #[test]
    fn malformed_lists_are_rejected() {
        assert!(parse_services(&[0x11, 0]).is_err());
        assert!(parse_services(&[0x11, 6, 1, 0]).is_err());
        assert!(parse_characteristics(&[0x09, 7]).is_err());
    }
}
