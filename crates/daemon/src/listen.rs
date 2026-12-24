//! Connexions entrantes : remet chaque canal ouvert par un appareil au service concerné.

use crate::{
    a2dp, avrcp,
    daemon::Daemon,
    device::Device,
    gatt, hid, policy, sdp,
    sys::socket::{ATT_CID, Port, Security, Socket},
};
use hdg_bluetooth_proto::{AddrType, avctp, avdtp, uuid};
use std::{io, rc::Rc, time::Duration};
use tokio::time::sleep;

pub fn start(daemon: &Rc<Daemon>) -> io::Result<()> {
    listen(daemon, Port::Psm(sdp::PSM), Security::Low, None, |device, socket| async move {
        // Lire les services n'engage à rien : la norme l'autorise sans appairage.
        let _ = device.adapter.daemon.sdp.serve(&socket).await;
    })?;
    listen(daemon, Port::Psm(avdtp::PSM), Security::Medium, Some(a2dp::MEDIA_MTU), |device, socket| async move {
        // Le second canal d'une session déjà autorisée porte le son.
        let Some(socket) = a2dp::attach_media(&device, socket) else { return };
        if policy::authorize(&device, uuid::ADVANCED_AUDIO).await {
            a2dp::accept(&device, socket);
        }
    })?;
    listen(daemon, Port::Psm(avctp::PSM), Security::Medium, None, |device, socket| async move {
        if policy::authorize(&device, uuid::AVRCP).await {
            avrcp::accept(&device, socket);
        }
    })?;
    for psm in [hid::CONTROL, hid::INTERRUPT] {
        listen(daemon, Port::Psm(psm), Security::Medium, None, move |device, socket| hid::accept(device, psm, socket))?;
    }
    // Ouvert par le noyau à chaque connexion LE, qu'elle vienne de l'appareil ou de cette machine.
    listen(daemon, Port::Cid(ATT_CID), Security::Low, None, |device, socket| async move {
        gatt::accept(&device, socket);
    })
}

fn listen<F>(
    daemon: &Rc<Daemon>,
    port: Port,
    security: Security,
    mtu: Option<u16>,
    handler: impl Fn(Rc<Device>, Socket) -> F + 'static,
) -> io::Result<()>
where
    F: Future<Output = ()> + 'static,
{
    let listener = Socket::l2cap_listener(port, security, mtu)?;
    let me = daemon.clone();
    daemon.spawn(async move {
        loop {
            match listener.accept_l2cap().await {
                Ok((socket, remote, kind)) => {
                    let kind = AddrType::try_from(kind).unwrap_or(AddrType::BrEdr);
                    let adapter = socket.local_l2cap().ok().and_then(|local| me.adapter_by_addr(local));
                    if let Some(adapter) = adapter {
                        let device = adapter.device_or_new(remote, kind);
                        device.tasks.spawn(handler(device.clone(), socket));
                    }
                }
                Err(error) => {
                    // Une connexion abandonnée avant d'être acceptée ne doit pas arrêter l'écoute.
                    tracing::warn!(%error, ?port, "connexion entrante perdue");
                    sleep(Duration::from_millis(100)).await;
                }
            }
        }
    });
    Ok(())
}
