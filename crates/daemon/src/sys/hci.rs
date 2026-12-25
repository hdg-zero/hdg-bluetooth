//! État des liaisons, lu auprès du noyau.

use super::check;
use hdg_bluetooth_proto::BdAddr;
use std::{
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
};

const AF_BLUETOOTH: libc::c_int = 31;
const BTPROTO_HCI: libc::c_int = 1;
/// `HCIGETCONNLIST` : `_IOR('H', 212, int)`.
const GET_CONNECTIONS: u32 = 0x8004_48D4;
const LE_LINK: u8 = 0x80;
const MODE_ENCRYPTED: u32 = 0x0004;
/// Aucune puce ne tient autant de liaisons à la fois.
const MAX_CONNECTIONS: usize = 64;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Connection {
    handle: u16,
    addr: [u8; 6],
    kind: u8,
    outgoing: u8,
    state: u16,
    mode: u32,
}

#[repr(C)]
struct Request {
    index: u16,
    count: u16,
    connections: [Connection; MAX_CONNECTIONS],
}

/// La liaison LE avec cet appareil est-elle chiffrée ?
///
/// Le niveau de sécurité d'une socket L2CAP dit ce qui est demandé, pas ce qui est obtenu : seul l'état de la liaison
/// fait foi.
pub fn is_le_encrypted(index: u16, addr: BdAddr) -> io::Result<bool> {
    let kind = libc::SOCK_RAW | libc::SOCK_CLOEXEC;
    // SAFETY: appel sans pointeur.
    let fd = check(unsafe { libc::socket(AF_BLUETOOTH, kind, BTPROTO_HCI) })?;
    // SAFETY: `fd` vient d'être créé et n'appartient à personne d'autre.
    let socket = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut request =
        Request { index, count: MAX_CONNECTIONS as u16, connections: [Connection::default(); MAX_CONNECTIONS] };
    // SAFETY: le noyau écrit au plus `count` entrées, la capacité du tableau, et le nombre d'entrées écrites.
    check(unsafe { libc::ioctl(socket.as_raw_fd(), GET_CONNECTIONS as _, &raw mut request) })?;
    let listed = request.connections.iter().take(request.count.into());
    Ok(listed.clone().any(|c| c.kind == LE_LINK && c.addr == addr.0 && c.mode & MODE_ENCRYPTED != 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_layouts() {
        assert_eq!(size_of::<Connection>(), 16);
        assert_eq!(size_of::<Request>(), 4 + 16 * MAX_CONNECTIONS);
    }
}
