//! Recherche d'appareils, partagée entre les clients qui la demandent.

use crate::{
    adapter::Adapter,
    bus::{Error, Options, Result},
};
use hdg_bluetooth_proto::{
    AddrType, BdAddr,
    eir::Eir,
    mgmt::{FOUND_CONFIRM_NAME, op, param},
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    time::Duration,
};
use tokio::{
    sync::Notify,
    time::{sleep, timeout},
};

const BREDR: u8 = 1 << AddrType::BrEdr as u8;
const LE: u8 = 1 << AddrType::LePublic as u8 | 1 << AddrType::LeRandom as u8;
/// Repos entre deux passes, qui laisse la radio aux connexions en cours.
const REST: Duration = Duration::from_secs(3);
/// Drapeaux LE « visible » : limité ou général.
const LE_DISCOVERABLE: u8 = 0x03;

#[derive(Default)]
pub struct Discovery {
    /// Transports voulus par chaque client en recherche.
    clients: RefCell<HashMap<String, u8>>,
    /// Transports choisis par `SetDiscoveryFilter`, mémorisés même hors recherche.
    filters: RefCell<HashMap<String, u8>>,
    /// Le noyau cherche en ce moment.
    active: Cell<bool>,
    pauses: Cell<u32>,
    changed: Notify,
}

impl Discovery {
    pub fn add_client(&self, client: &str) -> Result<()> {
        let kinds = self.filters.borrow().get(client).copied().unwrap_or(BREDR | LE);
        if self.clients.borrow_mut().insert(client.to_owned(), kinds).is_some() {
            return Err(Error::in_progress("recherche déjà demandée par ce client"));
        }
        self.changed();
        Ok(())
    }

    pub fn remove_client(&self, client: &str) -> bool {
        let removed = self.clients.borrow_mut().remove(client).is_some();
        self.changed();
        removed
    }

    /// Le client a quitté le bus.
    pub fn forget_client(&self, client: &str) {
        self.filters.borrow_mut().remove(client);
        self.remove_client(client);
    }

    pub fn set_filter(&self, client: &str, options: &Options) -> Result<()> {
        let kinds = match options.get::<String>("Transport").as_deref() {
            None | Some("auto") => BREDR | LE,
            Some("bredr") => BREDR,
            Some("le") => LE,
            Some(_) => return Err(Error::invalid_arguments("transport inconnu")),
        };
        self.filters.borrow_mut().insert(client.to_owned(), kinds);
        if let Some(current) = self.clients.borrow_mut().get_mut(client) {
            *current = kinds;
        }
        Ok(())
    }

    /// Un client au moins attend des résultats.
    pub fn wanted(&self) -> bool {
        !self.clients.borrow().is_empty()
    }

    pub fn reset(&self) {
        self.clients.borrow_mut().clear();
        self.active.set(false);
    }

    pub fn changed(&self) {
        // Le jeton est conservé si la boucle n'attend pas encore ; les autres attentes sont toutes réveillées.
        self.changed.notify_waiters();
        self.changed.notify_one();
    }

    pub fn set_active(&self, active: bool) {
        self.active.set(active);
        self.changed();
    }

    fn kinds(&self) -> u8 {
        self.clients.borrow().values().fold(0, |all, kinds| all | kinds)
    }
}

/// Suspend la recherche tant qu'il existe : l'antenne ne peut pas chercher et se connecter à la fois.
pub struct Pause(Rc<Adapter>);

impl Drop for Pause {
    fn drop(&mut self) {
        let discovery = &self.0.discovery;
        discovery.pauses.set(discovery.pauses.get() - 1);
        discovery.changed();
    }
}

impl Adapter {
    pub async fn pause_discovery(self: &Rc<Self>) -> Pause {
        self.discovery.pauses.set(self.discovery.pauses.get() + 1);
        let pause = Pause(self.clone());
        self.discovery.changed();
        let stopped = async {
            while self.discovery.active.get() {
                let changed = self.discovery.changed.notified();
                if self.discovery.active.get() {
                    changed.await;
                }
            }
        };
        if timeout(Duration::from_secs(3), stopped).await.is_err() {
            tracing::debug!(index = self.index, "la recherche tarde à s'arrêter");
        }
        pause
    }

    fn should_discover(&self) -> bool {
        self.powered() && self.discovery.wanted() && self.discovery.pauses.get() == 0
    }

    /// Relance la recherche tant qu'un client la demande : le noyau l'arrête de lui-même après dix secondes.
    pub async fn run_discovery(self: Rc<Self>) {
        loop {
            if !self.should_discover() {
                self.discovery.changed.notified().await;
                continue;
            }
            let kinds = self.discovery.kinds();
            if let Err(error) = self.command(op::START_DISCOVERY, &[kinds]).await {
                tracing::warn!(index = self.index, %error, "recherche refusée");
                sleep(REST).await;
                continue;
            }
            self.discovery.active.set(true);
            while self.discovery.active.get() && self.should_discover() {
                self.discovery.changed.notified().await;
            }
            if self.discovery.active.get() {
                // Un refus signifie que le noyau vient de s'arrêter seul.
                let _ = self.command(op::STOP_DISCOVERY, &[kinds]).await;
                self.discovery.set_active(false);
            } else {
                let _ = timeout(REST, async {
                    while self.should_discover() {
                        self.discovery.changed.notified().await;
                    }
                })
                .await;
            }
        }
    }

    pub fn on_found(self: &Rc<Self>, peer: (BdAddr, AddrType), rssi: i8, flags: u32, eir: &[u8]) {
        let eir = Eir::parse(eir);
        let known = self.device(peer.0);
        if flags & FOUND_CONFIRM_NAME != 0 {
            let named = eir.name.is_some() || known.as_ref().is_some_and(|d| d.record.borrow().name.is_some());
            let me = self.clone();
            self.tasks.spawn(async move {
                let _ = me.command(op::CONFIRM_NAME, &param::address_with(peer, &[named.into()])).await;
            });
        }
        // Une balise ou un appareil déjà pris ne se laisse pas connecter : inutile de l'afficher.
        let visible = !peer.1.is_le() || eir.flags.is_some_and(|f| f & LE_DISCOVERABLE != 0);
        let device = match known {
            Some(device) => device,
            None if self.discovery.wanted() && visible => self.device_or_new(peer.0, peer.1),
            None => return,
        };
        device.on_found(peer.1, rssi, flags, eir, self.discovery.wanted());
    }
}
