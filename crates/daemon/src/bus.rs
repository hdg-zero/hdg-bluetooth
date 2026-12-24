//! Service D-Bus : arbre d'objets, propriétés et signaux.
//!
//! L'API `org.bluez` a des objets éphémères et des propriétés facultatives, qui apparaissent et disparaissent.
//! Un arbre générique suit ce modèle plus simplement que des interfaces figées à la compilation. Réponses et
//! signaux passent par une seule file : un client voit toujours les changements dans l'ordre où ils arrivent.

use futures_util::StreamExt;
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet},
    time::Duration,
};
use tokio::sync::mpsc;
use zbus::{
    Connection, DynamicType, MatchRule, Message, MessageStream, ObjectPath, OwnedObjectPath, OwnedVariant, Variant,
    fdo::RequestNameFlags,
    message::{Header, Type},
};

pub const NAME: &str = "org.bluez";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const OBJECT_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";
/// Délai de réponse des services appelés par le démon (PipeWire, agent).
pub const CALL_TIMEOUT: Duration = Duration::from_secs(10);

/// Erreur rendue à un client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub name: &'static str,
    pub message: String,
}

macro_rules! errors {
    ($($function:ident => $name:literal;)*) => {
        impl Error {
            $(pub fn $function(message: impl Into<String>) -> Self {
                Self { name: $name, message: message.into() }
            })*
        }
    };
}

errors! {
    failed => "org.bluez.Error.Failed";
    not_ready => "org.bluez.Error.NotReady";
    in_progress => "org.bluez.Error.InProgress";
    already_exists => "org.bluez.Error.AlreadyExists";
    does_not_exist => "org.bluez.Error.DoesNotExist";
    not_supported => "org.bluez.Error.NotSupported";
    not_available => "org.bluez.Error.NotAvailable";
    not_authorized => "org.bluez.Error.NotAuthorized";
    not_connected => "org.bluez.Error.NotConnected";
    invalid_arguments => "org.bluez.Error.InvalidArguments";
    authentication_failed => "org.bluez.Error.AuthenticationFailed";
    authentication_canceled => "org.bluez.Error.AuthenticationCanceled";
    authentication_rejected => "org.bluez.Error.AuthenticationRejected";
    authentication_timeout => "org.bluez.Error.AuthenticationTimeout";
    connection_failed => "org.bluez.Error.ConnectionAttemptFailed";
    unknown_method => "org.freedesktop.DBus.Error.UnknownMethod";
    unknown_object => "org.freedesktop.DBus.Error.UnknownObject";
    unknown_property => "org.freedesktop.DBus.Error.UnknownProperty";
    read_only => "org.freedesktop.DBus.Error.PropertyReadOnly";
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for Error {}

impl From<zbus::Error> for Error {
    fn from(error: zbus::Error) -> Self {
        Self::invalid_arguments(error.to_string())
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
pub type Properties = BTreeMap<&'static str, OwnedVariant>;
type Interfaces = BTreeMap<&'static str, Properties>;

/// Valeur D-Bus d'une propriété.
pub fn value<'a>(v: impl Into<Variant<'a>>) -> OwnedVariant {
    v.into().try_into_owned().expect("les propriétés ne contiennent pas de descripteur de fichier")
}

/// Chemin d'objet construit par le démon, valide par construction.
#[must_use]
pub fn path(text: &str) -> OwnedObjectPath {
    OwnedObjectPath::try_from(text).expect("chemin d'objet valide")
}

/// Appel de méthode reçu.
#[derive(Debug, Clone)]
pub struct Call {
    message: Message,
    pub path: String,
    pub interface: String,
    pub member: String,
    /// Nom unique du client.
    pub sender: String,
}

impl Call {
    fn new(message: Message) -> Option<Self> {
        let header = message.header();
        let call = Self {
            path: header.path()?.to_string(),
            interface: header.interface().map(ToString::to_string).unwrap_or_default(),
            member: header.member()?.to_string(),
            sender: header.sender()?.to_string(),
            message: message.clone(),
        };
        Some(call)
    }

    /// Arguments de l'appel.
    pub fn args<T>(&self) -> Result<T>
    where
        T: for<'d> serde::Deserialize<'d> + zbus::Type,
    {
        Ok(self.message.body().deserialize::<T>()?)
    }

    pub fn reply<B: serde::Serialize + DynamicType>(&self, body: &B) -> Result<Message> {
        Ok(Message::method_return(&self.header()).build(body)?)
    }

    fn header(&self) -> Header<'_> {
        self.message.header()
    }
}

pub struct Bus {
    conn: Connection,
    out: mpsc::UnboundedSender<Message>,
    objects: RefCell<BTreeMap<String, Interfaces>>,
    watched: RefCell<HashSet<String>>,
    gone: mpsc::UnboundedSender<String>,
}

/// Événements du bus destinés au démon.
pub struct Incoming {
    pub calls: MessageStream,
    /// Noms uniques des clients surveillés qui ont quitté le bus.
    pub gone: mpsc::UnboundedReceiver<String>,
    outgoing: mpsc::UnboundedReceiver<Message>,
}

impl Bus {
    pub async fn connect() -> anyhow::Result<(Self, Incoming)> {
        let conn = zbus::connection::Builder::system().build().await?;
        let rule = MatchRule::builder().msg_type(Type::MethodCall).build()?;
        let calls = MessageStream::for_match_rule(rule, &conn, Some(256.try_into()?)).await?;
        let (out, outgoing) = mpsc::unbounded_channel();
        let (gone_tx, gone) = mpsc::unbounded_channel();
        let bus = Self { conn, out, objects: RefCell::default(), watched: RefCell::default(), gone: gone_tx };
        Ok((bus, Incoming { calls, gone, outgoing }))
    }

    /// Prend le nom `org.bluez`, une fois l'arbre rempli.
    pub async fn acquire_name(&self) -> anyhow::Result<()> {
        // Sans autoriser le remplacement : un second démon ne doit jamais prendre la place du premier.
        self.conn.request_name_with_flags(NAME, RequestNameFlags::DO_NOT_QUEUE).await.map(drop).map_err(|error| {
            anyhow::anyhow!("le nom {NAME} est indisponible ({error}) : bluetooth.service tourne-t-il encore ?")
        })
    }

    /// Écrit les messages sortants, dans l'ordre.
    pub async fn run_outgoing(&self, incoming: &mut mpsc::UnboundedReceiver<Message>) {
        while let Some(message) = incoming.recv().await {
            if let Err(error) = self.conn.send(&message).await {
                tracing::warn!(%error, "envoi D-Bus impossible");
            }
        }
    }

    fn emit<B: serde::Serialize + DynamicType>(&self, path: &str, interface: &str, member: &str, body: &B) {
        match Message::signal(path, interface, member).build(body) {
            Ok(message) => drop(self.out.send(message)),
            Err(error) => tracing::error!(%error, path, member, "signal impossible à construire"),
        }
    }

    pub fn respond(&self, call: &Call, result: Result<Message>) {
        let message = match result {
            Ok(message) => message,
            Err(error) => {
                tracing::debug!(path = call.path, member = call.member, %error, "appel refusé");
                let header = call.header();
                match Message::error(&header, error.name).build(&error.message) {
                    Ok(message) => message,
                    Err(error) => return tracing::error!(%error, "réponse impossible à construire"),
                }
            }
        };
        let _ = self.out.send(message);
    }

    /// Ajoute ou remplace une interface d'un objet.
    pub fn add(&self, path: &str, interface: &'static str, properties: Properties) {
        let body = (self::path(path), BTreeMap::from([(interface, properties.clone())]));
        self.objects.borrow_mut().entry(path.to_owned()).or_default().insert(interface, properties);
        self.emit("/", OBJECT_MANAGER, "InterfacesAdded", &body);
    }

    pub fn remove_interface(&self, path: &str, interface: &'static str) {
        let mut objects = self.objects.borrow_mut();
        let Some(interfaces) = objects.get_mut(path) else { return };
        if interfaces.remove(interface).is_none() {
            return;
        }
        if interfaces.is_empty() {
            objects.remove(path);
        }
        drop(objects);
        self.emit("/", OBJECT_MANAGER, "InterfacesRemoved", &(self::path(path), vec![interface]));
    }

    /// Retire un objet et tout ce qui se trouve dessous.
    pub fn remove(&self, path: &str) {
        let prefix = format!("{path}/");
        let mut objects = self.objects.borrow_mut();
        let doomed: Vec<String> = objects.keys().filter(|p| *p == path || p.starts_with(&prefix)).cloned().collect();
        // Les enfants d'abord, comme le fait bluetoothd.
        let removed: Vec<_> = doomed.into_iter().rev().filter_map(|p| objects.remove(&p).map(|i| (p, i))).collect();
        drop(objects);
        for (path, interfaces) in removed {
            let names: Vec<&str> = interfaces.into_keys().collect();
            self.emit("/", OBJECT_MANAGER, "InterfacesRemoved", &(self::path(&path), names));
        }
    }

    pub fn has(&self, path: &str, interface: &str) -> bool {
        self.objects.borrow().get(path).is_some_and(|i| i.contains_key(interface))
    }

    /// Modifie des propriétés ; `None` retire la propriété. Seuls les vrais changements sont signalés.
    pub fn update(
        &self,
        path: &str,
        interface: &'static str,
        changes: impl IntoIterator<Item = (&'static str, Option<OwnedVariant>)>,
    ) {
        let mut objects = self.objects.borrow_mut();
        let Some(properties) = objects.get_mut(path).and_then(|i| i.get_mut(interface)) else { return };
        let (mut changed, mut invalidated) = (BTreeMap::new(), Vec::new());
        for (name, new) in changes {
            match new {
                Some(new) if properties.get(name) != Some(&new) => {
                    properties.insert(name, new.clone());
                    changed.insert(name, new);
                }
                None if properties.remove(name).is_some() => invalidated.push(name),
                _ => {}
            }
        }
        drop(objects);
        if !changed.is_empty() || !invalidated.is_empty() {
            self.emit(path, PROPERTIES, "PropertiesChanged", &(interface, changed, invalidated));
        }
    }

    pub fn set<'a>(&self, path: &str, interface: &'static str, name: &'static str, v: impl Into<Variant<'a>>) {
        self.update(path, interface, [(name, Some(value(v)))]);
    }

    /// Modifie une propriété d'après sa valeur actuelle ; `change` rend `None` pour la laisser telle quelle.
    pub fn update_if<'a, T, V>(
        &self,
        path: &str,
        interface: &'static str,
        name: &'static str,
        change: impl FnOnce(Option<T>) -> Option<V>,
    ) where
        T: TryFrom<OwnedVariant>,
        V: Into<Variant<'a>>,
    {
        let current = self.property(path, interface, name).and_then(|v| T::try_from(v).ok());
        if let Some(new) = change(current) {
            self.set(path, interface, name, new);
        }
    }

    pub fn property(&self, path: &str, interface: &str, name: &str) -> Option<OwnedVariant> {
        self.objects.borrow().get(path)?.get(interface)?.get(name).cloned()
    }

    /// Traite les interfaces standard. Rend `None` si l'appel concerne le démon.
    pub fn standard_call(&self, call: &Call) -> Option<Result<Message>> {
        match (call.interface.as_str(), call.member.as_str()) {
            (PROPERTIES, "Get") => Some(self.get(call)),
            (PROPERTIES, "GetAll") => Some(self.get_all(call)),
            (OBJECT_MANAGER, "GetManagedObjects") if call.path == "/" => Some(self.managed_objects(call)),
            ("org.freedesktop.DBus.Introspectable", "Introspect") => Some(self.introspect(call)),
            ("org.freedesktop.DBus.Peer", "Ping") => Some(call.reply(&())),
            _ => None,
        }
    }

    fn get(&self, call: &Call) -> Result<Message> {
        let (interface, name): (String, String) = call.args()?;
        let objects = self.objects.borrow();
        let properties = objects.get(&call.path).and_then(|i| i.get(interface.as_str()));
        let value = properties
            .ok_or_else(|| Error::unknown_object("objet ou interface inconnu"))?
            .get(name.as_str())
            .ok_or_else(|| Error::unknown_property(format!("propriété {name} absente")))?;
        call.reply(value)
    }

    fn get_all(&self, call: &Call) -> Result<Message> {
        let interface: String = call.args()?;
        let objects = self.objects.borrow();
        let properties = objects.get(&call.path).and_then(|i| i.get(interface.as_str()));
        call.reply(properties.ok_or_else(|| Error::unknown_object("objet ou interface inconnu"))?)
    }

    fn managed_objects(&self, call: &Call) -> Result<Message> {
        let objects = self.objects.borrow();
        let body: BTreeMap<ObjectPath<'_>, &Interfaces> = objects
            .iter()
            .map(|(p, i)| (ObjectPath::try_from(p.as_str()).expect("chemin d'objet valide"), i))
            .collect();
        call.reply(&body)
    }

    fn introspect(&self, call: &Call) -> Result<Message> {
        let objects = self.objects.borrow();
        let prefix = if call.path == "/" { "/".to_owned() } else { format!("{}/", call.path) };
        let children: std::collections::BTreeSet<&str> = objects
            .keys()
            .filter_map(|p| p.strip_prefix(&prefix)?.split('/').next())
            .filter(|c| !c.is_empty())
            .collect();
        let interfaces = objects.get(&call.path);
        if interfaces.is_none() && children.is_empty() && call.path != "/" {
            return Err(Error::unknown_object("objet inconnu"));
        }
        call.reply(&crate::introspect::document(&call.path, interfaces, &children))
    }

    /// Appelle une méthode d'un client.
    pub async fn call<B: serde::Serialize + DynamicType>(
        &self,
        limit: Duration,
        target: &Target,
        interface: &str,
        method: &str,
        body: &B,
    ) -> Result<Message, zbus::Error> {
        let call = self.conn.call_method(Some(target.owner.as_str()), &*target.path, Some(interface), method, body);
        tokio::time::timeout(limit, call)
            .await
            .unwrap_or_else(|_| Err(zbus::Error::Failure(format!("{method} : pas de réponse"))))
    }

    /// Prévient le démon quand ce client quittera le bus.
    pub async fn watch(&self, client: &str) {
        if !self.watched.borrow_mut().insert(client.to_owned()) {
            return;
        }
        let (conn, client, gone) = (self.conn.clone(), client.to_owned(), self.gone.clone());
        let stream = async {
            let rule = MatchRule::builder()
                .msg_type(Type::Signal)
                .sender("org.freedesktop.DBus")
                .interface("org.freedesktop.DBus")
                .member("NameOwnerChanged")
                .arg(0, client.as_str())
                .build()?;
            let stream = MessageStream::for_match_rule(rule, &conn, Some(2.try_into().expect("non nul"))).await?;
            // Le client a pu partir avant que la surveillance soit en place.
            let present: bool = conn
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "NameHasOwner",
                    &client,
                )
                .await?
                .body()
                .deserialize()?;
            zbus::Result::Ok(present.then_some(stream))
        }
        .await;
        tokio::task::spawn_local(async move {
            match stream {
                Ok(Some(mut stream)) => drop(stream.next().await),
                Ok(None) => {}
                Err(error) => tracing::warn!(%error, client, "surveillance du client impossible"),
            }
            let _ = gone.send(client);
        });
    }

    pub fn forget_client(&self, client: &str) {
        self.watched.borrow_mut().remove(client);
    }

    /// S'abonne aux signaux d'un objet et de ses enfants.
    pub async fn subscribe(&self, owner: &str, namespace: &str) -> zbus::Result<MessageStream> {
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender(owner.to_owned())
            .path_namespace(namespace.to_owned())
            .build()?;
        MessageStream::for_match_rule(rule, &self.conn, None).await
    }
}

impl Incoming {
    pub fn split(self) -> (MessageStream, mpsc::UnboundedReceiver<String>, mpsc::UnboundedReceiver<Message>) {
        (self.calls, self.gone, self.outgoing)
    }
}

/// Prochain appel de méthode, ou `None` si le bus a disparu.
pub async fn next_call(calls: &mut MessageStream) -> Option<Call> {
    loop {
        match calls.next().await? {
            Ok(message) => {
                if let Some(call) = Call::new(message) {
                    return Some(call);
                }
            }
            Err(error) => {
                tracing::error!(%error, "bus D-Bus perdu");
                return None;
            }
        }
    }
}

/// Objet d'un autre client.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Target {
    pub owner: String,
    pub path: OwnedObjectPath,
}

/// Dictionnaire d'options reçu d'un client.
#[derive(Debug, Default)]
pub struct Options(pub HashMap<String, OwnedVariant>);

impl Options {
    pub fn get<T>(&self, name: &str) -> Option<T>
    where
        T: TryFrom<OwnedVariant>,
    {
        T::try_from(self.0.get(name)?.clone()).ok()
    }

    pub fn bytes(&self, name: &str) -> Option<Vec<u8>> {
        self.get(name)
    }
}
