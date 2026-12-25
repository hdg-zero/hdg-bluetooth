//! Réinitialisation d'un contrôleur figé.
//!
//! Beaucoup de puces USB cessent de répondre au réveil de la machine. Retirer puis rendre l'autorisation USB
//! équivaut à les débrancher et les rebrancher : le pilote repart de zéro et recharge le micrologiciel.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::time::sleep;

/// Moyen de réinitialiser un contrôleur, retenu tant qu'il est présent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handle {
    /// Dossier du périphérique USB dans sysfs.
    Usb(PathBuf),
    /// Pilote et nom du périphérique, pour les autres bus.
    Driver { driver: PathBuf, device: String },
}

impl Handle {
    /// Cherche le périphérique matériel derrière `hciN`.
    #[must_use]
    pub fn find(index: u16) -> Option<Self> {
        Self::find_in(Path::new("/sys/class/bluetooth"), index)
    }

    fn find_in(class: &Path, index: u16) -> Option<Self> {
        let device = class.join(format!("hci{index}/device")).canonicalize().ok()?;
        // L'interface USB (1-7:1.0) est rangée dans le dossier du périphérique (1-7).
        if let Some(parent) = device.parent()
            && parent.join("authorized").exists()
            && parent.join("idVendor").exists()
        {
            return Some(Self::Usb(parent.to_owned()));
        }
        let driver = device.join("driver").canonicalize().ok()?;
        let name = device.file_name()?.to_str()?.to_owned();
        Some(Self::Driver { driver, device: name })
    }

    /// Le matériel est encore visible du système.
    #[must_use]
    pub fn present(&self) -> bool {
        match self {
            Self::Usb(path) => path.join("authorized").exists(),
            Self::Driver { driver, .. } => driver.exists(),
        }
    }

    pub async fn reset(&self) -> io::Result<()> {
        const PAUSE: Duration = Duration::from_millis(500);
        match self {
            Self::Usb(path) => {
                let authorized = path.join("authorized");
                fs::write(&authorized, "0")?;
                let back = Restore(Some((authorized, "1")));
                sleep(PAUSE).await;
                back.now()
            }
            Self::Driver { driver, device } => {
                fs::write(driver.join("unbind"), device)?;
                let back = Restore(Some((driver.join("bind"), device)));
                sleep(PAUSE).await;
                back.now()
            }
        }
    }
}

/// Rend le contrôleur au système, même si l'arrêt du démon interrompt la réinitialisation.
struct Restore<'a>(Option<(PathBuf, &'a str)>);

impl Restore<'_> {
    fn now(mut self) -> io::Result<()> {
        self.0.take().map_or(Ok(()), |(file, value)| fs::write(file, value))
    }
}

impl Drop for Restore<'_> {
    fn drop(&mut self) {
        if let Some((file, value)) = self.0.take()
            && let Err(error) = fs::write(&file, value)
        {
            tracing::error!(%error, file = %file.display(), "contrôleur non rendu au système");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usb_controller_is_found_through_its_interface() {
        let root = std::env::temp_dir().join(format!("hdg-recovery-{}", std::process::id()));
        let usb = root.join("devices/1-7");
        fs::create_dir_all(usb.join("1-7:1.0")).unwrap();
        fs::create_dir_all(root.join("class/hci0")).unwrap();
        fs::write(usb.join("authorized"), "1").unwrap();
        fs::write(usb.join("idVendor"), "8087").unwrap();
        std::os::unix::fs::symlink(usb.join("1-7:1.0"), root.join("class/hci0/device")).unwrap();

        let handle = Handle::find_in(&root.join("class"), 0).unwrap();
        assert_eq!(handle, Handle::Usb(usb.canonicalize().unwrap()));
        assert!(handle.present());
        assert_eq!(Handle::find_in(&root.join("class"), 1), None);
        fs::remove_dir_all(root).unwrap();
    }
}
