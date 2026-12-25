//! Agents d'appairage : les programmes qui posent les questions à l'utilisateur.

use crate::bus::{self, Call, Error, Result, Target};
use hdg_bluetooth_proto::Uuid;
use std::{cell::RefCell, rc::Rc, time::Duration};
use zbus::{DynamicType, OwnedObjectPath};

const INTERFACE: &str = "org.bluez.Agent1";
/// Temps laissé à l'utilisateur. Le noyau abandonne l'appairage après une minute.
const USER_TIMEOUT: Duration = Duration::from_secs(60);
const CANCEL_TIMEOUT: Duration = Duration::from_secs(5);

/// Capacités d'interaction, avec les valeurs du noyau.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Capability {
    DisplayOnly = 0,
    DisplayYesNo = 1,
    KeyboardOnly = 2,
    NoInputNoOutput = 3,
    KeyboardDisplay = 4,
}

impl Capability {
    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "" | "KeyboardDisplay" => Self::KeyboardDisplay,
            "DisplayOnly" => Self::DisplayOnly,
            "DisplayYesNo" => Self::DisplayYesNo,
            "KeyboardOnly" => Self::KeyboardOnly,
            "NoInputNoOutput" => Self::NoInputNoOutput,
            _ => return None,
        })
    }
}

#[derive(Debug)]
pub struct Agent {
    target: Target,
    pub capability: Capability,
}

/// Question sans réponse exploitable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Rejected,
    Canceled,
}

impl Agent {
    async fn call<B, R>(&self, bus: &bus::Bus, method: &str, body: &B) -> Result<R, Refusal>
    where
        B: serde::Serialize + DynamicType,
        R: for<'d> serde::Deserialize<'d> + zbus::Type,
    {
        let error = match bus.call(USER_TIMEOUT, &self.target, INTERFACE, method, body).await {
            Ok(reply) => return reply.body().deserialize().map_err(|_| Refusal::Rejected),
            Err(error) => error,
        };
        tracing::info!(%error, method, "l'agent n'a pas accepté");
        match error {
            zbus::Error::MethodError(name, ..) if name.ends_with(".Canceled") => Err(Refusal::Canceled),
            zbus::Error::MethodError(..) => Err(Refusal::Rejected),
            _ => {
                // Sans réponse à temps, la question est sans doute encore affichée.
                let _ = bus.call(CANCEL_TIMEOUT, &self.target, INTERFACE, "Cancel", &()).await;
                Err(Refusal::Rejected)
            }
        }
    }

    pub async fn request_pin(&self, bus: &bus::Bus, device: &str) -> Result<String, Refusal> {
        let pin: String = self.call(bus, "RequestPinCode", &bus::path(device)).await?;
        if (1..=16).contains(&pin.len()) { Ok(pin) } else { Err(Refusal::Rejected) }
    }

    pub async fn display_pin(&self, bus: &bus::Bus, device: &str, pin: &str) -> Result<(), Refusal> {
        self.call(bus, "DisplayPinCode", &(bus::path(device), pin)).await
    }

    pub async fn request_passkey(&self, bus: &bus::Bus, device: &str) -> Result<u32, Refusal> {
        self.call(bus, "RequestPasskey", &bus::path(device)).await
    }

    pub async fn display_passkey(
        &self,
        bus: &bus::Bus,
        device: &str,
        passkey: u32,
        entered: u8,
    ) -> Result<(), Refusal> {
        self.call(bus, "DisplayPasskey", &(bus::path(device), passkey, u16::from(entered))).await
    }

    pub async fn confirm(&self, bus: &bus::Bus, device: &str, passkey: u32) -> Result<(), Refusal> {
        self.call(bus, "RequestConfirmation", &(bus::path(device), passkey)).await
    }

    pub async fn authorize_pairing(&self, bus: &bus::Bus, device: &str) -> Result<(), Refusal> {
        self.call(bus, "RequestAuthorization", &bus::path(device)).await
    }

    pub async fn authorize_service(&self, bus: &bus::Bus, device: &str, uuid: Uuid) -> Result<(), Refusal> {
        self.call(bus, "AuthorizeService", &(bus::path(device), uuid.to_string())).await
    }

    /// La question posée n'a plus lieu d'être.
    pub async fn cancel(&self, bus: &bus::Bus) {
        let _ = bus.call(CANCEL_TIMEOUT, &self.target, INTERFACE, "Cancel", &()).await;
    }
}

/// Agents enregistrés. Le dernier de la liste est l'agent par défaut.
#[derive(Default)]
pub struct Agents(RefCell<Vec<Rc<Agent>>>);

impl Agents {
    pub fn default_agent(&self) -> Option<Rc<Agent>> {
        self.0.borrow().last().cloned()
    }

    /// Agent du client qui demande une action, ou à défaut l'agent par défaut.
    pub fn for_client(&self, client: &str) -> Option<Rc<Agent>> {
        let own = self.0.borrow().iter().find(|a| a.target.owner == client).cloned();
        own.or_else(|| self.default_agent())
    }

    /// Capacités annoncées aux appareils qui prennent l'initiative de l'appairage.
    pub fn capability(&self) -> Capability {
        self.default_agent().map_or(Capability::NoInputNoOutput, |a| a.capability)
    }

    pub fn register(&self, call: &Call) -> Result<()> {
        let (path, capability): (OwnedObjectPath, String) = call.args()?;
        let capability = Capability::parse(&capability).ok_or_else(|| Error::invalid_arguments("capacité inconnue"))?;
        let mut agents = self.0.borrow_mut();
        if agents.iter().any(|a| a.target.owner == call.sender) {
            return Err(Error::already_exists("ce client a déjà un agent"));
        }
        // Un nouvel agent n'écarte pas l'agent par défaut : il doit le demander.
        agents.insert(0, Rc::new(Agent { target: Target { owner: call.sender.clone(), path }, capability }));
        Ok(())
    }

    fn position(&self, call: &Call) -> Result<usize> {
        let path: OwnedObjectPath = call.args()?;
        let target = Target { owner: call.sender.clone(), path };
        let position = self.0.borrow().iter().position(|a| a.target == target);
        position.ok_or_else(|| Error::does_not_exist("agent inconnu"))
    }

    pub fn unregister(&self, call: &Call) -> Result<()> {
        let position = self.position(call)?;
        self.0.borrow_mut().remove(position);
        Ok(())
    }

    pub fn make_default(&self, call: &Call) -> Result<()> {
        let position = self.position(call)?;
        let mut agents = self.0.borrow_mut();
        let agent = agents.remove(position);
        agents.push(agent);
        Ok(())
    }

    pub fn client_left(&self, client: &str) {
        self.0.borrow_mut().retain(|a| a.target.owner != client);
    }
}
