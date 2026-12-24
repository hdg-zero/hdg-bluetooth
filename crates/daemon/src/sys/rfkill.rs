//! Interrupteur logiciel des radios (`rfkill`).

use std::{fs, io, path::Path};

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
