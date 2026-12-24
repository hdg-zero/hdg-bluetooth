//! Niveaux de batterie, lus par le démon ou fournis par d'autres programmes comme PipeWire.

use crate::{
    bus::{Bus, CALL_TIMEOUT, Call, Error, Properties, Result, Target, value},
    daemon::{self, Daemon},
};
use futures_util::StreamExt;
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use tokio::task::AbortHandle;
use zbus::{Message, OwnedObjectPath, OwnedVariant};

pub const MANAGER: &str = "org.bluez.BatteryProviderManager1";
const PROVIDER: &str = "org.bluez.BatteryProvider1";
const BATTERY: &str = "org.bluez.Battery1";
const OBJECT_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";

type Interfaces = HashMap<String, HashMap<String, OwnedVariant>>;

pub fn publish(daemon: &Daemon, device: &str, percentage: u8, source: &str) {
    let percentage = percentage.min(100);
    if daemon.bus.has(device, BATTERY) {
        daemon.bus.set(device, BATTERY, "Percentage", percentage);
    } else {
        let properties = Properties::from([("Percentage", value(percentage)), ("Source", value(source))]);
        daemon.bus.add(device, BATTERY, properties);
    }
}

pub fn withdraw(bus: &Bus, device: &str) {
    bus.remove_interface(device, BATTERY);
}

struct Provider {
    target: Target,
    /// Batteries fournies : objet du fournisseur et appareil concerné.
    batteries: HashMap<OwnedObjectPath, String>,
    listener: AbortHandle,
}

/// Fournisseurs enregistrés.
#[derive(Default)]
pub struct Providers(RefCell<Vec<Provider>>);

impl Providers {
    pub async fn handle(&self, daemon: &Rc<Daemon>, call: &Call) -> Result<Message> {
        let path: OwnedObjectPath = call.args()?;
        let target = Target { owner: call.sender.clone(), path };
        match call.member.as_str() {
            "RegisterBatteryProvider" => self.register(daemon, target).await?,
            "UnregisterBatteryProvider" => self.remove(daemon, |t| *t == target)?,
            _ => return Err(daemon::unknown(call)),
        }
        call.reply(&())
    }

    async fn register(&self, daemon: &Rc<Daemon>, target: Target) -> Result<()> {
        if self.0.borrow().iter().any(|p| p.target == target) {
            return Err(Error::already_exists("fournisseur déjà enregistré"));
        }
        let failed = |error: zbus::Error| Error::failed(error.to_string());
        // S'abonner avant de lire : aucun changement ne peut se glisser entre les deux.
        let mut signals = daemon.bus.subscribe(&target.owner, &target.path).await.map_err(failed)?;
        let (me, owner) = (daemon.clone(), target.clone());
        let listener = tokio::task::spawn_local(async move {
            while let Some(Ok(message)) = signals.next().await {
                me.batteries.on_signal(&me, &owner, &message);
            }
        });
        let entry = Provider { target: target.clone(), batteries: HashMap::new(), listener: listener.abort_handle() };
        self.0.borrow_mut().push(entry);
        daemon.bus.watch(&target.owner).await;

        let reply = daemon.bus.call(CALL_TIMEOUT, &target, OBJECT_MANAGER, "GetManagedObjects", &()).await;
        let objects = reply.and_then(|m| m.body().deserialize::<HashMap<OwnedObjectPath, Interfaces>>());
        match objects {
            Ok(objects) => {
                for (path, interfaces) in objects {
                    self.added(daemon, &target, path, &interfaces);
                }
            }
            // PipeWire n'expose pas de liste : il annonce ses batteries par signaux.
            Err(error) => tracing::debug!(client = target.owner, %error, "fournisseur de batterie sans liste"),
        }
        Ok(())
    }

    fn on_signal(&self, daemon: &Daemon, owner: &Target, message: &Message) {
        let header = message.header();
        let body = message.body();
        match header.member().map(|m| m.as_str()) {
            Some("InterfacesAdded") => {
                if let Ok((path, interfaces)) = body.deserialize::<(OwnedObjectPath, Interfaces)>() {
                    self.added(daemon, owner, path, &interfaces);
                }
            }
            Some("InterfacesRemoved") => {
                if let Ok((path, _)) = body.deserialize::<(OwnedObjectPath, Vec<String>)>() {
                    self.removed(daemon, owner, &path);
                }
            }
            Some("PropertiesChanged") => {
                let changed = body.deserialize::<(String, HashMap<String, OwnedVariant>, Vec<String>)>();
                let Some(path) = header.path() else { return };
                if let Ok((interface, mut properties, _)) = changed
                    && interface == PROVIDER
                    && let Some(level) = properties.remove("Percentage").and_then(|v| u8::try_from(v).ok())
                    && let Some(device) = self.device_of(owner, path.as_str())
                {
                    publish(daemon, &device, level, "");
                }
            }
            _ => {}
        }
    }

    fn device_of(&self, owner: &Target, path: &str) -> Option<String> {
        let providers = self.0.borrow();
        let provider = providers.iter().find(|p| p.target == *owner)?;
        provider.batteries.iter().find(|(p, _)| p.as_str() == path).map(|(_, device)| device.clone())
    }

    fn added(&self, daemon: &Daemon, owner: &Target, path: OwnedObjectPath, interfaces: &Interfaces) {
        let Some(properties) = interfaces.get(PROVIDER) else { return };
        let get = |name: &str| properties.get(name).cloned();
        let device = get("Device").and_then(|v| OwnedObjectPath::try_from(v).ok());
        let Some(device) = device.and_then(|p| daemon.device_at(p.as_str())) else { return };
        let level = get("Percentage").and_then(|v| u8::try_from(v).ok()).unwrap_or(0);
        let source = get("Source").and_then(|v| String::try_from(v).ok()).unwrap_or_default();
        if let Some(provider) = self.0.borrow_mut().iter_mut().find(|p| p.target == *owner) {
            provider.batteries.insert(path, device.path.clone());
        }
        publish(daemon, &device.path, level, &source);
    }

    fn removed(&self, daemon: &Daemon, owner: &Target, path: &OwnedObjectPath) {
        let device = self
            .0
            .borrow_mut()
            .iter_mut()
            .find(|p| p.target == *owner)
            .and_then(|provider| provider.batteries.remove(path));
        if let Some(device) = device {
            withdraw(&daemon.bus, &device);
        }
    }

    fn remove(&self, daemon: &Daemon, matches: impl Fn(&Target) -> bool) -> Result<()> {
        let mut providers = self.0.borrow_mut();
        let removed: Vec<Provider> = providers.extract_if(.., |p| matches(&p.target)).collect();
        drop(providers);
        if removed.is_empty() {
            return Err(Error::does_not_exist("fournisseur inconnu"));
        }
        for provider in removed {
            provider.listener.abort();
            provider.batteries.values().for_each(|device| withdraw(&daemon.bus, device));
        }
        Ok(())
    }

    pub fn client_left(&self, daemon: &Daemon, client: &str) {
        let _ = self.remove(daemon, |target| target.owner == client);
    }
}
