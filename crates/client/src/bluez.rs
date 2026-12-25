//! Accès au démon par le bus système, et copie locale de ses objets.

use anyhow::{Context, anyhow, bail};
use futures_util::Stream;
use hdg_bluetooth_proto::eir;
use ordered_stream::{JoinMultiple, OrderedStreamExt};
use serde::Serialize;
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    time::Duration,
};
use zbus::{Connection, DynamicType, MatchRule, Message, MessageStream, OwnedObjectPath, OwnedVariant, message::Type};

pub const SERVICE: &str = "org.bluez";
pub const ROOT: &str = "/org/bluez";
pub const ADAPTER: &str = "org.bluez.Adapter1";
pub const DEVICE: &str = "org.bluez.Device1";
pub const BATTERY: &str = "org.bluez.Battery1";
pub const TRANSPORT: &str = "org.bluez.MediaTransport1";
/// Interface propre à hdg-bluetoothd : sa présence le distingue de bluetoothd.
pub const EXTENSION: &str = "io.github.hdg_zero.Bluetooth1";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const OBJECT_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";
const BUS: &str = "org.freedesktop.DBus";

const STOPPED: &str = "le service Bluetooth est arrêté (sudo systemctl start hdg-bluetooth)";
/// Un appairage attend une réponse de l'utilisateur ; tout le reste est bien plus court.
const CALL_TIMEOUT: Duration = Duration::from_secs(90);

pub type Properties = HashMap<String, OwnedVariant>;
type Interfaces = HashMap<String, Properties>;

/// Lit une propriété, ou rend la valeur par défaut de son type.
pub fn get<T: TryFrom<OwnedVariant> + Default>(properties: &Properties, name: &str) -> T {
    optional(properties, name).unwrap_or_default()
}

pub fn optional<T: TryFrom<OwnedVariant>>(properties: &Properties, name: &str) -> Option<T> {
    properties.get(name).cloned().and_then(|value| T::try_from(value).ok())
}

/// Nom affiché d'un appareil. Il vient de la radio et finit dans un terminal ou une fenêtre : `bluetoothd`, que ce client
/// sait aussi piloter, le rend sans retirer les caractères trompeurs.
pub fn alias(properties: &Properties) -> String {
    eir::text(get::<String>(properties, "Alias").as_bytes()).unwrap_or_default()
}

/// Erreur en clair, sans le nom D-Bus.
pub fn explain(error: zbus::Error) -> anyhow::Error {
    match error {
        zbus::Error::MethodError(name, detail, _) => match (name.as_str(), detail) {
            ("org.freedesktop.DBus.Error.ServiceUnknown" | "org.freedesktop.DBus.Error.NameHasNoOwner", _) => {
                anyhow!(STOPPED)
            }
            ("org.freedesktop.DBus.Error.NoReply", _) => anyhow!("le service Bluetooth n'a pas répondu"),
            (_, Some(detail)) if !detail.is_empty() => anyhow!(detail),
            (name, _) => anyhow!(name.to_owned()),
        },
        other => anyhow!(other),
    }
}

pub struct Bluez {
    pub conn: Connection,
    objects: RefCell<BTreeMap<String, Interfaces>>,
    owner: RefCell<Option<String>>,
}

impl Bluez {
    pub async fn connect() -> anyhow::Result<Self> {
        let conn = zbus::connection::Builder::system()
            .method_timeout(CALL_TIMEOUT)
            .build()
            .await
            .context("connexion au bus système")?;
        Ok(Self { conn, objects: RefCell::default(), owner: RefCell::default() })
    }

    /// Connexion et lecture immédiate de l'état : ce qu'il faut à une commande.
    pub async fn open() -> anyhow::Result<Self> {
        let bluez = Self::connect().await?;
        bluez.load().await?;
        Ok(bluez)
    }

    pub async fn load(&self) -> anyhow::Result<()> {
        let owner: String = self
            .conn
            .call_method(Some(BUS), "/org/freedesktop/DBus", Some(BUS), "GetNameOwner", &SERVICE)
            .await
            .map_err(explain)?
            .body()
            .deserialize()?;
        let objects: HashMap<OwnedObjectPath, Interfaces> =
            self.request("/", OBJECT_MANAGER, "GetManagedObjects", &()).await?.body().deserialize()?;
        *self.owner.borrow_mut() = Some(owner);
        *self.objects.borrow_mut() = objects.into_iter().map(|(path, i)| (path.to_string(), i)).collect();
        Ok(())
    }

    /// Le service s'est arrêté.
    pub fn clear(&self) {
        self.owner.borrow_mut().take();
        self.objects.borrow_mut().clear();
    }

    pub fn is_running(&self) -> bool {
        self.owner.borrow().is_some()
    }

    /// Signaux du service, et ses arrivées et départs du bus, dans l'ordre où le bus les a remis :
    /// une propriété appliquée avant l'arrivée de son objet serait perdue.
    pub async fn signals(&self) -> zbus::Result<impl Stream<Item = zbus::Result<Message>> + Unpin + use<>> {
        let rule = || MatchRule::builder().msg_type(Type::Signal);
        let rules = [
            rule().interface(OBJECT_MANAGER).build()?,
            rule().interface(PROPERTIES).path_namespace(ROOT).build()?,
            rule().sender(BUS).interface(BUS).member("NameOwnerChanged").arg(0, SERVICE).build()?,
        ];
        let [objects, properties, owner] = rules;
        let stream = |rule| MessageStream::for_match_rule(rule, &self.conn, Some(256.try_into().expect("non nul")));
        let streams = [stream(objects).await?, stream(properties).await?, stream(owner).await?];
        Ok(JoinMultiple(streams.map(OrderedStreamExt::peekable)).into_stream())
    }

    /// Applique un signal à la copie locale. Rend le chemin de l'objet modifié.
    pub fn apply(&self, message: &Message) -> Option<String> {
        let header = message.header();
        let sender = header.sender()?.as_str();
        if self.owner.borrow().as_deref() != Some(sender) {
            return None;
        }
        let body = message.body();
        let mut objects = self.objects.borrow_mut();
        match header.member()?.as_str() {
            "InterfacesAdded" => {
                let (path, interfaces): (OwnedObjectPath, Interfaces) = body.deserialize().ok()?;
                objects.entry(path.to_string()).or_default().extend(interfaces);
                Some(path.to_string())
            }
            "InterfacesRemoved" => {
                let (path, interfaces): (OwnedObjectPath, Vec<String>) = body.deserialize().ok()?;
                let object = objects.get_mut(path.as_str())?;
                object.retain(|name, _| !interfaces.contains(name));
                if object.is_empty() {
                    objects.remove(path.as_str());
                }
                Some(path.to_string())
            }
            "PropertiesChanged" => {
                let (interface, changed, gone): (String, Properties, Vec<String>) = body.deserialize().ok()?;
                let path = header.path()?.to_string();
                let properties = objects.get_mut(&path)?.get_mut(&interface)?;
                properties.extend(changed);
                properties.retain(|name, _| !gone.contains(name));
                Some(path)
            }
            _ => None,
        }
    }

    pub fn properties(&self, path: &str, interface: &str) -> Option<Properties> {
        self.objects.borrow().get(path)?.get(interface).cloned()
    }

    /// Objets qui portent une interface, par chemin croissant.
    pub fn with(&self, interface: &str) -> Vec<(String, Properties)> {
        let objects = self.objects.borrow();
        objects.iter().filter_map(|(path, i)| Some((path.clone(), i.get(interface)?.clone()))).collect()
    }

    /// Adaptateur à utiliser : le premier allumé, sinon le premier.
    pub fn adapter(&self) -> Option<(String, Properties)> {
        let mut adapters = self.with(ADAPTER);
        let position = adapters.iter().position(|(_, p)| get(p, "Powered")).unwrap_or(0);
        (position < adapters.len()).then(|| adapters.swap_remove(position))
    }

    pub fn adapter_path(&self) -> anyhow::Result<String> {
        if !self.is_running() {
            bail!(STOPPED);
        }
        self.adapter().map(|(path, _)| path).context("aucun adaptateur Bluetooth")
    }

    async fn request<B>(&self, path: &str, interface: &str, member: &str, body: &B) -> anyhow::Result<Message>
    where
        B: Serialize + DynamicType,
    {
        self.conn.call_method(Some(SERVICE), path, Some(interface), member, body).await.map_err(explain)
    }

    pub async fn call<B>(&self, path: &str, interface: &str, member: &str, body: &B) -> anyhow::Result<()>
    where
        B: Serialize + DynamicType,
    {
        self.request(path, interface, member, body).await.map(drop)
    }

    pub async fn device(&self, path: &str, member: &str) -> anyhow::Result<()> {
        self.call(path, DEVICE, member, &()).await
    }

    pub async fn set(
        &self,
        path: &str,
        interface: &str,
        name: &str,
        value: impl Into<Value<'_>>,
    ) -> anyhow::Result<()> {
        self.call(path, PROPERTIES, "Set", &(interface, name, value.into())).await
    }

    /// Oublie un appareil : ses clés, son nom, ses réglages.
    pub async fn forget(&self, device: &str) -> anyhow::Result<()> {
        let Some((adapter, _)) = device.rsplit_once('/') else { bail!("appareil inconnu") };
        self.call(adapter, ADAPTER, "RemoveDevice", &object(device)?).await
    }

    pub async fn set_powered(&self, on: bool) -> anyhow::Result<()> {
        self.set(&self.adapter_path()?, ADAPTER, "Powered", on).await
    }

    pub async fn set_discoverable(&self, on: bool) -> anyhow::Result<()> {
        self.set(&self.adapter_path()?, ADAPTER, "Discoverable", on).await
    }

    pub async fn scan(&self, on: bool) -> anyhow::Result<()> {
        let member = if on { "StartDiscovery" } else { "StopDiscovery" };
        self.call(&self.adapter_path()?, ADAPTER, member, &()).await
    }

    /// Réinitialise le contrôleur, comme si on débranchait puis rebranchait la puce.
    pub async fn reset(&self) -> anyhow::Result<()> {
        if self.properties(ROOT, EXTENSION).is_none() {
            bail!("cette action demande hdg-bluetoothd, or c'est un autre service qui tourne");
        }
        self.call(ROOT, EXTENSION, "Reset", &()).await
    }
}

pub fn object(path: &str) -> anyhow::Result<OwnedObjectPath> {
    OwnedObjectPath::try_from(path.to_owned()).with_context(|| format!("chemin invalide : {path}"))
}

pub use zbus::Variant as Value;
