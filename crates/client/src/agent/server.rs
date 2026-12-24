//! Socket de la session, par laquelle l'interface et la ligne de commande parlent à l'agent.

use super::Agent;
use crate::ipc::{self, Reply, Request, State};
use anyhow::{Context, bail};
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::mpsc,
    task::spawn_local,
};

type Line = Rc<str>;

struct Client {
    lines: mpsc::UnboundedSender<Line>,
    subscribed: bool,
    scanning: bool,
}

/// Clients connectés.
#[derive(Default)]
pub struct Clients(RefCell<HashMap<u64, Client>>);

impl Clients {
    /// Quelqu'un suit-il l'état, donc regarde-t-il l'interface ?
    pub fn any(&self) -> bool {
        self.0.borrow().values().any(|c| c.subscribed)
    }

    pub fn scanning(&self) -> bool {
        self.0.borrow().values().any(|c| c.scanning)
    }

    pub fn subscribe(&self, id: u64) {
        if let Some(client) = self.0.borrow_mut().get_mut(&id) {
            client.subscribed = true;
        }
    }

    pub fn set_scanning(&self, id: u64, on: bool) {
        if let Some(client) = self.0.borrow_mut().get_mut(&id) {
            client.scanning = on;
        }
    }

    pub fn send_state(&self, state: &State) {
        let line = encode(&Reply::State { state });
        for client in self.0.borrow().values().filter(|c| c.subscribed) {
            let _ = client.lines.send(line.clone());
        }
    }

    fn send(&self, id: u64, line: Line) {
        if let Some(client) = self.0.borrow().get(&id) {
            let _ = client.lines.send(line);
        }
    }
}

fn encode<S: serde::Serialize>(reply: &Reply<S>) -> Line {
    let mut line = serde_json::to_string(reply).expect("types toujours représentables en JSON");
    line.push('\n');
    line.into()
}

pub async fn listen() -> anyhow::Result<UnixListener> {
    let path = ipc::socket_path()?;
    if UnixStream::connect(&path).await.is_ok() {
        bail!("un agent est déjà lancé dans cette session");
    }
    // Reste d'un agent interrompu brutalement.
    let _ = std::fs::remove_file(&path);
    UnixListener::bind(&path).with_context(|| format!("ouverture de {}", path.display()))
}

pub fn cleanup() {
    if let Ok(path) = ipc::socket_path() {
        let _ = std::fs::remove_file(path);
    }
}

pub async fn accept(agent: Rc<Agent>, listener: UnixListener) {
    let mut id = 0;
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                id += 1;
                spawn_local(serve(agent.clone(), id, stream));
            }
            Err(error) => {
                eprintln!("connexion d'un client : {error}");
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }
    }
}

async fn serve(agent: Rc<Agent>, id: u64, stream: UnixStream) {
    let (reader, mut writer) = stream.into_split();
    let (lines, mut outgoing) = mpsc::unbounded_channel::<Line>();
    agent.clients.0.borrow_mut().insert(id, Client { lines, subscribed: false, scanning: false });
    let sender = spawn_local(async move {
        while let Some(line) = outgoing.recv().await {
            if writer.write_all(line.as_bytes()).await.is_err() {
                break;
            }
        }
    });
    let mut incoming = BufReader::new(reader).lines();
    while let Ok(Some(line)) = incoming.next_line().await {
        let request: Request = match serde_json::from_str(&line) {
            Ok(request) => request,
            Err(error) => {
                let error = Some(format!("demande invalide : {error}"));
                agent.clients.send(id, encode(&Reply::<()>::Result { id: 0, error }));
                continue;
            }
        };
        // Une action peut durer : les suivantes n'attendent pas.
        let me = agent.clone();
        spawn_local(async move {
            let error = me.perform(id, request.action).await.err().map(|e| format!("{e:#}"));
            me.clients.send(id, encode(&Reply::<()>::Result { id: request.id, error }));
        });
    }
    agent.clients.0.borrow_mut().remove(&id);
    sender.abort();
    let _ = agent.update_scan().await;
}
