//! Découverte de services BR/EDR (SDP) : éléments de données, fiches de service, requêtes et réponses.

use crate::{
    reader::{ParseError, Reader},
    uuid::{self, Uuid},
};

/// Profondeur maximale des séquences imbriquées acceptées.
const MAX_DEPTH: u8 = 8;

pub mod attr {
    pub const HANDLE: u16 = 0x0000;
    pub const CLASS_IDS: u16 = 0x0001;
    pub const PROTOCOLS: u16 = 0x0004;
    pub const BROWSE_GROUPS: u16 = 0x0005;
    pub const PROFILES: u16 = 0x0009;
    pub const ADDITIONAL_PROTOCOLS: u16 = 0x000D;
    pub const NAME: u16 = 0x0100;
    pub const FEATURES: u16 = 0x0311;
    pub const DID_VENDOR: u16 = 0x0201;
    pub const DID_PRODUCT: u16 = 0x0202;
    pub const DID_VERSION: u16 = 0x0203;
    pub const DID_SOURCE: u16 = 0x0205;
    pub const HID_SUBCLASS: u16 = 0x0202;
    pub const HID_COUNTRY: u16 = 0x0203;
    pub const HID_DESCRIPTORS: u16 = 0x0206;
}

/// Élément de données SDP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Element {
    Nil,
    /// Entier non signé et sa taille en octets.
    Uint(u128, u8),
    Int(i128, u8),
    Uuid(Uuid),
    Text(Vec<u8>),
    Bool(bool),
    Sequence(Vec<Element>),
    Alternative(Vec<Element>),
    Url(Vec<u8>),
}

impl Element {
    #[must_use]
    pub fn u8(v: u8) -> Self {
        Self::Uint(v.into(), 1)
    }
    #[must_use]
    pub fn u16(v: u16) -> Self {
        Self::Uint(v.into(), 2)
    }
    #[must_use]
    pub fn u32(v: u32) -> Self {
        Self::Uint(v.into(), 4)
    }
    #[must_use]
    pub fn text(v: &str) -> Self {
        Self::Text(v.as_bytes().to_vec())
    }

    #[must_use]
    pub fn as_uint(&self) -> Option<u32> {
        match self {
            Self::Uint(v, _) => u32::try_from(*v).ok(),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_uuid(&self) -> Option<Uuid> {
        match self {
            Self::Uuid(v) => Some(*v),
            _ => None,
        }
    }

    /// Éléments d'une séquence, ou rien.
    #[must_use]
    pub fn items(&self) -> &[Element] {
        match self {
            Self::Sequence(items) | Self::Alternative(items) => items,
            _ => &[],
        }
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::Nil => out.push(0x00),
            Self::Uint(v, size) => fixed(out, 1, &v.to_be_bytes(), *size),
            Self::Int(v, size) => fixed(out, 2, &v.to_be_bytes(), *size),
            Self::Uuid(v) => match (v.as_u16(), v.as_u32()) {
                (Some(short), _) => fixed(out, 3, &short.to_be_bytes(), 2),
                (None, Some(short)) => fixed(out, 3, &short.to_be_bytes(), 4),
                (None, None) => fixed(out, 3, &v.0.to_be_bytes(), 16),
            },
            Self::Text(v) => variable(out, 4, v),
            Self::Bool(v) => out.extend([5 << 3, u8::from(*v)]),
            Self::Sequence(items) => variable(out, 6, &encode_all(items)),
            Self::Alternative(items) => variable(out, 7, &encode_all(items)),
            Self::Url(v) => variable(out, 8, v),
        }
    }

    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.encode(&mut out);
        out
    }

    pub fn decode(r: &mut Reader<'_>) -> Result<Self, ParseError> {
        Self::decode_at(r, 0)
    }

    fn decode_at(r: &mut Reader<'_>, depth: u8) -> Result<Self, ParseError> {
        if depth > MAX_DEPTH {
            return Err(ParseError("élément SDP trop imbriqué"));
        }
        let header = r.u8()?;
        let kind = header >> 3;
        // Les types de taille fixe et de taille variable n'utilisent pas les mêmes codes de longueur.
        let len = match (kind, header & 0x07) {
            (0, 0) => 0,
            (1..=3 | 5, size @ 0..=4) => 1 << size,
            (4 | 6..=8, 5) => r.u8()?.into(),
            (4 | 6..=8, 6) => r.u16_be()?.into(),
            (4 | 6..=8, 7) => r.u32_be()? as usize,
            _ => return Err(ParseError("en-tête d'élément SDP")),
        };
        let data = r.bytes(len)?;
        Ok(match kind {
            0 => Self::Nil,
            1 => Self::Uint(uint(data)?, len as u8),
            2 => {
                let shift = 128 - 8 * len as u32;
                Self::Int((uint(data)? << shift).cast_signed() >> shift, len as u8)
            }
            3 => Self::Uuid(Uuid::from_be(data)?),
            4 => Self::Text(data.to_vec()),
            5 => Self::Bool(data.first().is_some_and(|b| *b != 0)),
            6 | 7 => {
                let mut inner = Reader::new(data);
                let mut items = Vec::new();
                while !inner.is_empty() {
                    items.push(Self::decode_at(&mut inner, depth + 1)?);
                }
                if kind == 6 { Self::Sequence(items) } else { Self::Alternative(items) }
            }
            _ => Self::Url(data.to_vec()),
        })
    }
}

fn uint(data: &[u8]) -> Result<u128, ParseError> {
    if data.is_empty() || data.len() > 16 {
        return Err(ParseError("taille d'entier SDP"));
    }
    Ok(data.iter().fold(0, |acc, b| (acc << 8) | u128::from(*b)))
}

fn fixed(out: &mut Vec<u8>, kind: u8, be: &[u8], size: u8) {
    out.push((kind << 3) | size.trailing_zeros() as u8);
    out.extend_from_slice(&be[be.len() - usize::from(size)..]);
}

fn variable(out: &mut Vec<u8>, kind: u8, data: &[u8]) {
    if let Ok(len) = u8::try_from(data.len()) {
        out.extend([(kind << 3) | 5, len]);
    } else if let Ok(len) = u16::try_from(data.len()) {
        out.push((kind << 3) | 6);
        out.extend_from_slice(&len.to_be_bytes());
    } else {
        out.push((kind << 3) | 7);
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    }
    out.extend_from_slice(data);
}

fn encode_all(items: &[Element]) -> Vec<u8> {
    let mut out = Vec::new();
    for item in items {
        item.encode(&mut out);
    }
    out
}

/// Fiche de service : attributs triés par identifiant.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Record(pub Vec<(u16, Element)>);

impl Record {
    pub fn set(&mut self, id: u16, value: Element) {
        match self.0.binary_search_by_key(&id, |(k, _)| *k) {
            Ok(i) => self.0[i].1 = value,
            Err(i) => self.0.insert(i, (id, value)),
        }
    }

    #[must_use]
    pub fn get(&self, id: u16) -> Option<&Element> {
        self.0.iter().find(|(k, _)| *k == id).map(|(_, v)| v)
    }

    #[must_use]
    pub fn uint(&self, id: u16) -> Option<u32> {
        self.get(id)?.as_uint()
    }

    /// Classes de service, la plus précise d'abord.
    pub fn classes(&self) -> impl Iterator<Item = Uuid> {
        self.get(attr::CLASS_IDS).map_or(&[][..], Element::items).iter().filter_map(Element::as_uuid)
    }

    #[must_use]
    pub fn has_class(&self, uuid: Uuid) -> bool {
        self.classes().any(|c| c == uuid)
    }

    /// Premier paramètre entier d'un protocole : canal RFCOMM ou PSM L2CAP.
    #[must_use]
    pub fn protocol_port(&self, protocol: Uuid) -> Option<u16> {
        self.get(attr::PROTOCOLS)?.items().iter().find_map(|entry| match entry.items() {
            [Element::Uuid(id), port, ..] if *id == protocol => port.as_uint()?.try_into().ok(),
            _ => None,
        })
    }

    #[must_use]
    pub fn profile_version(&self, profile: Uuid) -> Option<u16> {
        self.get(attr::PROFILES)?.items().iter().find_map(|entry| match entry.items() {
            [Element::Uuid(id), version] if *id == profile => version.as_uint()?.try_into().ok(),
            _ => None,
        })
    }

    /// Descripteur de rapports HID.
    #[must_use]
    pub fn hid_descriptor(&self) -> Option<&[u8]> {
        self.get(attr::HID_DESCRIPTORS)?.items().iter().find_map(|entry| match entry.items() {
            [Element::Uint(0x22, _), Element::Text(data)] => Some(data.as_slice()),
            _ => None,
        })
    }

    /// L'UUID apparaît quelque part dans la fiche.
    #[must_use]
    pub fn mentions(&self, uuid: Uuid) -> bool {
        fn inside(element: &Element, uuid: Uuid) -> bool {
            element.as_uuid() == Some(uuid) || element.items().iter().any(|e| inside(e, uuid))
        }
        self.0.iter().any(|(_, value)| inside(value, uuid))
    }

    /// Lit une liste d'attributs `(identifiant, valeur)*`.
    #[must_use]
    pub fn from_element(element: &Element) -> Self {
        let mut record = Self::default();
        for pair in element.items().chunks_exact(2) {
            if let Element::Uint(id, 2) = pair[0] {
                record.set(id as u16, pair[1].clone());
            }
        }
        record
    }

    fn select(&self, ranges: &[(u16, u16)]) -> Element {
        let mut items = Vec::new();
        for (id, value) in &self.0 {
            if ranges.iter().any(|(from, to)| (*from..=*to).contains(id)) {
                items.push(Element::u16(*id));
                items.push(value.clone());
            }
        }
        Element::Sequence(items)
    }
}

/// Fabrique la fiche d'un service local.
#[derive(Debug, Clone)]
pub struct RecordBuilder(Record);

impl RecordBuilder {
    #[must_use]
    pub fn new(classes: &[Uuid]) -> Self {
        let mut record = Record::default();
        record.set(attr::CLASS_IDS, Element::Sequence(classes.iter().map(|u| Element::Uuid(*u)).collect()));
        record.set(attr::BROWSE_GROUPS, Element::Sequence(vec![Element::Uuid(uuid::PUBLIC_BROWSE_GROUP)]));
        Self(record)
    }

    /// Pile de protocoles : chaque entrée porte un UUID et ses paramètres.
    #[must_use]
    pub fn protocols(mut self, stack: &[(Uuid, &[Element])]) -> Self {
        let stack = stack
            .iter()
            .map(|(id, params)| {
                let mut entry = vec![Element::Uuid(*id)];
                entry.extend_from_slice(params);
                Element::Sequence(entry)
            })
            .collect();
        self.0.set(attr::PROTOCOLS, Element::Sequence(stack));
        self
    }

    #[must_use]
    pub fn profile(self, profile: Uuid, version: u16) -> Self {
        let entry = Element::Sequence(vec![Element::Uuid(profile), Element::u16(version)]);
        self.attribute(attr::PROFILES, Element::Sequence(vec![entry]))
    }

    #[must_use]
    pub fn name(self, name: &str) -> Self {
        // Langue de base des attributs lisibles : anglais, UTF-8, décalage 0x0100.
        let language = Element::Sequence(vec![Element::u16(0x656E), Element::u16(0x006A), Element::u16(0x0100)]);
        self.attribute(0x0006, language).attribute(attr::NAME, Element::text(name))
    }

    #[must_use]
    pub fn attribute(mut self, id: u16, value: Element) -> Self {
        self.0.set(id, value);
        self
    }

    #[must_use]
    pub fn build(self) -> Record {
        self.0
    }
}

const ERROR_RESPONSE: u8 = 0x01;
const SEARCH_REQUEST: u8 = 0x02;
const SEARCH_RESPONSE: u8 = 0x03;
const ATTRIBUTE_REQUEST: u8 = 0x04;
const ATTRIBUTE_RESPONSE: u8 = 0x05;
const SEARCH_ATTRIBUTE_REQUEST: u8 = 0x06;
const SEARCH_ATTRIBUTE_RESPONSE: u8 = 0x07;

/// Requête « tous les attributs de tous les services qui mentionnent cet UUID ».
#[must_use]
pub fn search_attribute_request(transaction: u16, uuid: Uuid, continuation: &[u8]) -> Vec<u8> {
    let mut params = Element::Sequence(vec![Element::Uuid(uuid)]).to_bytes();
    params.extend_from_slice(&0xFFFF_u16.to_be_bytes());
    Element::Sequence(vec![Element::u32(0x0000_FFFF)]).encode(&mut params);
    params.push(continuation.len() as u8);
    params.extend_from_slice(continuation);
    pdu(SEARCH_ATTRIBUTE_REQUEST, transaction, &params)
}

/// Fragment de réponse : données et état de continuation, vide à la fin.
pub fn parse_search_attribute_response(transaction: u16, data: &[u8]) -> Result<(&[u8], &[u8]), ParseError> {
    let mut r = Reader::new(data);
    let code = r.u8()?;
    if r.u16_be()? != transaction {
        return Err(ParseError("numéro de transaction SDP"));
    }
    let len = r.u16_be()?;
    let mut r = Reader::new(r.bytes(len.into())?);
    if code != SEARCH_ATTRIBUTE_RESPONSE {
        return Err(ParseError("réponse SDP en erreur"));
    }
    let count = r.u16_be()?;
    let body = r.bytes(count.into())?;
    let more = r.u8()?;
    if more > 16 {
        return Err(ParseError("état de continuation SDP"));
    }
    Ok((body, r.bytes(more.into())?))
}

/// Assemble les fiches à partir de la réponse complète.
pub fn parse_records(data: &[u8]) -> Result<Vec<Record>, ParseError> {
    if data.is_empty() {
        return Ok(Vec::new());
    }
    let lists = Element::decode(&mut Reader::new(data))?;
    Ok(lists.items().iter().map(Record::from_element).collect())
}

fn pdu(code: u8, transaction: u16, params: &[u8]) -> Vec<u8> {
    let mut out = vec![code];
    out.extend_from_slice(&transaction.to_be_bytes());
    out.extend_from_slice(&(params.len() as u16).to_be_bytes());
    out.extend_from_slice(params);
    out
}

/// Répond à une requête SDP. `records` contient les fiches locales, `mtu` la taille maximale d'une réponse.
#[must_use]
pub fn serve(records: &[Record], mtu: usize, request: &[u8]) -> Vec<u8> {
    const INVALID_SYNTAX: u16 = 0x0003;
    let transaction = request.get(1..3).map_or(0, |t| u16::from_be_bytes([t[0], t[1]]));
    answer(records, mtu, request)
        .unwrap_or_else(|code| pdu(ERROR_RESPONSE, transaction, &code.unwrap_or(INVALID_SYNTAX).to_be_bytes()))
}

/// Code d'erreur SDP, ou `None` pour une requête illisible.
type ServeError = Option<u16>;

fn answer(records: &[Record], mtu: usize, request: &[u8]) -> Result<Vec<u8>, ServeError> {
    const INVALID_HANDLE: ServeError = Some(0x0002);
    let mut r = Reader::new(request);
    let syntax = |_: ParseError| None;
    let code = r.u8().map_err(syntax)?;
    let transaction = r.u16_be().map_err(syntax)?;
    let len = r.u16_be().map_err(syntax)?;
    let mut r = Reader::new(r.bytes(len.into()).map_err(syntax)?);
    // En-tête, compteur et continuation retirés, il reste la place des données.
    let room = mtu.clamp(48, 65535) - 5 - 2 - 3;
    match code {
        SEARCH_REQUEST => {
            let pattern = Element::decode(&mut r).map_err(syntax)?;
            let max = usize::from(r.u16_be().map_err(syntax)?).min((room - 2) / 4);
            let handles: Vec<u32> =
                matching(records, &pattern).filter_map(|record| record.uint(attr::HANDLE)).take(max).collect();
            let count = (handles.len() as u16).to_be_bytes();
            let mut params = [count, count].concat();
            params.extend(handles.iter().flat_map(|h| h.to_be_bytes()));
            params.push(0);
            Ok(pdu(SEARCH_RESPONSE, transaction, &params))
        }
        ATTRIBUTE_REQUEST => {
            let handle = r.u32_be().map_err(syntax)?;
            let max = r.u16_be().map_err(syntax)?;
            let ranges = ranges(&Element::decode(&mut r).map_err(syntax)?);
            let record = records.iter().find(|rec| rec.uint(attr::HANDLE) == Some(handle)).ok_or(INVALID_HANDLE)?;
            let body = record.select(&ranges).to_bytes();
            fragment(ATTRIBUTE_RESPONSE, transaction, &body, room.min(max.into()), &mut r)
        }
        SEARCH_ATTRIBUTE_REQUEST => {
            let pattern = Element::decode(&mut r).map_err(syntax)?;
            let max = r.u16_be().map_err(syntax)?;
            let ranges = ranges(&Element::decode(&mut r).map_err(syntax)?);
            let lists = matching(records, &pattern).map(|record| record.select(&ranges)).collect();
            let body = Element::Sequence(lists).to_bytes();
            fragment(SEARCH_ATTRIBUTE_RESPONSE, transaction, &body, room.min(max.into()), &mut r)
        }
        _ => Err(None),
    }
}

/// La continuation est le décalage dans la réponse complète, recalculée à chaque requête : aucun état par client.
fn fragment(code: u8, transaction: u16, body: &[u8], room: usize, r: &mut Reader<'_>) -> Result<Vec<u8>, ServeError> {
    const INVALID_CONTINUATION: ServeError = Some(0x0005);
    let offset = match r.u8().map_err(|_| None)? {
        0 => 0,
        2 => usize::from(r.u16_be().map_err(|_| INVALID_CONTINUATION)?),
        _ => return Err(INVALID_CONTINUATION),
    };
    let rest = body.get(offset..).ok_or(INVALID_CONTINUATION)?;
    let chunk = &rest[..rest.len().min(room.max(1))];
    let mut params = (chunk.len() as u16).to_be_bytes().to_vec();
    params.extend_from_slice(chunk);
    match u16::try_from(offset + chunk.len()) {
        Ok(next) if usize::from(next) < body.len() => {
            params.push(2);
            params.extend_from_slice(&next.to_be_bytes());
        }
        _ => params.push(0),
    }
    Ok(pdu(code, transaction, &params))
}

fn matching<'a>(records: &'a [Record], pattern: &'a Element) -> impl Iterator<Item = &'a Record> {
    records.iter().filter(move |record| {
        !pattern.items().is_empty()
            && pattern.items().iter().all(|p| p.as_uuid().is_some_and(|uuid| record.mentions(uuid)))
    })
}

fn ranges(list: &Element) -> Vec<(u16, u16)> {
    list.items()
        .iter()
        .filter_map(|item| match item {
            Element::Uint(id, 2) => Some((*id as u16, *id as u16)),
            Element::Uint(range, 4) => Some(((*range >> 16) as u16, *range as u16)),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RFCOMM: Uuid = Uuid::short(0x0003);

    fn sample(handle: u32, class: Uuid, channel: u8) -> Record {
        RecordBuilder::new(&[class])
            .attribute(attr::HANDLE, Element::u32(handle))
            .protocols(&[(uuid::L2CAP, &[]), (RFCOMM, &[Element::u8(channel)])])
            .profile(class, 0x0109)
            .name("Service de test")
            .build()
    }

    fn browse(records: &[Record], mtu: usize, uuid: Uuid) -> Vec<Record> {
        let (mut all, mut state) = (Vec::new(), Vec::new());
        loop {
            let response = serve(records, mtu, &search_attribute_request(7, uuid, &state));
            assert!(response.len() <= mtu, "{} > {mtu}", response.len());
            let (body, more) = parse_search_attribute_response(7, &response).unwrap();
            all.extend_from_slice(body);
            state = more.to_vec();
            if state.is_empty() {
                return parse_records(&all).unwrap();
            }
        }
    }

    #[test]
    fn client_and_server_agree_whatever_the_mtu() {
        let records = [sample(0x10001, uuid::HANDSFREE_AG, 13), sample(0x10002, uuid::OBEX_PUSH, 9)];
        for mtu in [48, 49, 100, 672, 65535] {
            assert_eq!(browse(&records, mtu, uuid::L2CAP), records);
        }
        let found = browse(&records, 672, uuid::OBEX_PUSH);
        assert_eq!(found, records[1..]);
        assert_eq!(found[0].protocol_port(RFCOMM), Some(9));
        assert_eq!(found[0].profile_version(uuid::OBEX_PUSH), Some(0x0109));
        assert!(browse(&records, 672, uuid::HID).is_empty());
    }

    #[test]
    fn invalid_requests_get_an_error() {
        assert_eq!(serve(&[], 672, &[0x06, 0, 1, 0, 9, 0x35]), [1, 0, 1, 0, 2, 0, 3]);
        assert_eq!(serve(&[], 672, &[]), [1, 0, 0, 0, 2, 0, 3]);
    }

    #[test]
    fn signed_integers() {
        for (value, size) in [(-1, 1), (-300, 2), (5, 4), (i128::MIN, 16)] {
            let element = Element::Int(value, size);
            assert_eq!(Element::decode(&mut Reader::new(&element.to_bytes())), Ok(element));
        }
    }

    #[test]
    fn nesting_is_bounded() {
        let bomb: Vec<u8> = (0..100).rev().flat_map(|n: u8| [0x35, n.saturating_mul(2)]).collect();
        assert!(Element::decode(&mut Reader::new(&bomb)).is_err());
    }

    #[test]
    fn hid_descriptor_lookup() {
        let inner = Element::Sequence(vec![Element::u8(0x22), Element::Text(vec![5, 1])]);
        let mut record = Record::default();
        record.set(attr::HID_DESCRIPTORS, Element::Sequence(vec![inner]));
        assert_eq!(record.hid_descriptor(), Some(&[5, 1][..]));
    }
}
