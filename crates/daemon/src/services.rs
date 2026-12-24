//! Connexion d'un appareil : découverte de ses services et ouverture de ceux que la machine sait utiliser.

use crate::{
    a2dp, avrcp,
    bus::{Error, Result},
    device::{Bearer, Device},
    gatt, hid, sdp,
    store::{Hex, HidInfo, Product, RfcommService},
    sys::hidp,
};
use hdg_bluetooth_proto::{
    Uuid,
    mgmt::{op, param},
    sdp::{Record, attr},
    uuid,
};
use std::{io, rc::Rc, time::Duration};
use tokio::time::timeout;

/// Délai laissé au noyau pour confirmer une coupure.
const DISCONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// Traduit un échec de connexion radio.
pub fn connection_error(error: &io::Error) -> Error {
    let text = match error.raw_os_error() {
        Some(libc::EHOSTDOWN | libc::EHOSTUNREACH | libc::ETIMEDOUT) => "l'appareil ne répond pas".to_owned(),
        Some(libc::ECONNREFUSED) => "l'appareil a refusé la connexion".to_owned(),
        Some(libc::EACCES | libc::EPERM) => return Error::authentication_failed("liaison non authentifiée"),
        _ if error.kind() == io::ErrorKind::TimedOut => "l'appareil ne répond pas".to_owned(),
        _ => error.to_string(),
    };
    Error::connection_failed(text)
}

impl Device {
    /// Transport à utiliser : celui déjà appairé, et BR/EDR à égalité.
    fn preferred_bearer(&self) -> Bearer {
        let record = self.record.borrow();
        let le_only = record.link_key.is_none() && !record.long_term_keys.is_empty() || !record.bredr;
        if le_only { Bearer::Le } else { Bearer::BrEdr }
    }

    pub async fn connect(self: &Rc<Self>) -> Result<()> {
        if !self.adapter.powered() {
            return Err(Error::not_ready("adaptateur éteint"));
        }
        if self.record.borrow().blocked {
            return Err(Error::not_available("appareil bloqué"));
        }
        self.left_early.set(false);
        let cancelled = self.cancel.notified();
        let connect = async {
            let _turn = self.operation.lock().await;
            self.set_kept(true);
            let result = match self.preferred_bearer() {
                Bearer::BrEdr => self.connect_bredr().await,
                Bearer::Le => gatt::connect(self).await,
            };
            if result.is_ok() && self.bonded() {
                self.set_reconnect(true);
            }
            result
        };
        let result = tokio::select! {
            result = connect => result,
            () = cancelled => Err(Error::failed("connexion annulée")),
        };
        self.set_kept(self.bonded());
        result
    }

    async fn connect_bredr(self: &Rc<Self>) -> Result<()> {
        let _pause = self.adapter.pause_discovery().await;
        let known = self.record.borrow().rfcomm.is_some();
        if !known {
            self.browse().await?;
        }
        match self.open_services().await {
            // Les services ont pu changer de canal depuis la dernière lecture, après une mise à jour par exemple.
            Err(error) if known && self.is_up(Bearer::BrEdr) => {
                tracing::debug!(addr = %self.addr(), %error, "nouvelle lecture des services");
                self.browse().await?;
                self.open_services().await
            }
            result => result,
        }
    }

    /// Ouvre les services restants d'un appareil déjà connecté.
    pub async fn complete_services(self: &Rc<Self>) -> Result<()> {
        let cancelled = self.cancel.notified();
        let complete = async {
            let _turn = self.operation.lock().await;
            if self.is_up(Bearer::BrEdr) { self.connect_bredr().await } else { Ok(()) }
        };
        tokio::select! {
            result = complete => result,
            () = cancelled => Ok(()),
        }
    }

    async fn browse(&self) -> Result<()> {
        let records = sdp::browse(self.adapter.addr, self.addr()).await.map_err(|e| connection_error(&e))?;
        self.learn_services(&records);
        Ok(())
    }

    fn learn_services(&self, records: &[Record]) {
        let services: Vec<Uuid> = records.iter().filter_map(|r| r.classes().next()).collect();
        self.add_uuids(services);
        {
            let mut known = self.record.borrow_mut();
            known.rfcomm = Some(records.iter().filter_map(rfcomm_service).collect());
            known.hid = records.iter().find(|r| r.has_class(uuid::HID)).and_then(hid_info).or(known.hid.take());
            known.product = records.iter().find_map(product).or(known.product);
        }
        tracing::debug!(addr = %self.addr(), count = records.len(), "services lus");
        self.record_changed();
    }

    /// Ouvre tous les services possibles. Réussit si l'un d'eux au moins est ouvert.
    async fn open_services(self: &Rc<Self>) -> Result<()> {
        let mut opened = 0;
        let mut failure = None;
        let mut note = |service: &str, result: Result<()>| match result {
            Ok(()) => opened += 1,
            Err(error) => {
                tracing::info!(addr = %self.addr(), service, %error, "service non ouvert");
                failure.get_or_insert(error);
            }
        };
        if self.record.borrow().hid.is_some() {
            note("saisie", hid::connect(self).await);
        }
        if a2dp::is_available(self) {
            note("audio", a2dp::connect(self).await);
            if let Err(error) = avrcp::connect(self).await {
                tracing::debug!(addr = %self.addr(), %error, "télécommande");
            }
        }
        for (service, result) in self.adapter.daemon.profiles.connect_all(self).await {
            note(&service.to_string(), result);
        }
        if opened > 0 {
            self.set_resolved(true);
            return Ok(());
        }
        Err(failure.unwrap_or_else(|| Error::not_available("aucun service utilisable par cette machine")))
    }

    pub async fn connect_profile(self: &Rc<Self>, service: Uuid) -> Result<()> {
        if !self.adapter.powered() {
            return Err(Error::not_ready("adaptateur éteint"));
        }
        let _turn = self.operation.lock().await;
        let _pause = self.adapter.pause_discovery().await;
        if self.record.borrow().rfcomm.is_none() {
            self.browse().await?;
        }
        match service {
            uuid::AUDIO_SINK | uuid::AUDIO_SOURCE | uuid::ADVANCED_AUDIO => a2dp::connect(self).await,
            uuid::HID => hid::connect(self).await,
            uuid::AVRCP | uuid::AVRCP_TARGET | uuid::AVRCP_CONTROLLER => {
                avrcp::connect(self).await.map_err(|e| connection_error(&e))
            }
            _ => self.adapter.daemon.profiles.connect(self, service).await,
        }
    }

    pub fn disconnect_profile(self: &Rc<Self>, service: Uuid) -> Result<()> {
        match service {
            uuid::AUDIO_SINK | uuid::AUDIO_SOURCE | uuid::ADVANCED_AUDIO => {
                let audio = self.sessions.audio.take();
                audio.ok_or_else(|| Error::not_connected("audio non connecté"))?.close();
            }
            uuid::HID => {
                let _ = hidp::remove(self.addr());
            }
            uuid::AVRCP | uuid::AVRCP_TARGET | uuid::AVRCP_CONTROLLER => {
                let remote = self.sessions.remote.take();
                remote.ok_or_else(|| Error::not_connected("télécommande non connectée"))?.close();
            }
            _ => self.adapter.daemon.profiles.disconnect(self, service)?,
        }
        Ok(())
    }

    pub async fn disconnect(self: &Rc<Self>) -> Result<()> {
        // Interrompt une connexion en cours, puis attend qu'elle ait rendu la main.
        self.cancel.notify_waiters();
        let _turn = self.operation.lock().await;
        self.set_reconnect(false);
        if !self.connected() {
            return Err(Error::not_connected("appareil non connecté"));
        }
        self.disconnect_links().await;
        if self.connected() { Err(Error::failed("l'appareil est resté connecté")) } else { Ok(()) }
    }

    /// Coupe les liaisons sans signaler d'erreur, avant un oubli ou un blocage.
    pub async fn disconnect_quietly(self: &Rc<Self>) {
        let _ = self.disconnect().await;
    }

    async fn disconnect_links(self: &Rc<Self>) {
        for bearer in [Bearer::BrEdr, Bearer::Le] {
            if !self.is_up(bearer) {
                continue;
            }
            let peer = param::address(self.peer(bearer));
            if bearer == Bearer::Le {
                // Sinon le noyau se reconnecterait à la première annonce de l'appareil.
                gatt::forget_background(self).await;
            }
            self.close_sessions(bearer);
            if let Err(error) = self.adapter.command(op::DISCONNECT, &peer).await {
                tracing::debug!(addr = %self.addr(), %error, "coupure");
            }
        }
        let _ = timeout(DISCONNECT_TIMEOUT, async {
            while self.connected() {
                let changed = self.changed.notified();
                if self.connected() {
                    changed.await;
                }
            }
        })
        .await;
    }
}

fn rfcomm_service(record: &Record) -> Option<(Uuid, RfcommService)> {
    let class = record.classes().next()?;
    let channel = record.protocol_port(Uuid::short(0x0003))?.try_into().ok()?;
    // Le profil décrit la version sous un UUID générique pour le casque HSP.
    let profile = [class, uuid::HEADSET].into_iter().find_map(|u| record.profile_version(u));
    let features = record.uint(attr::FEATURES).and_then(|f| f.try_into().ok()).unwrap_or(0);
    Some((class, RfcommService { channel, version: profile.unwrap_or(0), features }))
}

fn hid_info(record: &Record) -> Option<HidInfo> {
    const RECONNECT_INITIATE: u16 = 0x0205;
    let byte = |id| record.uint(id).and_then(|v| v.try_into().ok()).unwrap_or(0);
    Some(HidInfo {
        descriptor: Hex(record.hid_descriptor()?.to_vec()),
        country: byte(attr::HID_COUNTRY),
        subclass: byte(attr::HID_SUBCLASS),
        reconnects: matches!(record.get(RECONNECT_INITIATE), Some(hdg_bluetooth_proto::sdp::Element::Bool(true))),
    })
}

fn product(record: &Record) -> Option<Product> {
    if !record.has_class(uuid::PNP_INFORMATION) {
        return None;
    }
    let word = |id| record.uint(id).and_then(|v| v.try_into().ok());
    Some(Product {
        source: word(attr::DID_SOURCE)?,
        vendor: word(attr::DID_VENDOR)?,
        product: word(attr::DID_PRODUCT)?,
        version: word(attr::DID_VERSION).unwrap_or(0),
    })
}
