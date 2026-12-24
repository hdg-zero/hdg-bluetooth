//! Touches multimédia des casques, présentées comme un clavier (`/dev/uinput`).

use super::{as_bytes, check, fill};
use hdg_bluetooth_proto::avctp::KEY_CODES;
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
};

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const BUS_BLUETOOTH: u16 = 5;
// _IOW('U', 100, int), _IOW('U', 101, int), _IO('U', 1), _IO('U', 2), _IOW('U', 3, struct uinput_setup)
const UI_SET_EVBIT: libc::Ioctl = 0x4004_5564;
const UI_SET_KEYBIT: libc::Ioctl = 0x4004_5565;
const UI_DEV_CREATE: libc::Ioctl = 0x5501;
const UI_DEV_DESTROY: libc::Ioctl = 0x5502;
const UI_DEV_SETUP: libc::Ioctl = 0x405C_5503;

#[repr(C)]
struct Setup {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
    name: [u8; 80],
    ff_effects_max: u32,
}

/// Télécommande virtuelle, retirée à sa libération.
#[derive(Debug)]
pub struct Remote(File);

impl Remote {
    pub fn create(name: &str) -> io::Result<Self> {
        let file = OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open("/dev/uinput")?;
        let mut setup =
            Setup { bustype: BUS_BLUETOOTH, vendor: 0, product: 0, version: 0, name: [0; 80], ff_effects_max: 0 };
        fill(&mut setup.name, name);
        let fd = file.as_raw_fd();
        // SAFETY: les arguments sont des entiers, ou une structure qui vit jusqu'à la fin de l'appel.
        unsafe {
            check(libc::ioctl(fd, UI_SET_EVBIT, libc::c_int::from(EV_KEY)))?;
            for code in KEY_CODES {
                check(libc::ioctl(fd, UI_SET_KEYBIT, libc::c_int::from(code)))?;
            }
            check(libc::ioctl(fd, UI_DEV_SETUP, &raw const setup))?;
            check(libc::ioctl(fd, UI_DEV_CREATE))?;
        }
        Ok(Self(file))
    }

    /// Enfonce ou relâche une touche.
    pub fn key(&self, code: u16, pressed: bool) -> io::Result<()> {
        self.emit(EV_KEY, code, pressed.into())?;
        self.emit(EV_SYN, 0, 0)
    }

    fn emit(&self, kind: u16, code: u16, value: i32) -> io::Result<()> {
        let event = libc::input_event { time: libc::timeval { tv_sec: 0, tv_usec: 0 }, type_: kind, code, value };
        // SAFETY: `input_event` n'a pas d'octets de remplissage.
        (&self.0).write_all(unsafe { as_bytes(&event) })
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        // SAFETY: appel sans pointeur.
        unsafe { libc::ioctl(self.0.as_raw_fd(), UI_DEV_DESTROY) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_layout() {
        assert_eq!(size_of::<Setup>(), 0x5C);
    }
}
