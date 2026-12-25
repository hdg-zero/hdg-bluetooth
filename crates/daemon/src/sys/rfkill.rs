//! Interrupteur logiciel des radios (`rfkill`).

use super::watch;
use std::{
    collections::HashSet,
    fs,
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};
use tokio::io::{Interest, unix::AsyncFd};

const BLUETOOTH: u8 = 2;
const DELETED: u8 = 1;
/// Taille de `struct rfkill_event`. Les noyaux récents y ajoutent des champs, que ce format laisse de côté.
const EVENT_SIZE: usize = 8;

/// Suit les interrupteurs des radios Bluetooth.
pub struct Switches {
    file: AsyncFd<fs::File>,
    blocked: Blocked,
}

impl Switches {
    pub fn open() -> io::Result<Self> {
        let file = fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open("/dev/rfkill")?;
        Ok(Self { file: watch(file, Interest::READABLE)?, blocked: Blocked::default() })
    }

    /// Attend qu'une radio Bluetooth soit débloquée.
    pub async fn unblocked(&mut self) -> io::Result<()> {
        loop {
            let mut event = [0; EVENT_SIZE];
            // Un événement par lecture : le noyau n'en rend jamais deux à la fois.
            self.file.async_io(Interest::READABLE, |mut file| file.read_exact(&mut event)).await?;
            if self.blocked.update(event) {
                return Ok(());
            }
        }
    }
}

/// Interrupteurs qui coupent leur radio.
#[derive(Default)]
struct Blocked(HashSet<u32>);

impl Blocked {
    /// Prend acte d'un événement ; vrai si une radio Bluetooth vient d'être débloquée.
    fn update(&mut self, [a, b, c, d, kind, operation, soft, hard]: [u8; EVENT_SIZE]) -> bool {
        let switch = u32::from_ne_bytes([a, b, c, d]);
        if kind != BLUETOOTH {
            return false;
        }
        if operation == DELETED {
            self.0.remove(&switch);
            return false;
        }
        if soft != 0 || hard != 0 {
            self.0.insert(switch);
            return false;
        }
        self.0.remove(&switch)
    }
}

/// Lève le blocage logiciel d'un contrôleur. Rend `false` si un interrupteur physique le bloque.
pub fn unblock(index: u16) -> io::Result<bool> {
    let Some(switch) = find(Path::new("/sys/class/bluetooth").join(format!("hci{index}")).as_path())? else {
        return Ok(true);
    };
    if fs::read_to_string(switch.join("hard"))?.trim() == "1" {
        return Ok(false);
    }
    fs::write(switch.join("soft"), "0")?;
    Ok(true)
}

fn find(controller: &Path) -> io::Result<Option<std::path::PathBuf>> {
    for entry in fs::read_dir(controller)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with("rfkill") {
            return Ok(Some(entry.path()));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_lifted_block_counts() {
        const ADDED: u8 = 0;
        const CHANGED: u8 = 2;
        const WIFI: u8 = 1;
        let mut blocked = Blocked::default();
        let mut on = |kind, operation, soft, hard| blocked.update([1, 0, 0, 0, kind, operation, soft, hard]);
        assert!(!on(BLUETOOTH, ADDED, 0, 0));
        assert!(!on(BLUETOOTH, CHANGED, 1, 0));
        assert!(!on(WIFI, CHANGED, 0, 0));
        assert!(!on(BLUETOOTH, CHANGED, 0, 1), "l'interrupteur physique bloque encore");
        assert!(on(BLUETOOTH, CHANGED, 0, 0));
        assert!(!on(BLUETOOTH, CHANGED, 0, 0));
        assert!(!on(BLUETOOTH, CHANGED, 1, 0));
        assert!(!on(BLUETOOTH, DELETED, 0, 0));
        assert!(!on(BLUETOOTH, ADDED, 0, 0));
    }
}
