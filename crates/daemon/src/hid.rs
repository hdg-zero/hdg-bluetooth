//! Claviers, souris et manettes BR/EDR. Le noyau traite les rapports : le démon n'ouvre que les canaux.

use crate::{
    bus::{Error, Properties, Result, value},
    device::Device,
    policy,
    services::connection_error,
    sys::{
        hidp::{self, Description},
        socket::{Port, Security, Socket},
    },
};
use hdg_bluetooth_proto::{AddrType, BdAddr, uuid};
use std::{rc::Rc, time::Duration};
use tokio::time::timeout;

pub const CONTROL: u16 = 17;
pub const INTERRUPT: u16 = 19;
const INTERFACE: &str = "org.bluez.Input1";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// Périphérique d'entrée ouvert dans le noyau, retiré à sa libération.
pub struct Session(BdAddr);

impl Drop for Session {
    fn drop(&mut self) {
        // Le noyau l'a déjà retiré si la liaison est tombée.
        let _ = hidp::remove(self.0);
    }
}

pub async fn connect(device: &Rc<Device>) -> Result<()> {
    if hidp::is_connected(device.addr()) {
        return Ok(());
    }
    let open = |psm| {
        let peer = (device.addr(), AddrType::BrEdr);
        Socket::l2cap(device.adapter.addr, peer, Port::Psm(psm), Security::Medium, None)
    };
    let channels = async {
        // L'ordre est imposé par la norme.
        let control = open(CONTROL).await?;
        std::io::Result::Ok((control, open(INTERRUPT).await?))
    };
    let result = timeout(CONNECT_TIMEOUT, channels).await.unwrap_or_else(|_| Err(std::io::ErrorKind::TimedOut.into()));
    let (control, interrupt) = result.map_err(|e| connection_error(&e))?;
    start(device, &control, &interrupt)
}

fn start(device: &Rc<Device>, control: &Socket, interrupt: &Socket) -> Result<()> {
    let (hid, product) = {
        let record = device.record.borrow();
        (record.hid.clone(), record.product)
    };
    let hid = hid.ok_or_else(|| Error::not_available("description du périphérique inconnue"))?;
    let name = device.alias();
    let description = Description {
        name: &name,
        report_descriptor: &hid.descriptor.0,
        country: hid.country,
        subclass: hid.subclass,
        vendor: product.map_or(0, |p| p.vendor),
        product: product.map_or(0, |p| p.product),
        version: product.map_or(0, |p| p.version),
    };
    hidp::add(control, interrupt, description)
        .map_err(|error| Error::failed(format!("périphérique d'entrée : {error}")))?;
    tracing::info!(addr = %device.addr(), "périphérique de saisie prêt");
    *device.sessions.hid.borrow_mut() = Some(Session(device.addr()));
    let bus = &device.adapter.daemon.bus;
    if !bus.has(&device.path, INTERFACE) {
        let mode = if hid.reconnects { "device" } else { "host" };
        bus.add(&device.path, INTERFACE, Properties::from([("ReconnectMode", value(mode))]));
    }
    device.set_resolved(true);
    Ok(())
}

/// L'appareil ouvre lui-même ses canaux : contrôle d'abord, interruption ensuite.
pub async fn accept(device: Rc<Device>, psm: u16, socket: Socket) {
    // Tenu pendant la question posée à l'utilisateur : le second canal arrive souvent avant sa réponse.
    let _turn = device.sessions.hid_turn.lock().await;
    if psm == CONTROL {
        if policy::authorize(&device, uuid::HID).await {
            *device.sessions.hid_control.borrow_mut() = Some(socket);
        }
        return;
    }
    let control = device.sessions.hid_control.take();
    let Some(control) = control else { return };
    if let Err(error) = start(&device, &control, &socket) {
        tracing::warn!(addr = %device.addr(), %error, "périphérique de saisie refusé");
    }
}
