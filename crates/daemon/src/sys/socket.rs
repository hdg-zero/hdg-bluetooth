//! Sockets Bluetooth asynchrones : gestion du noyau, L2CAP et RFCOMM.

use super::{check, watch};
use hdg_bluetooth_proto::{AddrType, BdAddr};
use std::{
    io,
    mem::{size_of, zeroed},
    os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
};
use tokio::io::{Interest, unix::AsyncFd};

const AF_BLUETOOTH: libc::c_int = 31;
const BTPROTO_L2CAP: libc::c_int = 0;
const BTPROTO_HCI: libc::c_int = 1;
const BTPROTO_RFCOMM: libc::c_int = 3;
const HCI_CHANNEL_CONTROL: u16 = 3;
const HCI_DEV_NONE: u16 = 0xFFFF;
const SOL_L2CAP: libc::c_int = 6;
const L2CAP_OPTIONS: libc::c_int = 1;
const SOL_BLUETOOTH: libc::c_int = 274;
const BT_SECURITY: libc::c_int = 4;
const LISTEN_BACKLOG: libc::c_int = 8;

/// Canal L2CAP réservé aux attributs LE.
pub const ATT_CID: u16 = 4;

/// Niveau de sécurité exigé du noyau avant tout échange.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Security {
    Low = 1,
    /// Lien authentifié et chiffré.
    Medium = 2,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SockaddrHci {
    family: u16,
    dev: u16,
    channel: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SockaddrL2 {
    family: u16,
    psm: u16,
    addr: [u8; 6],
    cid: u16,
    addr_type: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SockaddrRc {
    family: u16,
    addr: [u8; 6],
    channel: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct L2capOptions {
    omtu: u16,
    imtu: u16,
    flush_to: u16,
    mode: u8,
    fcs: u8,
    max_tx: u8,
    txwin_size: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BtSecurity {
    level: u8,
    key_size: u8,
}

/// Destination L2CAP.
#[derive(Debug, Clone, Copy)]
pub enum Port {
    Psm(u16),
    /// Canal fixe.
    Cid(u16),
}

/// Socket non bloquante, fermée à sa libération.
#[derive(Debug)]
pub struct Socket(AsyncFd<OwnedFd>);

impl AsFd for Socket {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.get_ref().as_fd()
    }
}

impl Socket {
    fn new(kind: libc::c_int, proto: libc::c_int) -> io::Result<Self> {
        let flags = kind | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK;
        // SAFETY: appel sans pointeur.
        let fd = check(unsafe { libc::socket(AF_BLUETOOTH, flags, proto) })?;
        // SAFETY: `fd` vient d'être créé et n'appartient à personne d'autre.
        Self::from_fd(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    fn from_fd(fd: OwnedFd) -> io::Result<Self> {
        Ok(Self(watch(fd, Interest::READABLE | Interest::WRITABLE)?))
    }

    fn raw(&self) -> libc::c_int {
        self.0.as_raw_fd()
    }

    fn bind<T: Copy>(&self, addr: &T) -> io::Result<()> {
        // SAFETY: `addr` est une adresse de socket valide, de la taille annoncée.
        check(unsafe { libc::bind(self.raw(), std::ptr::from_ref(addr).cast(), size_of::<T>() as u32) }).map(drop)
    }

    async fn connect<T: Copy>(&self, addr: &T) -> io::Result<()> {
        // SAFETY: `addr` est une adresse de socket valide, de la taille annoncée.
        let ret = check(unsafe { libc::connect(self.raw(), std::ptr::from_ref(addr).cast(), size_of::<T>() as u32) });
        match ret {
            Ok(_) => return Ok(()),
            Err(e) if matches!(e.raw_os_error(), Some(libc::EINPROGRESS | libc::EAGAIN)) => {}
            Err(e) => return Err(e),
        }
        // La socket était « prête » avant la connexion : seul l'état relu ici fait foi.
        loop {
            let mut guard = self.0.writable().await?;
            if poll(self.raw(), libc::POLLOUT) != 0 {
                break;
            }
            guard.clear_ready();
        }
        match self.option::<libc::c_int>(libc::SOL_SOCKET, libc::SO_ERROR)? {
            0 => Ok(()),
            code => Err(io::Error::from_raw_os_error(code)),
        }
    }

    fn listen(&self) -> io::Result<()> {
        // SAFETY: appel sans pointeur.
        check(unsafe { libc::listen(self.raw(), LISTEN_BACKLOG) }).map(drop)
    }

    fn option<T: Copy>(&self, level: libc::c_int, name: libc::c_int) -> io::Result<T> {
        // SAFETY: les types utilisés ici sont des entiers ou des structures d'entiers, valides à zéro.
        let mut value: T = unsafe { zeroed() };
        let mut len = size_of::<T>() as libc::socklen_t;
        // SAFETY: `value` et `len` sont valides en écriture pendant l'appel.
        check(unsafe {
            libc::getsockopt(self.raw(), level, name, std::ptr::from_mut(&mut value).cast(), &raw mut len)
        })?;
        Ok(value)
    }

    fn set_option<T: Copy>(&self, level: libc::c_int, name: libc::c_int, value: &T) -> io::Result<()> {
        let len = size_of::<T>() as libc::socklen_t;
        // SAFETY: `value` est valide en lecture sur `len` octets.
        check(unsafe { libc::setsockopt(self.raw(), level, name, std::ptr::from_ref(value).cast(), len) }).map(drop)
    }

    async fn accept_raw<T: Copy>(&self) -> io::Result<(Self, T)> {
        loop {
            let mut guard = self.0.readable().await?;
            let result = guard.try_io(|fd| {
                // SAFETY: les adresses de sockets sont des structures d'entiers, valides à zéro.
                let mut addr: T = unsafe { zeroed() };
                let mut len = size_of::<T>() as libc::socklen_t;
                let flags = libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK;
                // SAFETY: `addr` et `len` sont valides en écriture pendant l'appel.
                let fd = check(unsafe {
                    libc::accept4(fd.as_raw_fd(), std::ptr::from_mut(&mut addr).cast(), &raw mut len, flags)
                })?;
                // SAFETY: `fd` vient d'être créé et n'appartient à personne d'autre.
                Ok((unsafe { OwnedFd::from_raw_fd(fd) }, addr))
            });
            if let Ok(result) = result {
                let (fd, addr) = result?;
                return Ok((Self::from_fd(fd)?, addr));
            }
        }
    }

    /// Socket de gestion du noyau. Demande `CAP_NET_ADMIN`.
    pub fn mgmt() -> io::Result<Self> {
        let socket = Self::new(libc::SOCK_RAW, BTPROTO_HCI)?;
        socket.bind(&SockaddrHci { family: AF_BLUETOOTH as u16, dev: HCI_DEV_NONE, channel: HCI_CHANNEL_CONTROL })?;
        Ok(socket)
    }

    fn l2_addr(addr: BdAddr, addr_type: AddrType, port: Port) -> SockaddrL2 {
        let (psm, cid) = match port {
            Port::Psm(psm) => (psm, 0),
            Port::Cid(cid) => (0, cid),
        };
        SockaddrL2 {
            family: AF_BLUETOOTH as u16,
            psm: psm.to_le(),
            addr: addr.0,
            cid: cid.to_le(),
            addr_type: addr_type as u8,
        }
    }

    /// Ouvre un canal L2CAP depuis l'adaptateur `local`.
    pub async fn l2cap(
        local: BdAddr,
        remote: (BdAddr, AddrType),
        port: Port,
        security: Security,
        mtu: Option<u16>,
    ) -> io::Result<Self> {
        let socket = Self::new(libc::SOCK_SEQPACKET, BTPROTO_L2CAP)?;
        // Côté local, un canal fixe LE est toujours attaché à l'adresse publique.
        let (local_type, local_port) = match port {
            Port::Cid(_) => (AddrType::LePublic, port),
            Port::Psm(_) => (AddrType::BrEdr, Port::Psm(0)),
        };
        socket.bind(&Self::l2_addr(local, local_type, local_port))?;
        socket.set_security(security)?;
        socket.set_mtu(mtu)?;
        socket.connect(&Self::l2_addr(remote.0, remote.1, port)).await?;
        Ok(socket)
    }

    /// Attend des connexions L2CAP sur tous les adaptateurs.
    pub fn l2cap_listener(port: Port, security: Security, mtu: Option<u16>) -> io::Result<Self> {
        let socket = Self::new(libc::SOCK_SEQPACKET, BTPROTO_L2CAP)?;
        let addr_type = if matches!(port, Port::Cid(_)) { AddrType::LePublic } else { AddrType::BrEdr };
        socket.bind(&Self::l2_addr(BdAddr::ANY, addr_type, port))?;
        socket.set_security(security)?;
        socket.set_mtu(mtu)?;
        socket.listen()?;
        Ok(socket)
    }

    fn set_mtu(&self, mtu: Option<u16>) -> io::Result<()> {
        let Some(mtu) = mtu else { return Ok(()) };
        let mut options: L2capOptions = self.option(SOL_L2CAP, L2CAP_OPTIONS)?;
        options.imtu = mtu;
        self.set_option(SOL_L2CAP, L2CAP_OPTIONS, &options)
    }

    /// Accepte une connexion L2CAP ; rend la socket, l'adresse distante et son type.
    pub async fn accept_l2cap(&self) -> io::Result<(Self, BdAddr, u8)> {
        let (socket, addr) = self.accept_raw::<SockaddrL2>().await?;
        Ok((socket, BdAddr(addr.addr), addr.addr_type))
    }

    /// Adresse de l'adaptateur qui porte ce canal L2CAP.
    pub fn local_l2cap(&self) -> io::Result<BdAddr> {
        self.local::<SockaddrL2>().map(|a| BdAddr(a.addr))
    }

    /// Adresse de l'adaptateur qui porte ce canal RFCOMM.
    pub fn local_rfcomm(&self) -> io::Result<BdAddr> {
        self.local::<SockaddrRc>().map(|a| BdAddr(a.addr))
    }

    fn local<T: Copy>(&self) -> io::Result<T> {
        // SAFETY: les adresses de sockets sont des structures d'entiers, valides à zéro.
        let mut addr: T = unsafe { zeroed() };
        let mut len = size_of::<T>() as libc::socklen_t;
        // SAFETY: `addr` et `len` sont valides en écriture pendant l'appel.
        check(unsafe { libc::getsockname(self.raw(), std::ptr::from_mut(&mut addr).cast(), &raw mut len) })?;
        Ok(addr)
    }

    /// Tailles maximales en réception et en émission d'un canal L2CAP.
    pub fn l2cap_mtu(&self) -> io::Result<(u16, u16)> {
        let options: L2capOptions = self.option(SOL_L2CAP, L2CAP_OPTIONS)?;
        Ok((options.imtu, options.omtu))
    }

    /// Exige un niveau de sécurité. Sur un canal LE déjà ouvert, le noyau chiffre alors le lien.
    pub fn set_security(&self, security: Security) -> io::Result<()> {
        self.set_option(SOL_BLUETOOTH, BT_SECURITY, &BtSecurity { level: security as u8, key_size: 0 })
    }

    fn rc_addr(addr: BdAddr, channel: u8) -> SockaddrRc {
        SockaddrRc { family: AF_BLUETOOTH as u16, addr: addr.0, channel }
    }

    pub async fn rfcomm(local: BdAddr, remote: BdAddr, channel: u8, security: Security) -> io::Result<Self> {
        let socket = Self::new(libc::SOCK_STREAM, BTPROTO_RFCOMM)?;
        socket.bind(&Self::rc_addr(local, 0))?;
        socket.set_security(security)?;
        socket.connect(&Self::rc_addr(remote, channel)).await?;
        Ok(socket)
    }

    /// Attend des connexions RFCOMM ; le noyau choisit le canal si `channel` vaut zéro.
    pub fn rfcomm_listener(channel: u8, security: Security) -> io::Result<(Self, u8)> {
        let socket = Self::new(libc::SOCK_STREAM, BTPROTO_RFCOMM)?;
        socket.bind(&Self::rc_addr(BdAddr::ANY, channel))?;
        socket.set_security(security)?;
        socket.listen()?;
        let channel = socket.local::<SockaddrRc>()?.channel;
        Ok((socket, channel))
    }

    pub async fn accept_rfcomm(&self) -> io::Result<(Self, BdAddr)> {
        let (socket, addr) = self.accept_raw::<SockaddrRc>().await?;
        Ok((socket, BdAddr(addr.addr)))
    }

    /// Reçoit un paquet. Une fin de connexion rend une erreur `UnexpectedEof`.
    pub async fn recv(&self, max: usize) -> io::Result<Vec<u8>> {
        let mut buffer = vec![0u8; max];
        let len = self.recv_into(&mut buffer).await?;
        buffer.truncate(len);
        Ok(buffer)
    }

    /// Même chose dans un tampon déjà alloué ; rend la taille du paquet.
    pub async fn recv_into(&self, buffer: &mut [u8]) -> io::Result<usize> {
        let len = self
            .0
            .async_io(Interest::READABLE, |fd| {
                // SAFETY: `buffer` est valide en écriture sur toute sa longueur.
                let n = unsafe { libc::recv(fd.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len(), 0) };
                usize::try_from(n).map_err(|_| io::Error::last_os_error())
            })
            .await?;
        if len == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(len)
    }

    /// Envoie un paquet entier.
    pub async fn send(&self, data: &[u8]) -> io::Result<()> {
        let sent = self
            .0
            .async_io(Interest::WRITABLE, |fd| {
                // SAFETY: `data` est valide en lecture sur toute sa longueur.
                let n = unsafe { libc::send(fd.as_raw_fd(), data.as_ptr().cast(), data.len(), libc::MSG_NOSIGNAL) };
                usize::try_from(n).map_err(|_| io::Error::last_os_error())
            })
            .await?;
        if sent == data.len() { Ok(()) } else { Err(io::ErrorKind::WriteZero.into()) }
    }

    /// Sépare la socket, à confier à un autre processus, d'un témoin de sa fermeture.
    pub fn into_parts(self) -> io::Result<(OwnedFd, Hangup)> {
        let fd = self.0.into_inner();
        // Un second descripteur, surveillé pour des données urgentes qui n'existent pas en Bluetooth : seule la
        // fermeture, que le noyau signale toujours, réveille le démon. Le trafic de l'autre processus, jamais.
        let watched = watch(fd.try_clone()?, Interest::PRIORITY)?;
        Ok((fd, Hangup(watched)))
    }

    /// Coupe la connexion pour tous les détenteurs du descripteur.
    pub fn shutdown_fd(fd: &OwnedFd) {
        // SAFETY: appel sans pointeur. Une socket déjà fermée par l'autre côté rend une erreur sans conséquence.
        unsafe { libc::shutdown(fd.as_raw_fd(), libc::SHUT_RDWR) };
    }

    /// L'autre côté a raccroché.
    pub fn is_hung_up(&self) -> bool {
        poll(self.raw(), 0) & (libc::POLLHUP | libc::POLLERR) != 0
    }

    /// Coupe la connexion pour tous les détenteurs de la socket.
    pub fn shutdown(&self) {
        Self::shutdown_fd(self.0.get_ref());
    }
}

/// Témoin de fermeture d'une socket détenue par un autre processus.
#[derive(Debug)]
pub struct Hangup(AsyncFd<OwnedFd>);

impl Hangup {
    /// Attend la fermeture, sans consommer les données destinées à l'autre processus.
    pub async fn wait(&self) {
        loop {
            let Ok(mut guard) = self.0.ready(Interest::PRIORITY).await else { return };
            if poll(self.0.as_raw_fd(), 0) & (libc::POLLHUP | libc::POLLERR) != 0 {
                return;
            }
            guard.clear_ready();
        }
    }
}

/// État instantané d'un descripteur.
fn poll(fd: libc::c_int, events: libc::c_short) -> libc::c_short {
    let mut poll = libc::pollfd { fd, events, revents: 0 };
    // SAFETY: `poll` désigne un unique descripteur valide ; le délai nul rend l'appel immédiat.
    if unsafe { libc::poll(&raw mut poll, 1, 0) } > 0 { poll.revents } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_layouts() {
        assert_eq!(size_of::<SockaddrHci>(), 6);
        assert_eq!(size_of::<SockaddrL2>(), 14);
        assert_eq!(size_of::<SockaddrRc>(), 10);
        assert_eq!(size_of::<L2capOptions>(), 12);
        assert_eq!(size_of::<BtSecurity>(), 2);
    }
}
