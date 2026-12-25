//! Données conservées entre deux démarrages : réglages des adaptateurs, appareils et clés.
//!
//! Un fichier JSON par appareil. Chaque écriture passe par un fichier temporaire puis un renommage : une coupure
//! de courant laisse toujours l'ancienne version ou la nouvelle, jamais un fichier tronqué.

use crate::device::Bearer;
use hdg_bluetooth_proto::{
    AddrType, BdAddr, Uuid,
    mgmt::{ConnParam, IdentityKey, LinkKey, LongTermKey},
};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

/// Octets écrits en hexadécimal.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Hex(pub Vec<u8>);

impl std::fmt::Debug for Hex {
    // Le contenu peut être une clé : il n'apparaît jamais dans les journaux.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Hex({} octets)", self.0.len())
    }
}

impl Hex {
    pub fn parse(text: &str) -> Option<Self> {
        if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
            .collect::<Option<_>>()
            .map(Self)
    }

    fn key(&self) -> Option<[u8; 16]> {
        self.0.as_slice().try_into().ok()
    }
}

impl Serialize for Hex {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut text = String::with_capacity(self.0.len() * 2);
        for byte in &self.0 {
            let _ = write!(text, "{byte:02x}");
        }
        serializer.serialize_str(&text)
    }
}

impl<'de> Deserialize<'de> for Hex {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).ok_or_else(|| serde::de::Error::custom("hexadécimal invalide"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AdapterConfig {
    /// Nom choisi par l'utilisateur ; sinon, le nom de la machine.
    pub alias: Option<String>,
    /// Dernier choix de l'utilisateur, appliqué au démarrage.
    pub powered: bool,
    pub discoverable_timeout: u32,
}

impl Default for AdapterConfig {
    fn default() -> Self {
        Self { alias: None, powered: true, discoverable_timeout: 180 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredLinkKey {
    pub value: Hex,
    pub kind: u8,
    #[serde(default)]
    pub pin_len: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredLongTermKey {
    pub value: Hex,
    pub kind: u8,
    pub central: bool,
    pub enc_size: u8,
    pub ediv: u16,
    pub rand: u64,
}

/// Identité du produit : source, fabricant, modèle, version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Product {
    pub source: u16,
    pub vendor: u16,
    pub product: u16,
    pub version: u16,
}

impl Product {
    /// Forme `modalias` attendue par udev et PipeWire.
    pub fn modalias(self) -> String {
        let bus = if self.source == 1 { "bluetooth" } else { "usb" };
        format!("{bus}:v{:04X}p{:04X}d{:04X}", self.vendor, self.product, self.version)
    }
}

/// Fiche HID d'un clavier ou d'une souris BR/EDR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HidInfo {
    pub descriptor: Hex,
    pub country: u8,
    pub subclass: u8,
    /// L'appareil reprend lui-même contact à la première touche.
    pub reconnects: bool,
}

/// Service RFCOMM annoncé par l'appareil.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RfcommService {
    pub channel: u8,
    pub version: u16,
    pub features: u16,
}

/// Rapport HID d'un périphérique LE.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HogpReport {
    pub handle: u16,
    /// Descripteur qui active les notifications.
    pub config: Option<u16>,
    pub id: u8,
    /// 1 : entrée, 2 : sortie, 3 : réglage.
    pub kind: u8,
}

/// Services LE utiles, retenus pour qu'une touche soit prise en compte dès la reconnexion.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GattCache {
    pub hid: Vec<HogpService>,
    /// Niveau de batterie : valeur et descripteur de notification.
    pub battery: Option<(u16, Option<u16>)>,
    /// Signalement d'un changement de services.
    pub service_changed: Option<(u16, u16)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HogpService {
    pub descriptor: Hex,
    pub country: u8,
    pub reports: Vec<HogpReport>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceRecord {
    pub name: Option<String>,
    pub alias: Option<String>,
    pub class: Option<u32>,
    pub appearance: Option<u16>,
    /// L'appareil a été vu en BR/EDR.
    pub bredr: bool,
    /// L'appareil a été vu en LE ; vrai si son adresse est aléatoire.
    pub le_random: Option<bool>,
    pub trusted: bool,
    pub blocked: bool,
    /// Droit de réveiller la machine ; sans choix, seuls les claviers et souris l'ont.
    pub wake: Option<bool>,
    /// Connecté lors de l'arrêt ou de la mise en veille : à reconnecter.
    pub reconnect: bool,
    pub uuids: Vec<Uuid>,
    pub product: Option<Product>,
    pub link_key: Option<StoredLinkKey>,
    pub long_term_keys: Vec<StoredLongTermKey>,
    pub identity_key: Option<Hex>,
    /// Intervalles minimal et maximal, latence, délai de coupure.
    pub conn_param: Option<[u16; 4]>,
    /// Services BR/EDR connus : `None` tant que l'appareil n'a pas été interrogé.
    pub rfcomm: Option<BTreeMap<Uuid, RfcommService>>,
    pub hid: Option<HidInfo>,
    pub gatt: Option<GattCache>,
}

impl DeviceRecord {
    pub fn bonded(&self) -> bool {
        self.bonded_on(Bearer::BrEdr) || self.bonded_on(Bearer::Le)
    }

    /// Les clés d'un transport ne prouvent rien sur l'autre.
    pub fn bonded_on(&self, bearer: Bearer) -> bool {
        match bearer {
            Bearer::BrEdr => self.link_key.is_some(),
            Bearer::Le => !self.long_term_keys.is_empty(),
        }
    }

    pub fn le_type(&self) -> Option<AddrType> {
        self.le_random.map(|random| if random { AddrType::LeRandom } else { AddrType::LePublic })
    }

    pub fn set_link_key(&mut self, key: &LinkKey) {
        self.link_key = Some(StoredLinkKey { value: Hex(key.value.to_vec()), kind: key.kind, pin_len: key.pin_len });
    }

    /// Une clé remplace celle du même rôle.
    pub fn set_long_term_key(&mut self, key: &LongTermKey) {
        self.long_term_keys.retain(|k| k.central != key.central);
        self.long_term_keys.push(StoredLongTermKey {
            value: Hex(key.value.to_vec()),
            kind: key.kind,
            central: key.central,
            enc_size: key.enc_size,
            ediv: key.ediv,
            rand: key.rand,
        });
    }

    pub fn forget_keys(&mut self) {
        self.link_key = None;
        self.long_term_keys.clear();
        self.identity_key = None;
    }

    /// Clés au format du noyau.
    pub fn kernel_keys(&self, addr: BdAddr) -> KernelKeys {
        let le = self.le_type().unwrap_or(AddrType::LePublic);
        KernelKeys {
            link: self.link_key.as_ref().and_then(|k| {
                let value = k.value.key()?;
                Some(LinkKey { addr, addr_type: AddrType::BrEdr, kind: k.kind, value, pin_len: k.pin_len })
            }),
            long_term: self
                .long_term_keys
                .iter()
                .filter_map(|k| {
                    Some(LongTermKey {
                        addr,
                        addr_type: le,
                        kind: k.kind,
                        central: k.central,
                        enc_size: k.enc_size,
                        ediv: k.ediv,
                        rand: k.rand,
                        value: k.value.key()?,
                    })
                })
                .collect(),
            identity: self
                .identity_key
                .as_ref()
                .and_then(|k| Some(IdentityKey { addr, addr_type: le, value: k.key()? })),
            conn_param: self.conn_param.map(|[min_interval, max_interval, latency, timeout]| ConnParam {
                addr,
                addr_type: le,
                min_interval,
                max_interval,
                latency,
                timeout,
            }),
        }
    }
}

pub struct KernelKeys {
    pub link: Option<LinkKey>,
    pub long_term: Vec<LongTermKey>,
    pub identity: Option<IdentityKey>,
    pub conn_param: Option<ConnParam>,
}

/// Dossier d'un adaptateur.
#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(root: &Path, adapter: BdAddr) -> Self {
        Self { dir: root.join(adapter.to_string()) }
    }

    /// Cet adaptateur a déjà été géré par le démon.
    pub fn exists(&self) -> bool {
        self.adapter_file().exists()
    }

    fn adapter_file(&self) -> PathBuf {
        self.dir.join("adapter.json")
    }

    fn device_file(&self, addr: BdAddr) -> PathBuf {
        self.dir.join("devices").join(format!("{addr}.json"))
    }

    pub fn load_adapter(&self) -> AdapterConfig {
        load(&self.adapter_file()).unwrap_or_default()
    }

    pub fn save_adapter(&self, config: &AdapterConfig) -> io::Result<()> {
        save(&self.adapter_file(), config)
    }

    /// Un fichier illisible est écarté et signalé : il ne prive pas des autres appareils.
    pub fn load_devices(&self) -> HashMap<BdAddr, DeviceRecord> {
        let Ok(entries) = fs::read_dir(self.dir.join("devices")) else { return HashMap::new() };
        entries
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                if path.extension()? != "json" {
                    return None;
                }
                let addr = path.file_stem()?.to_str()?.parse().ok()?;
                Some((addr, load(&path)?))
            })
            .collect()
    }

    pub fn save_device(&self, addr: BdAddr, record: &DeviceRecord) -> io::Result<()> {
        save(&self.device_file(addr), record)
    }

    pub fn remove_device(&self, addr: BdAddr) -> io::Result<()> {
        match fs::remove_file(self.device_file(addr)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

fn load<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let text = match fs::read(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::error!(%error, path = %path.display(), "lecture impossible");
            return None;
        }
    };
    serde_json::from_slice(&text)
        .inspect_err(|error| tracing::error!(%error, path = %path.display(), "fichier illisible, ignoré"))
        .ok()
}

fn save<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let temporary = path.with_extension("tmp");
    let mut file = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&temporary)?;
    let mut text = serde_json::to_vec_pretty(value)?;
    text.push(b'\n');
    file.write_all(&text)?;
    file.sync_all()?;
    fs::rename(&temporary, path)?;
    File::open(dir)?.sync_all()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Dossier temporaire supprimé en fin de test.
    pub struct TempDir(pub PathBuf);

    impl TempDir {
        pub fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("hdg-{name}-{}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const ADAPTER: BdAddr = BdAddr([1, 0, 0, 0, 0, 0]);
    const DEVICE: BdAddr = BdAddr([2, 0, 0, 0, 0, 0]);

    fn record() -> DeviceRecord {
        let mut record = DeviceRecord { name: Some("Casque".into()), bredr: true, ..Default::default() };
        let addr_type = AddrType::BrEdr;
        record.set_link_key(&LinkKey { addr: DEVICE, addr_type, kind: 4, value: [0xAB; 16], pin_len: 0 });
        record
    }

    #[test]
    fn devices_survive_a_restart() {
        let dir = TempDir::new("store");
        let store = Store::new(&dir.0, ADAPTER);
        assert!(!store.exists());
        store.save_adapter(&AdapterConfig { powered: false, ..Default::default() }).unwrap();
        store.save_device(DEVICE, &record()).unwrap();

        let store = Store::new(&dir.0, ADAPTER);
        assert!(store.exists() && !store.load_adapter().powered);
        assert_eq!(store.load_devices(), HashMap::from([(DEVICE, record())]));
        assert!(record().bonded());
        assert_eq!(record().kernel_keys(DEVICE).link.unwrap().value, [0xAB; 16]);

        store.remove_device(DEVICE).unwrap();
        store.remove_device(DEVICE).unwrap();
        assert!(store.load_devices().is_empty());
    }

    #[test]
    fn keys_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new("store-mode");
        let store = Store::new(&dir.0, ADAPTER);
        store.save_device(DEVICE, &record()).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&store.device_file(DEVICE)), 0o600);
        assert_eq!(mode(&store.dir), 0o700);
        assert!(!format!("{:?}", record()).contains("171"));
    }

    #[test]
    fn a_corrupt_file_does_not_hide_the_others() {
        let dir = TempDir::new("store-corrupt");
        let store = Store::new(&dir.0, ADAPTER);
        store.save_device(DEVICE, &record()).unwrap();
        fs::write(store.device_file(BdAddr([3, 0, 0, 0, 0, 0])), "{").unwrap();
        assert_eq!(store.load_devices().len(), 1);
    }

    #[test]
    fn modalias() {
        let product = Product { source: 2, vendor: 0x05AC, product: 0x200E, version: 0x0100 };
        assert_eq!(product.modalias(), "usb:v05ACp200Ed0100");
    }
}
