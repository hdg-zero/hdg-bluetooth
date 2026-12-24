//! Dialogue entre l'agent et ses clients : une ligne JSON par message, sur une socket de la session.

use crate::state::{Adapter, Device};
use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    net::{
        UnixStream,
        unix::{OwnedReadHalf, OwnedWriteHalf},
    },
};

pub fn socket_path() -> anyhow::Result<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR n'est pas défini")?;
    Ok(PathBuf::from(dir).join("hdg-bluetooth.sock"))
}

/// Demande d'un client.
#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    #[serde(default)]
    pub id: u64,
    #[serde(flatten)]
    pub action: Action,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "kebab-case")]
pub enum Action {
    /// Recevoir l'état à chaque changement.
    Subscribe,
    Power {
        on: bool,
    },
    Discoverable {
        on: bool,
    },
    Scan {
        on: bool,
    },
    Connect {
        device: String,
    },
    Disconnect {
        device: String,
    },
    Pair {
        device: String,
    },
    CancelPairing {
        device: String,
    },
    Forget {
        device: String,
    },
    Trust {
        device: String,
        on: bool,
    },
    Block {
        device: String,
        on: bool,
    },
    Rename {
        device: String,
        name: String,
    },
    AudioProfile {
        device: String,
        profile: String,
    },
    Send {
        device: String,
        files: Vec<PathBuf>,
    },
    CancelTransfer {
        transfer: u64,
    },
    OpenTransfer {
        transfer: u64,
    },
    ClearTransfers,
    Answer(Answer),
    Reset,
}

/// Réponse à une question.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Answer {
    pub prompt: u64,
    pub accept: bool,
    /// Code saisi par l'utilisateur.
    #[serde(default)]
    pub value: Option<String>,
    /// Ne plus poser la question pour cet appareil.
    #[serde(default)]
    pub always: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Reply<S> {
    State { state: S },
    Result { id: u64, error: Option<String> },
}

#[derive(Debug, Serialize, PartialEq)]
pub struct State {
    /// Le démon répond.
    pub running: bool,
    /// Version de hdg-bluetoothd, absente si un autre service tient sa place.
    pub version: Option<String>,
    pub adapter: Option<Adapter>,
    pub devices: Vec<Device>,
    pub transfers: Vec<Transfer>,
    pub prompt: Option<Prompt>,
}

/// Question posée à l'utilisateur, ou code à lui montrer.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Prompt {
    pub id: u64,
    pub kind: PromptKind,
    pub device: String,
    pub name: String,
    pub code: Option<String>,
    /// Nombre de touches déjà frappées sur l'appareil.
    pub entered: u16,
    /// Service ou fichier concerné.
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum PromptKind {
    /// Le même code s'affiche-t-il des deux côtés ?
    Confirm,
    /// L'appareil demande à s'appairer, sans code.
    Pairing,
    /// L'appareil demande l'accès à un service.
    Service,
    /// L'appareil envoie un fichier.
    File,
    /// Code à saisir ici.
    Pin,
    Passkey,
    /// Code à saisir sur l'appareil. N'attend pas de réponse.
    Show,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Transfer {
    pub id: u64,
    pub incoming: bool,
    pub device: String,
    pub name: String,
    pub file: String,
    pub size: u64,
    pub done: u64,
    pub status: Status,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Waiting,
    Active,
    Done,
    Failed,
    Cancelled,
}

impl Status {
    pub fn is_over(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled)
    }
}

/// Connexion d'une commande à l'agent.
pub struct Client {
    lines: Lines<BufReader<OwnedReadHalf>>,
    writer: OwnedWriteHalf,
}

impl Client {
    pub async fn connect() -> anyhow::Result<Self> {
        let stream = UnixStream::connect(socket_path()?).await?;
        let (reader, writer) = stream.into_split();
        Ok(Self { lines: BufReader::new(reader).lines(), writer })
    }

    pub async fn send(&mut self, id: u64, action: Action) -> anyhow::Result<()> {
        let mut line = serde_json::to_vec(&Request { id, action })?;
        line.push(b'\n');
        self.writer.write_all(&line).await?;
        Ok(())
    }

    pub async fn receive(&mut self) -> anyhow::Result<Reply<serde_json::Value>> {
        let Some(line) = self.lines.next_line().await? else { bail!("l'agent s'est arrêté") };
        Ok(serde_json::from_str(&line)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_plain_json() {
        let parse = |text| serde_json::from_str::<Request>(text).unwrap();
        assert!(matches!(parse(r#"{"method":"subscribe"}"#).action, Action::Subscribe));
        let request = parse(r#"{"id":4,"method":"answer","params":{"prompt":2,"accept":true}}"#);
        assert!(matches!(request.action, Action::Answer(Answer { prompt: 2, accept: true, always: false, .. })));
        assert_eq!(request.id, 4);
        let text = serde_json::to_string(&Request { id: 1, action: Action::Power { on: true } }).unwrap();
        assert_eq!(text, r#"{"id":1,"method":"power","params":{"on":true}}"#);
    }
}
