//! Appairage : questions posées à l'utilisateur et clés échangées.

use crate::{
    adapter::Adapter,
    agent::{Agent, Capability, Refusal},
    bus::{Error, Result},
    device::{Bearer, Device},
    mgmt,
};
use hdg_bluetooth_proto::{
    AddrType, BdAddr, class,
    mgmt::{Event, Status, op, param},
};
use std::{cell::Cell, rc::Rc, time::Duration};
use tokio::task::AbortHandle;

/// Marge au-delà des délais du noyau, qui conclut toujours de lui-même.
const PAIR_TIMEOUT: Duration = Duration::from_secs(90);
/// Code des anciens appareils sans écran.
const FIXED_PIN: &str = "0000";

/// Appairage en cours.
pub struct Pairing {
    agent: Option<Rc<Agent>>,
    /// L'utilisateur l'a demandé depuis cette machine.
    local: bool,
    /// Question affichée en ce moment.
    question: Option<AbortHandle>,
    fixed_pin_tried: Cell<bool>,
}

enum Question {
    Pin,
    /// Code à taper sur le clavier distant.
    ShowPin(String),
    Confirm(u32),
    Authorize,
    Passkey,
}

impl Adapter {
    /// Événements qui concernent l'appairage d'un appareil.
    pub fn on_pairing_event(self: &Rc<Self>, event: Event) {
        match event {
            Event::PinRequest { peer, secure } => {
                self.device_or_new(peer.0, peer.1).on_pin_request(peer.1.into(), secure);
            }
            Event::ConfirmRequest { peer, hint, passkey } => {
                let device = self.device_or_new(peer.0, peer.1);
                let local = device.pairing.borrow().as_ref().is_some_and(|p| p.local);
                match (hint, local) {
                    // L'utilisateur vient de demander cet appairage : la question serait redondante.
                    (true, true) => device.confirm(peer.1.into(), true),
                    (true, false) => device.ask(peer.1.into(), Question::Authorize),
                    (false, _) => device.ask(peer.1.into(), Question::Confirm(passkey)),
                }
            }
            Event::PasskeyRequest { peer } => {
                self.device_or_new(peer.0, peer.1).ask(peer.1.into(), Question::Passkey);
            }
            Event::PasskeyNotify { peer, passkey, entered } => {
                self.device_or_new(peer.0, peer.1).show_passkey(passkey, entered);
            }
            Event::AuthFailed { peer, status } => {
                tracing::info!(addr = %peer.0, %status, "authentification refusée");
                if let Some(device) = self.device(peer.0) {
                    device.end_question();
                    if device.pairing.borrow().as_ref().is_some_and(|p| !p.local) {
                        device.end_pairing();
                    }
                }
            }
            Event::NewLinkKey { store, key } => {
                let device = self.device_or_new(key.addr, key.addr_type);
                if store {
                    device.record.borrow_mut().set_link_key(&key);
                    device.on_bonded(Bearer::BrEdr);
                }
            }
            Event::NewLongTermKey { store, key } => {
                let device = self.device_or_new(key.addr, key.addr_type);
                if store {
                    device.record.borrow_mut().le_random = Some(key.addr_type == AddrType::LeRandom);
                    device.record.borrow_mut().set_long_term_key(&key);
                    device.on_bonded(Bearer::Le);
                }
            }
            Event::NewIdentityKey { store, rpa, key } => {
                // Sans adresse temporaire, l'appareil s'est présenté directement sous son identité.
                let known = if rpa == BdAddr::ANY { None } else { self.device(rpa) };
                let device = known.or_else(|| self.device(key.addr));
                let device = device.unwrap_or_else(|| self.device_or_new(key.addr, key.addr_type));
                self.rename_device(&device, key.addr);
                device.record.borrow_mut().le_random = Some(key.addr_type == AddrType::LeRandom);
                if store {
                    device.record.borrow_mut().identity_key = Some(crate::store::Hex(key.value.to_vec()));
                }
                device.record_changed();
            }
            Event::NewConnParam { store: true, param } => {
                if let Some(device) = self.device(param.addr) {
                    device.record.borrow_mut().conn_param =
                        Some([param.min_interval, param.max_interval, param.latency, param.timeout]);
                    device.save();
                }
            }
            Event::Unpaired(peer) => {
                if let Some(device) = self.device(peer.0) {
                    device.forget_bond();
                }
            }
            _ => {}
        }
    }
}

impl Device {
    /// Transport à utiliser pour l'appairage : BR/EDR en priorité, car il donne accès à l'audio.
    fn pairing_bearer(&self) -> Bearer {
        if self.is_up(Bearer::Le) && !self.is_up(Bearer::BrEdr) || !self.record.borrow().bredr {
            Bearer::Le
        } else {
            Bearer::BrEdr
        }
    }

    pub async fn pair(self: &Rc<Self>, client: &str) -> Result<()> {
        if !self.adapter.powered() {
            return Err(Error::not_ready("adaptateur éteint"));
        }
        if self.bonded() {
            return Err(Error::already_exists("appareil déjà appairé"));
        }
        if self.pairing.borrow().is_some() {
            return Err(Error::in_progress("appairage déjà en cours"));
        }
        let agent = self.adapter.daemon.agents.for_client(client);
        let capability = agent.as_ref().map_or(Capability::NoInputNoOutput, |a| a.capability);
        *self.pairing.borrow_mut() =
            Some(Pairing { agent, local: true, question: None, fixed_pin_tried: Cell::default() });
        self.set_kept(true);

        let pause = self.adapter.pause_discovery().await;
        let bearer = self.pairing_bearer();
        tracing::info!(addr = %self.addr(), ?bearer, "appairage");
        let params = param::address_with(self.peer(bearer), &[capability as u8]);
        let mgmt = &self.adapter.daemon.mgmt;
        let result = mgmt.call_within(PAIR_TIMEOUT, self.adapter.index, op::PAIR_DEVICE, &params).await;
        if matches!(result, Err(mgmt::Error::Timeout)) {
            let _ = self.cancel_pairing().await;
        }
        self.end_pairing();
        let bonded = self.bonded();
        self.set_kept(bonded);
        match result {
            Ok(_) if bonded => {}
            Ok(_) => return Err(Error::authentication_failed("l'appareil n'a pas donné de clé durable")),
            Err(error) => return Err(pairing_error(&error)),
        }
        // Un appareil choisi par l'utilisateur est de confiance, et il s'attend à pouvoir s'en servir.
        self.record.borrow_mut().trusted = true;
        self.record_changed();
        let me = self.clone();
        self.tasks.spawn(async move {
            drop(pause);
            if let Err(error) = me.connect().await {
                tracing::info!(addr = %me.addr(), %error, "connexion après appairage");
            }
        });
        Ok(())
    }

    pub async fn cancel_pairing(&self) -> Result<()> {
        if self.pairing.borrow().is_none() {
            return Err(Error::does_not_exist("aucun appairage en cours"));
        }
        for bearer in [Bearer::BrEdr, Bearer::Le] {
            // Le mauvais transport est refusé par le noyau, sans effet.
            let _ = self.adapter.command(op::CANCEL_PAIR_DEVICE, &param::address(self.peer(bearer))).await;
        }
        Ok(())
    }

    /// Une clé durable vient d'être reçue.
    fn on_bonded(self: &Rc<Self>, bearer: Bearer) {
        tracing::info!(addr = %self.addr(), ?bearer, "appairé");
        self.note_bearer(self.peer(bearer).1);
        self.record.borrow_mut().reconnect = true;
        self.record_changed();
        self.set_kept(true);
        self.changed.notify_waiters();
        if self.pairing.borrow().as_ref().is_some_and(|p| !p.local) {
            self.end_pairing();
        }
        let me = self.clone();
        self.tasks.spawn(async move { me.sync_with_kernel().await });
    }

    /// Le noyau n'a plus de clé pour cet appareil.
    fn forget_bond(self: &Rc<Self>) {
        self.record.borrow_mut().forget_keys();
        self.record_changed();
        let _ = self.adapter.store.remove_device(self.addr());
        self.set_kept(false);
    }

    fn end_question(&self) {
        let question = self.pairing.borrow_mut().as_mut().and_then(|p| p.question.take());
        let Some(question) = question.filter(|q| !q.is_finished()) else { return };
        question.abort();
        let agent = self.pairing.borrow().as_ref().and_then(|p| p.agent.clone());
        if let Some(agent) = agent {
            let daemon = self.adapter.daemon.clone();
            // Portée par le démon : l'appareil disparaît parfois avant que l'agent réponde.
            self.adapter.daemon.spawn(async move { agent.cancel(&daemon.bus).await });
        }
    }

    pub fn end_pairing(&self) {
        self.end_question();
        self.pairing.borrow_mut().take();
        self.changed.notify_waiters();
    }

    fn on_pin_request(self: &Rc<Self>, bearer: Bearer, secure: bool) {
        self.expect_agent();
        let class = self.record.borrow().class.unwrap_or_default();
        let first = self.pairing.borrow().as_ref().is_some_and(|p| !p.fixed_pin_tried.replace(true));
        if class::is_keyboard(class) {
            let code = random_code(if secure { 16 } else { 6 });
            self.ask(bearer, Question::ShowPin(code));
        } else if first && !secure && class::uses_fixed_pin(class) {
            self.reply_pin(bearer, Some(FIXED_PIN));
        } else {
            self.ask(bearer, Question::Pin);
        }
    }

    /// L'appareil prend l'initiative : l'agent par défaut répondra.
    fn expect_agent(&self) {
        let agent = self.adapter.daemon.agents.default_agent();
        self.pairing.borrow_mut().get_or_insert_with(|| Pairing {
            agent,
            local: false,
            question: None,
            fixed_pin_tried: Cell::default(),
        });
    }

    fn ask(self: &Rc<Self>, bearer: Bearer, question: Question) {
        self.expect_agent();
        self.end_question();
        let agent = self.pairing.borrow().as_ref().and_then(|p| p.agent.clone());
        let me = self.clone();
        let task = tokio::task::spawn_local(async move {
            let bus = &me.adapter.daemon.bus;
            let missing = Err(Refusal::Rejected);
            match question {
                Question::Pin => {
                    let pin =
                        if let Some(a) = agent { a.request_pin(bus, &me.path).await } else { Err(Refusal::Rejected) };
                    me.reply_pin(bearer, pin.ok().as_deref());
                }
                Question::ShowPin(pin) => {
                    let shown = if let Some(a) = agent { a.display_pin(bus, &me.path, &pin).await } else { missing };
                    me.reply_pin(bearer, shown.is_ok().then_some(pin.as_str()));
                }
                Question::Confirm(passkey) => {
                    let reply = if let Some(a) = agent { a.confirm(bus, &me.path, passkey).await } else { missing };
                    me.confirm(bearer, reply.is_ok());
                }
                Question::Authorize => {
                    let reply = if let Some(a) = agent { a.authorize_pairing(bus, &me.path).await } else { missing };
                    me.confirm(bearer, reply.is_ok());
                }
                Question::Passkey => {
                    let reply = if let Some(a) = agent {
                        a.request_passkey(bus, &me.path).await
                    } else {
                        Err(Refusal::Rejected)
                    };
                    me.reply_passkey(bearer, reply.ok());
                }
            }
        });
        if let Some(pairing) = self.pairing.borrow_mut().as_mut() {
            pairing.question = Some(task.abort_handle());
        }
    }

    fn show_passkey(self: &Rc<Self>, passkey: u32, entered: u8) {
        self.expect_agent();
        let Some(agent) = self.pairing.borrow().as_ref().and_then(|p| p.agent.clone()) else { return };
        let me = self.clone();
        self.tasks.spawn(async move {
            if agent.display_passkey(&me.adapter.daemon.bus, &me.path, passkey, entered).await.is_err() {
                let _ = me.cancel_pairing().await;
            }
        });
    }

    fn reply(self: &Rc<Self>, opcode: u16, params: Vec<u8>) {
        let me = self.clone();
        self.tasks.spawn(async move {
            // Un échec signifie que l'appairage est déjà terminé.
            if let Err(error) = me.adapter.command(opcode, &params).await {
                tracing::debug!(addr = %me.addr(), %error, "réponse d'appairage tardive");
            }
        });
    }

    fn confirm(self: &Rc<Self>, bearer: Bearer, accepted: bool) {
        let opcode = if accepted { op::USER_CONFIRM_REPLY } else { op::USER_CONFIRM_NEG_REPLY };
        self.reply(opcode, param::address(self.peer(bearer)));
    }

    fn reply_pin(self: &Rc<Self>, bearer: Bearer, pin: Option<&str>) {
        let peer = self.peer(bearer);
        match pin {
            Some(pin) => self.reply(op::PIN_CODE_REPLY, param::pin(peer, pin)),
            None => self.reply(op::PIN_CODE_NEG_REPLY, param::address(peer)),
        }
    }

    fn reply_passkey(self: &Rc<Self>, bearer: Bearer, passkey: Option<u32>) {
        let peer = self.peer(bearer);
        match passkey {
            Some(code) => self.reply(op::USER_PASSKEY_REPLY, param::address_with(peer, &code.to_le_bytes())),
            None => self.reply(op::USER_PASSKEY_NEG_REPLY, param::address(peer)),
        }
    }
}

fn pairing_error(error: &mgmt::Error) -> Error {
    let text = error.to_string();
    match error {
        mgmt::Error::Status(Status::AUTH_FAILED) => Error::authentication_failed(text),
        mgmt::Error::Status(Status::CANCELLED) => Error::authentication_canceled(text),
        mgmt::Error::Status(Status::REJECTED) => Error::authentication_rejected(text),
        mgmt::Error::Status(Status::TIMEOUT) | mgmt::Error::Timeout => Error::authentication_timeout(text),
        mgmt::Error::Status(Status::CONNECT_FAILED | Status::NOT_CONNECTED | Status::DISCONNECTED) => {
            Error::connection_failed(text)
        }
        mgmt::Error::Status(Status::ALREADY_PAIRED) => Error::already_exists(text),
        mgmt::Error::Status(Status::BUSY) => Error::in_progress(text),
        _ => Error::failed(text),
    }
}

/// Code décimal imprévisible.
fn random_code(len: usize) -> String {
    let mut bytes = vec![0u8; len];
    crate::sys::random(&mut bytes);
    bytes.iter().map(|b| char::from(b'0' + b % 10)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_decimal() {
        let code = random_code(16);
        assert!(code.len() == 16 && code.bytes().all(|b| b.is_ascii_digit()));
        assert_ne!(code, random_code(16));
    }

    #[test]
    fn statuses_become_the_errors_clients_know() {
        let name = |status| pairing_error(&mgmt::Error::Status(status)).name;
        assert_eq!(name(Status::AUTH_FAILED), "org.bluez.Error.AuthenticationFailed");
        assert_eq!(name(Status::CONNECT_FAILED), "org.bluez.Error.ConnectionAttemptFailed");
        assert_eq!(name(Status(0x03)), "org.bluez.Error.Failed");
    }
}
