//! Claviers et souris BR/EDR : le noyau traite lui-même les rapports (module `hidp`).

use super::{check, fill};
use hdg_bluetooth_proto::BdAddr;
use std::{
    io,
    os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd},
};

const AF_BLUETOOTH: libc::c_int = 31;
const BTPROTO_HIDP: libc::c_int = 6;
// _IOW('H', 200, int) et _IOW('H', 201, int)
const HIDPCONNADD: libc::Ioctl = 0x4004_48C8;
const HIDPCONNDEL: libc::Ioctl = 0x4004_48C9;
// _IOR('H', 211, int)
const HIDPGETCONNINFO: libc::Ioctl = 0x8004_48D3u32 as libc::Ioctl;

#[repr(C)]
struct ConnAdd {
    ctrl_sock: libc::c_int,
    intr_sock: libc::c_int,
    parser: u16,
    rd_size: u16,
    rd_data: *const u8,
    country: u8,
    subclass: u8,
    vendor: u16,
    product: u16,
    version: u16,
    flags: u32,
    idle_to: u32,
    name: [u8; 128],
}

#[repr(C)]
struct ConnDel {
    addr: [u8; 6],
    flags: u32,
}

#[repr(C)]
struct ConnInfo {
    addr: [u8; 6],
    flags: u32,
    state: u16,
    vendor: u16,
    product: u16,
    version: u16,
    name: [u8; 128],
}

/// Description d'un périphérique de saisie, tirée de sa fiche SDP.
#[derive(Debug, Clone, Copy)]
pub struct Description<'a> {
    pub name: &'a str,
    pub report_descriptor: &'a [u8],
    pub country: u8,
    pub subclass: u8,
    pub vendor: u16,
    pub product: u16,
    pub version: u16,
}

fn control_socket() -> io::Result<OwnedFd> {
    // SAFETY: appel sans pointeur.
    let fd = check(unsafe { libc::socket(AF_BLUETOOTH, libc::SOCK_RAW | libc::SOCK_CLOEXEC, BTPROTO_HIDP) })?;
    // SAFETY: `fd` vient d'être créé et n'appartient à personne d'autre.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Confie les deux canaux au noyau, qui crée le périphérique d'entrée.
pub fn add(control: &impl AsFd, interrupt: &impl AsFd, desc: Description<'_>) -> io::Result<()> {
    let mut request = ConnAdd {
        ctrl_sock: control.as_fd().as_raw_fd(),
        intr_sock: interrupt.as_fd().as_raw_fd(),
        parser: 0x0111,
        rd_size: u16::try_from(desc.report_descriptor.len()).map_err(io::Error::other)?,
        rd_data: desc.report_descriptor.as_ptr(),
        country: desc.country,
        subclass: desc.subclass,
        vendor: desc.vendor,
        product: desc.product,
        version: desc.version,
        flags: 0,
        idle_to: 0,
        name: [0; 128],
    };
    fill(&mut request.name, desc.name);
    let socket = control_socket()?;
    // SAFETY: `request` et le descripteur de rapports qu'elle désigne vivent jusqu'à la fin de l'appel.
    check(unsafe { libc::ioctl(socket.as_raw_fd(), HIDPCONNADD, &raw const request) }).map(drop)
}

/// Retire le périphérique d'entrée.
pub fn remove(addr: BdAddr) -> io::Result<()> {
    let request = ConnDel { addr: addr.0, flags: 0 };
    let socket = control_socket()?;
    // SAFETY: `request` vit jusqu'à la fin de l'appel.
    check(unsafe { libc::ioctl(socket.as_raw_fd(), HIDPCONNDEL, &raw const request) }).map(drop)
}

/// Le noyau gère en ce moment un périphérique d'entrée pour cet appareil.
pub fn is_connected(addr: BdAddr) -> bool {
    let mut info = ConnInfo { addr: addr.0, flags: 0, state: 0, vendor: 0, product: 0, version: 0, name: [0; 128] };
    // SAFETY: `info` est valide en lecture et en écriture jusqu'à la fin de l'appel.
    control_socket().is_ok_and(|s| unsafe { libc::ioctl(s.as_raw_fd(), HIDPGETCONNINFO, &raw mut info) } == 0)
}
