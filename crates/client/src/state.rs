//! État présenté à l'utilisateur, le même pour l'interface graphique et pour `--json`.

use crate::{
    audio::Audio,
    bluez::{self, Bluez, Properties, get, optional},
};
use hdg_bluetooth_proto::{Uuid, uuid};
use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Adapter {
    pub path: String,
    pub address: String,
    pub name: String,
    pub powered: bool,
    pub discoverable: bool,
    pub discovering: bool,
}

/// Famille d'appareils, qui décide du pictogramme et du libellé.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Headset,
    Speaker,
    Phone,
    Computer,
    Keyboard,
    Mouse,
    Tablet,
    Gamepad,
    Watch,
    Camera,
    Printer,
    Other,
}

impl Kind {
    fn new(icon: &str, appearance: u16) -> Self {
        const WATCH: u16 = 3;
        match icon {
            "audio-headset" | "audio-headphones" => Self::Headset,
            "audio-card" | "multimedia-player" => Self::Speaker,
            "phone" | "modem" => Self::Phone,
            "computer" => Self::Computer,
            "input-keyboard" => Self::Keyboard,
            "input-mouse" => Self::Mouse,
            "input-tablet" => Self::Tablet,
            "input-gaming" => Self::Gamepad,
            "camera-photo" | "camera-video" => Self::Camera,
            "printer" => Self::Printer,
            // La norme range la catégorie dans les dix bits de poids fort.
            _ if appearance >> 6 == WATCH => Self::Watch,
            _ => Self::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Headset => "Casque",
            Self::Speaker => "Enceinte",
            Self::Phone => "Téléphone",
            Self::Computer => "Ordinateur",
            Self::Keyboard => "Clavier",
            Self::Mouse => "Souris",
            Self::Tablet => "Tablette graphique",
            Self::Gamepad => "Manette",
            Self::Watch => "Montre",
            Self::Camera => "Appareil photo",
            Self::Printer => "Imprimante",
            Self::Other => "Appareil",
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub path: String,
    pub address: String,
    /// Nom affiché : celui choisi par l'utilisateur, ou celui de l'appareil.
    pub name: String,
    /// L'appareil n'a pas encore donné son nom.
    pub anonymous: bool,
    pub kind: Kind,
    pub label: &'static str,
    pub paired: bool,
    pub connected: bool,
    pub trusted: bool,
    pub blocked: bool,
    pub rssi: Option<i16>,
    pub battery: Option<u8>,
    /// Accepte l'envoi de fichiers.
    pub receives_files: bool,
    pub services: Vec<String>,
    /// Action en cours, renseignée par l'agent.
    pub busy: Option<&'static str>,
    pub audio: Option<Audio>,
}

impl Device {
    fn new(bluez: &Bluez, path: String, properties: &Properties) -> Self {
        let address: String = get(properties, "Address");
        let kind = Kind::new(&get::<String>(properties, "Icon"), get(properties, "Appearance"));
        let services: Vec<Uuid> =
            get::<Vec<String>>(properties, "UUIDs").iter().filter_map(|u| u.parse().ok()).collect();
        // Le démon rend l'adresse, avec des tirets, quand l'appareil n'a pas de nom.
        let alias: String = get(properties, "Alias");
        let anonymous = alias.is_empty() || alias.replace('-', ":") == address;
        Self {
            name: if anonymous { address.clone() } else { alias },
            anonymous,
            label: kind.label(),
            kind,
            paired: get(properties, "Paired"),
            connected: get(properties, "Connected"),
            trusted: get(properties, "Trusted"),
            blocked: get(properties, "Blocked"),
            rssi: optional(properties, "RSSI"),
            battery: bluez.properties(&path, bluez::BATTERY).and_then(|b| optional(&b, "Percentage")),
            receives_files: services.contains(&uuid::OBEX_PUSH),
            services: services.iter().filter_map(|u| uuid::label(*u)).map(str::to_owned).collect(),
            busy: None,
            audio: None,
            path,
            address,
        }
    }

    /// Les appareils connectés d'abord, puis les appairés, puis ceux des alentours, du plus proche au plus lointain.
    fn rank(&self) -> (bool, bool, bool, bool, i16, String) {
        // La force du signal varie sans cesse : par pas de 10 dB, la liste ne danse pas sous le pointeur.
        let distance = if self.paired { 0 } else { -self.rssi.unwrap_or(-120) / 10 };
        (!self.connected, !self.paired, self.blocked, self.anonymous, distance, self.name.to_lowercase())
    }
}

pub fn adapter(bluez: &Bluez) -> Option<Adapter> {
    let (path, properties) = bluez.adapter()?;
    Some(Adapter {
        path,
        address: get(&properties, "Address"),
        name: get(&properties, "Alias"),
        powered: get(&properties, "Powered"),
        discoverable: get(&properties, "Discoverable"),
        discovering: get(&properties, "Discovering"),
    })
}

pub fn devices(bluez: &Bluez) -> Vec<Device> {
    let mut devices: Vec<_> =
        bluez.with(bluez::DEVICE).into_iter().map(|(path, p)| Device::new(bluez, path, &p)).collect();
    devices.sort_by_cached_key(Device::rank);
    devices
}

/// Retrouve un appareil par son adresse, son nom, ou une partie de son nom qui ne prête pas à confusion.
pub fn find<'a>(devices: &'a [Device], wanted: &str) -> anyhow::Result<&'a Device> {
    let lower = wanted.to_lowercase();
    if let Some(device) = devices.iter().find(|d| d.address.eq_ignore_ascii_case(wanted)) {
        return Ok(device);
    }
    let exact: Vec<_> = devices.iter().filter(|d| d.name.to_lowercase() == lower).collect();
    let near = || devices.iter().filter(|d| d.name.to_lowercase().contains(&lower)).collect();
    let found = if exact.is_empty() { near() } else { exact };
    match found[..] {
        [device] => Ok(device),
        [] => anyhow::bail!("aucun appareil ne correspond à « {wanted} »"),
        _ => {
            let names: Vec<_> = found.iter().map(|d| format!("{} ({})", d.name, d.address)).collect();
            anyhow::bail!("« {wanted} » désigne plusieurs appareils : {}", names.join(", "))
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn device(name: &str, address: &str) -> Device {
        Device {
            path: format!("/org/bluez/hci0/dev_{}", address.replace(':', "_")),
            address: address.to_owned(),
            name: name.to_owned(),
            anonymous: false,
            kind: Kind::Other,
            label: Kind::Other.label(),
            paired: true,
            connected: false,
            trusted: true,
            blocked: false,
            rssi: None,
            battery: None,
            receives_files: false,
            services: vec![],
            busy: None,
            audio: None,
        }
    }

    #[test]
    fn devices_are_found_by_address_name_or_part_of_it() {
        let devices = [
            device("Casque", "11:22:33:44:55:66"),
            device("Casque de Léa", "AA:22:33:44:55:66"),
            device("Clavier", "BB:22:33:44:55:66"),
        ];
        let name = |wanted| find(&devices, wanted).map(|d| d.address.as_str());
        assert_eq!(name("aa:22:33:44:55:66").unwrap(), "AA:22:33:44:55:66");
        assert_eq!(name("casque").unwrap(), "11:22:33:44:55:66");
        assert_eq!(name("LÉA").unwrap(), "AA:22:33:44:55:66");
        assert!(name("c").unwrap_err().to_string().contains("plusieurs"));
        assert!(name("souris").is_err());
    }

    #[test]
    fn the_list_is_ordered_by_use() {
        let mut near = device("Zoé", "00:00:00:00:00:01");
        (near.paired, near.rssi) = (false, Some(-41));
        let mut far = device("Abel", "00:00:00:00:00:02");
        (far.paired, far.rssi) = (false, Some(-88));
        let mut on = device("Souris", "00:00:00:00:00:03");
        on.connected = true;
        let mut devices = [far, near, device("Clavier", "00:00:00:00:00:04"), on];
        devices.sort_by_cached_key(Device::rank);
        assert_eq!(devices.map(|d| d.name), ["Souris", "Clavier", "Zoé", "Abel"]);
    }

    #[test]
    fn watches_are_recognised_by_their_appearance() {
        assert_eq!(Kind::new("", 0x00C1), Kind::Watch);
        assert_eq!(Kind::new("input-mouse", 0), Kind::Mouse);
    }
}
