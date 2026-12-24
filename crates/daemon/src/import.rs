//! Reprise des appairages de BlueZ au premier démarrage : aucun appareil à appairer de nouveau.

use crate::store::{AdapterConfig, DeviceRecord, Hex, Product, StoredLinkKey, StoredLongTermKey};
use hdg_bluetooth_proto::BdAddr;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    str::FromStr,
};

/// Fichier de clés GLib (`[Groupe]`, `Clé=valeur`).
struct KeyFile(HashMap<(String, String), String>);

impl KeyFile {
    fn parse(text: &str) -> Self {
        let mut group = "";
        let mut values = HashMap::new();
        for line in text.lines().map(str::trim) {
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                group = name;
            } else if !line.starts_with('#')
                && let Some((key, value)) = line.split_once('=')
            {
                values.insert((group.to_owned(), key.trim().to_owned()), unescape(value.trim()));
            }
        }
        Self(values)
    }

    fn get(&self, group: &str, key: &str) -> Option<&str> {
        self.0.get(&(group.to_owned(), key.to_owned())).map(String::as_str).filter(|v| !v.is_empty())
    }

    fn is_true(&self, group: &str, key: &str) -> bool {
        self.get(group, key) == Some("true")
    }

    fn list(&self, group: &str, key: &str) -> impl Iterator<Item = &str> {
        self.get(group, key).unwrap_or_default().split(';').filter(|v| !v.is_empty())
    }

    fn number<T: FromStr + TryFrom<u64>>(&self, group: &str, key: &str) -> Option<T> {
        let text = self.get(group, key)?;
        match text.strip_prefix("0x") {
            Some(hex) => u64::from_str_radix(hex, 16).ok()?.try_into().ok(),
            None => text.parse().ok(),
        }
    }

    fn key(&self, group: &str) -> Option<Hex> {
        let text = self.get(group, "Key")?;
        Hex::parse(text.strip_prefix("0x").unwrap_or(text)).filter(|k| k.0.len() == 16)
    }
}

fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match (c, if c == '\\' { chars.next() } else { None }) {
            (_, Some('s')) => out.push(' '),
            (_, Some('n')) => out.push('\n'),
            (_, Some('t')) => out.push('\t'),
            (_, Some('r')) => out.push('\r'),
            (_, Some(other)) => out.push(other),
            (c, None) => out.push(c),
        }
    }
    out
}

/// Lit les réglages et appareils que BlueZ connaît pour cet adaptateur.
pub fn load(root: &Path, adapter: BdAddr) -> Option<(AdapterConfig, HashMap<BdAddr, DeviceRecord>)> {
    let dir: PathBuf = root.join(adapter.to_string());
    let entries = fs::read_dir(&dir).ok()?;
    let mut devices = HashMap::new();
    for entry in entries.flatten() {
        let Some(addr) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else { continue };
        if let Ok(text) = fs::read_to_string(entry.path().join("info")) {
            let record = device(&KeyFile::parse(&text));
            // BlueZ garde aussi des appareils jamais appairés, qui n'ont pas d'intérêt ici.
            if record.bonded() || record.blocked {
                devices.insert(addr, record);
            }
        }
    }
    let settings = KeyFile::parse(&fs::read_to_string(dir.join("settings")).unwrap_or_default());
    let config = AdapterConfig { alias: settings.get("General", "Alias").map(ToOwned::to_owned), ..Default::default() };
    Some((config, devices))
}

fn device(file: &KeyFile) -> DeviceRecord {
    let technologies: Vec<&str> = file.list("General", "SupportedTechnologies").collect();
    let random = file.get("General", "AddressType") == Some("static");
    let long_term = |group: &str, central: bool| {
        Some(StoredLongTermKey {
            value: file.key(group)?,
            kind: file.number(group, "Authenticated").unwrap_or(0),
            central,
            enc_size: file.number(group, "EncSize").unwrap_or(16),
            ediv: file.number(group, "EDiv").unwrap_or(0),
            rand: file.number(group, "Rand").unwrap_or(0),
        })
    };
    let peripheral = long_term("PeripheralLongTermKey", false).or_else(|| long_term("SlaveLongTermKey", false));
    let conn = |key| file.number::<u16>("ConnectionParameters", key);
    DeviceRecord {
        name: file.get("General", "Name").map(ToOwned::to_owned),
        alias: file.get("General", "Alias").map(ToOwned::to_owned),
        class: file.number("General", "Class"),
        appearance: file.number("General", "Appearance"),
        bredr: technologies.contains(&"BR/EDR"),
        le_random: technologies.contains(&"LE").then_some(random),
        trusted: file.is_true("General", "Trusted"),
        blocked: file.is_true("General", "Blocked"),
        wake: file.get("General", "WakeAllowed").map(|v| v == "true"),
        uuids: file.list("General", "Services").filter_map(|u| u.parse().ok()).collect(),
        product: file.number("DeviceID", "Vendor").map(|vendor| Product {
            source: file.number("DeviceID", "Source").unwrap_or(2),
            vendor,
            product: file.number("DeviceID", "Product").unwrap_or(0),
            version: file.number("DeviceID", "Version").unwrap_or(0),
        }),
        link_key: file.key("LinkKey").map(|value| StoredLinkKey {
            value,
            kind: file.number("LinkKey", "Type").unwrap_or(0),
            pin_len: file.number("LinkKey", "PINLength").unwrap_or(0),
        }),
        long_term_keys: long_term("LongTermKey", true).into_iter().chain(peripheral).collect(),
        identity_key: file.key("IdentityResolvingKey"),
        conn_param: (|| Some([conn("MinInterval")?, conn("MaxInterval")?, conn("Latency")?, conn("Timeout")?]))(),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::TempDir;

    const HEADSET: &str = "[General]\nName=Casque\\sde salon\nClass=0x240404\n\
        SupportedTechnologies=BR/EDR;\nTrusted=true\nBlocked=false\n\
        Services=0000110b-0000-1000-8000-00805f9b34fb;0000111e-0000-1000-8000-00805f9b34fb;\n\n\
        [LinkKey]\nKey=000102030405060708090A0B0C0D0E0F\nType=4\nPINLength=0\n\n\
        [DeviceID]\nSource=1\nVendor=76\nProduct=8206\nVersion=256\n";

    const KEYBOARD: &str = "[General]\nName=Clavier\nAppearance=0x03c1\nAddressType=static\n\
        SupportedTechnologies=LE;\nTrusted=true\n\n[IdentityResolvingKey]\nKey=FF0102030405060708090A0B0C0D0E0F\n\n\
        [LongTermKey]\nKey=100102030405060708090A0B0C0D0E0F\nAuthenticated=1\nEncSize=16\nEDiv=4660\n\
        Rand=18446744073709551615\n\n[SlaveLongTermKey]\nKey=200102030405060708090A0B0C0D0E0F\n\
        Authenticated=0\nEncSize=16\nEDiv=1\nRand=2\n\n\
        [ConnectionParameters]\nMinInterval=6\nMaxInterval=9\nLatency=44\nTimeout=216\n";

    #[test]
    fn pairings_are_imported() {
        let dir = TempDir::new("import");
        let adapter = BdAddr([1, 0, 0, 0, 0, 0]);
        let base = dir.0.join(adapter.to_string());
        for (name, info) in [
            ("11:22:33:44:55:66", HEADSET),
            ("C1:22:33:44:55:66", KEYBOARD),
            ("22:22:33:44:55:66", "[General]\nName=Inconnu\n"),
        ] {
            fs::create_dir_all(base.join(name)).unwrap();
            fs::write(base.join(name).join("info"), info).unwrap();
        }
        fs::create_dir_all(base.join("cache")).unwrap();
        fs::write(base.join("settings"), "[General]\nAlias=Bureau\nDiscoverable=false\n").unwrap();

        let (config, devices) = load(&dir.0, adapter).unwrap();
        assert_eq!(config.alias.as_deref(), Some("Bureau"));
        assert_eq!(devices.len(), 2);

        let headset = &devices[&"11:22:33:44:55:66".parse().unwrap()];
        assert_eq!(headset.name.as_deref(), Some("Casque de salon"));
        assert!(headset.bredr && headset.trusted && headset.le_random.is_none());
        assert_eq!(headset.class, Some(0x24_0404));
        assert_eq!(headset.uuids.len(), 2);
        assert_eq!(headset.link_key.as_ref().unwrap().value.0[15], 0x0F);
        assert_eq!(headset.product.unwrap().modalias(), "bluetooth:v004Cp200Ed0100");

        let keyboard = &devices[&"C1:22:33:44:55:66".parse().unwrap()];
        assert_eq!(keyboard.le_random, Some(true));
        assert_eq!(keyboard.appearance, Some(961));
        assert_eq!(keyboard.long_term_keys.len(), 2);
        assert_eq!(keyboard.long_term_keys[0].rand, u64::MAX);
        assert!(keyboard.long_term_keys[0].central && !keyboard.long_term_keys[1].central);
        assert_eq!(keyboard.conn_param, Some([6, 9, 44, 216]));
        assert!(load(&dir.0, BdAddr::ANY).is_none());
    }
}
