//! Client du protocole de gestion du noyau.

use crate::sys::socket::Socket;
use hdg_bluetooth_proto::mgmt::{self, Event, INDEX_NONE, MAX_MESSAGE, Message, Status};
use std::{cell::RefCell, collections::HashMap, io, rc::Rc, time::Duration};
use thiserror::Error;
use tokio::{
    sync::{Mutex, oneshot},
    task::spawn_local,
};

/// Au-delà, le contrôleur est considéré comme figé : le noyau borne lui-même chaque commande HCI à 2 secondes.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Debug, Error)]
pub enum Error {
    #[error("{0}")]
    Status(Status),
    #[error("le contrôleur ne répond plus")]
    Timeout,
    #[error("socket de gestion : {0}")]
    Io(#[from] io::Error),
    #[error("{0}")]
    Parse(#[from] hdg_bluetooth_proto::ParseError),
}

impl Error {
    /// Le noyau a répondu avec cet état précis.
    #[must_use]
    pub fn is(&self, expected: Status) -> bool {
        matches!(self, Self::Status(status) if *status == expected)
    }
}

type Key = (u16, u16);
type Reply = (Status, Vec<u8>);

pub struct Mgmt {
    socket: Socket,
    pending: RefCell<HashMap<Key, oneshot::Sender<Reply>>>,
    /// Le noyau n'identifie une réponse que par sa commande et son contrôleur : une seule à la fois par couple.
    gates: RefCell<HashMap<Key, Rc<Mutex<()>>>>,
}

impl Mgmt {
    pub fn open() -> io::Result<Self> {
        Ok(Self { socket: Socket::mgmt()?, pending: RefCell::default(), gates: RefCell::default() })
    }

    /// Exécute une commande et rend les données de sa réponse.
    pub async fn call(self: &Rc<Self>, index: u16, opcode: u16, params: &[u8]) -> Result<Vec<u8>, Error> {
        self.call_within(COMMAND_TIMEOUT, index, opcode, params).await
    }

    pub async fn call_within(
        self: &Rc<Self>,
        limit: Duration,
        index: u16,
        opcode: u16,
        params: &[u8],
    ) -> Result<Vec<u8>, Error> {
        // Une commande partie va à son terme même si l'appelant renonce : sa réponse serait sinon prise pour celle
        // de la commande suivante du même nom.
        let (me, params) = (self.clone(), params.to_vec());
        let exchange = spawn_local(async move { me.exchange(limit, index, opcode, &params).await });
        exchange.await.unwrap_or_else(|_| Err(Error::Io(io::ErrorKind::BrokenPipe.into())))
    }

    async fn exchange(&self, limit: Duration, index: u16, opcode: u16, params: &[u8]) -> Result<Vec<u8>, Error> {
        let key = (index, opcode);
        let gate = self.gates.borrow_mut().entry(key).or_default().clone();
        let _turn = gate.lock().await;

        let (sender, receiver) = oneshot::channel();
        self.pending.borrow_mut().insert(key, sender);
        self.socket.send(&mgmt::command(opcode, index, params)).await?;
        match tokio::time::timeout(limit, receiver).await {
            Ok(Ok((Status::SUCCESS, data))) => Ok(data),
            Ok(Ok((status, _))) => Err(Error::Status(status)),
            Ok(Err(_)) => Err(Error::Io(io::ErrorKind::BrokenPipe.into())),
            Err(_) => {
                self.pending.borrow_mut().remove(&key);
                Err(Error::Timeout)
            }
        }
    }

    /// Commande qui ne vise aucun contrôleur.
    pub async fn global(self: &Rc<Self>, opcode: u16) -> Result<Vec<u8>, Error> {
        self.call(INDEX_NONE, opcode, &[]).await
    }

    /// Lit la socket : les réponses vont à leur appelant, les événements à `on_event`.
    ///
    /// `on_event` s'exécute sur place. Un appelant qui reçoit sa réponse voit donc déjà l'effet des événements
    /// qui l'ont précédée : à la fin d'un appairage, par exemple, les clés sont enregistrées.
    pub async fn run(&self, mut on_event: impl FnMut(u16, Event)) -> io::Result<()> {
        let mut buffer = vec![0; MAX_MESSAGE];
        loop {
            let len = self.socket.recv_into(&mut buffer).await?;
            match mgmt::parse(&buffer[..len]) {
                Ok((index, Message::Reply { opcode, status, data })) => {
                    if let Some(sender) = self.pending.borrow_mut().remove(&(index, opcode)) {
                        let _ = sender.send((status, data));
                    }
                }
                Ok((index, Message::Event(event))) => {
                    tracing::trace!(index, ?event, "événement du noyau");
                    on_event(index, event);
                }
                Err(error) => tracing::warn!(%error, "message du noyau ignoré"),
            }
        }
    }
}
