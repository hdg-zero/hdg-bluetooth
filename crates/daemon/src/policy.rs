//! Décisions automatiques : reconnexions et autorisations.

use crate::{
    adapter::Adapter,
    device::{Bearer, Device},
};
use hdg_bluetooth_proto::{Uuid, uuid};
use std::{rc::Rc, time::Duration};
use tokio::time::sleep;

/// Essais après une coupure, de plus en plus espacés : deux minutes en tout.
const RETRY_DELAYS: [u64; 7] = [1, 2, 4, 8, 16, 32, 64];
/// Temps laissé à l'appareil qui se connecte pour ouvrir lui-même ses canaux.
const INCOMING_GRACE: Duration = Duration::from_secs(2);

/// L'adaptateur vient d'être allumé, ou la machine réveillée.
pub fn powered_on(adapter: &Adapter) {
    for device in adapter.devices() {
        if device.record.borrow().reconnect {
            reconnect(&device);
        }
    }
}

/// La liaison est tombée sans que personne ne l'ait demandé.
pub fn link_lost(device: &Rc<Device>) {
    reconnect(device);
}

/// Les appareils LE se reconnectent par le noyau, et beaucoup de claviers et souris reviennent d'eux-mêmes : seuls
/// les autres sont rappelés.
fn needs_paging(device: &Device) -> bool {
    let record = device.record.borrow();
    let audio = [uuid::AUDIO_SINK, uuid::AUDIO_SOURCE, uuid::HANDSFREE, uuid::HEADSET];
    record.link_key.is_some()
        && !record.blocked
        && (record.uuids.iter().any(|u| audio.contains(u)) || record.hid.as_ref().is_some_and(|h| !h.reconnects))
}

fn reconnect(device: &Rc<Device>) {
    if !device.adapter.daemon.options.reconnect || !needs_paging(device) || device.reconnecting.replace(true) {
        return;
    }
    let me = device.clone();
    device.tasks.spawn(async move {
        for delay in RETRY_DELAYS {
            sleep(Duration::from_secs(delay)).await;
            if me.is_up(Bearer::BrEdr) || !me.record.borrow().reconnect || !me.adapter.powered() {
                break;
            }
            match me.connect().await {
                Ok(()) => break,
                Err(error) => tracing::debug!(addr = %me.addr(), %error, "reconnexion"),
            }
        }
        me.reconnecting.set(false);
    });
}

/// Un appareil appairé vient de se connecter : compléter les services qu'il n'ouvre pas.
pub fn incoming(device: &Rc<Device>) {
    let me = device.clone();
    device.tasks.spawn(async move {
        sleep(INCOMING_GRACE).await;
        if me.is_up(Bearer::BrEdr)
            && me.bonded_on(Bearer::BrEdr)
            && me.record.borrow().trusted
            && let Err(error) = me.complete_services().await
        {
            tracing::debug!(addr = %me.addr(), %error, "services non complétés");
        }
    });
}

/// PipeWire vient de démarrer ou de redémarrer : rouvrir le son des appareils déjà connectés.
pub fn services_added(adapter: &Rc<Adapter>) {
    /// PipeWire enregistre ses services l'un après l'autre ; une seule passe suffit pour tous.
    const SETTLE: Duration = Duration::from_secs(1);
    if adapter.completing.replace(true) {
        return;
    }
    let me = adapter.clone();
    adapter.tasks.spawn(async move {
        sleep(SETTLE).await;
        me.completing.set(false);
        for device in me.devices() {
            if device.is_up(Bearer::BrEdr) && device.bonded_on(Bearer::BrEdr) && device.record.borrow().trusted {
                incoming(&device);
            }
        }
    });
}

/// L'appareil peut-il ouvrir ce service, toujours en BR/EDR ? Un appareil de confiance n'est pas soumis à l'utilisateur.
pub async fn authorize(device: &Rc<Device>, service: Uuid) -> bool {
    if !device.bonded_on(Bearer::BrEdr) || device.record.borrow().blocked {
        tracing::warn!(addr = %device.addr(), %service, "accès refusé : appareil non appairé");
        return false;
    }
    if device.record.borrow().trusted {
        return true;
    }
    let daemon = &device.adapter.daemon;
    let Some(agent) = daemon.agents.default_agent() else { return false };
    agent.authorize_service(&daemon.bus, &device.path, service).await.is_ok()
}
