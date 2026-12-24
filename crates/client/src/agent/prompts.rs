//! Questions posées à l'utilisateur, et objet D-Bus par lequel le démon les pose.

use super::Agent;
use crate::ipc::{Answer, Prompt, PromptKind};
use anyhow::Context;
use hdg_bluetooth_proto::{Uuid, uuid};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use tokio::{
    sync::{mpsc, oneshot},
    task::spawn_local,
};
use zbus::OwnedObjectPath;

/// Question ou information venue du démon.
pub enum Message {
    Ask(Question),
    Cancel,
}

pub struct Question {
    pub kind: PromptKind,
    pub device: String,
    pub code: Option<String>,
    pub entered: u16,
    pub detail: Option<String>,
    pub reply: oneshot::Sender<Answer>,
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
pub enum Refusal {
    #[zbus(error)]
    ZBus(zbus::Error),
    Rejected(String),
    Canceled(String),
}

/// Objet `org.bluez.Agent1`. Il ne fait que transmettre.
pub struct AgentObject {
    messages: mpsc::UnboundedSender<Message>,
}

pub fn channel() -> (mpsc::UnboundedSender<Message>, mpsc::UnboundedReceiver<Message>) {
    mpsc::unbounded_channel()
}

impl AgentObject {
    pub fn new(messages: mpsc::UnboundedSender<Message>) -> Self {
        Self { messages }
    }

    async fn ask(
        &self,
        kind: PromptKind,
        device: OwnedObjectPath,
        code: Option<String>,
        entered: u16,
        detail: Option<String>,
    ) -> Result<Answer, Refusal> {
        let (reply, answer) = oneshot::channel();
        let question = Question { kind, device: device.to_string(), code, entered, detail, reply };
        let _ = self.messages.send(Message::Ask(question));
        match answer.await {
            Ok(answer) if answer.accept => Ok(answer),
            Ok(_) => Err(Refusal::Rejected("refusé par l'utilisateur".into())),
            Err(_) => Err(Refusal::Canceled("question annulée".into())),
        }
    }
}

#[zbus::interface(name = "org.bluez.Agent1")]
impl AgentObject {
    async fn release(&self) {
        let _ = self.messages.send(Message::Cancel);
    }

    async fn cancel(&self) {
        let _ = self.messages.send(Message::Cancel);
    }

    async fn request_pin_code(&self, device: OwnedObjectPath) -> Result<String, Refusal> {
        let answer = self.ask(PromptKind::Pin, device, None, 0, None).await?;
        answer.value.filter(|v| !v.is_empty()).ok_or_else(|| Refusal::Rejected("code vide".into()))
    }

    async fn display_pin_code(&self, device: OwnedObjectPath, pincode: String) -> Result<(), Refusal> {
        self.ask(PromptKind::Show, device, Some(pincode), 0, None).await.map(drop)
    }

    async fn request_passkey(&self, device: OwnedObjectPath) -> Result<u32, Refusal> {
        let answer = self.ask(PromptKind::Passkey, device, None, 0, None).await?;
        let code = answer.value.and_then(|v| v.trim().parse().ok()).filter(|code| *code <= 999_999);
        code.ok_or_else(|| Refusal::Rejected("code invalide".into()))
    }

    async fn display_passkey(&self, device: OwnedObjectPath, passkey: u32, entered: u16) -> Result<(), Refusal> {
        self.ask(PromptKind::Show, device, Some(format!("{passkey:06}")), entered, None).await.map(drop)
    }

    async fn request_confirmation(&self, device: OwnedObjectPath, passkey: u32) -> Result<(), Refusal> {
        self.ask(PromptKind::Confirm, device, Some(format!("{passkey:06}")), 0, None).await.map(drop)
    }

    async fn request_authorization(&self, device: OwnedObjectPath) -> Result<(), Refusal> {
        self.ask(PromptKind::Pairing, device, None, 0, None).await.map(drop)
    }

    async fn authorize_service(&self, device: OwnedObjectPath, service: String) -> Result<(), Refusal> {
        let label = service.parse::<Uuid>().ok().and_then(uuid::label).map(str::to_owned);
        self.ask(PromptKind::Service, device, None, 0, Some(label.unwrap_or(service))).await.map(drop)
    }
}

struct Entry {
    prompt: Prompt,
    /// Absent pour un code simplement affiché.
    reply: Option<oneshot::Sender<Answer>>,
}

/// Questions en attente. La plus ancienne est présentée.
#[derive(Default)]
pub struct Prompts {
    entries: RefCell<Vec<Entry>>,
    last: Cell<u64>,
}

impl Prompts {
    pub fn current(&self) -> Option<Prompt> {
        self.entries.borrow().first().map(|e| e.prompt.clone())
    }

    fn add(&self, mut prompt: Prompt, reply: Option<oneshot::Sender<Answer>>) -> Prompt {
        self.last.set(self.last.get() + 1);
        prompt.id = self.last.get();
        self.entries.borrow_mut().push(Entry { prompt: prompt.clone(), reply });
        prompt
    }

    pub fn answer(&self, answer: Answer) -> anyhow::Result<()> {
        let mut entries = self.entries.borrow_mut();
        let position = entries.iter().position(|e| e.prompt.id == answer.prompt);
        let entry = entries.remove(position.context("cette question n'a plus lieu d'être")?);
        if let Some(reply) = entry.reply {
            let _ = reply.send(answer);
        }
        Ok(())
    }

    /// Le démon retire ses questions. Celles qui concernent un fichier viennent de l'agent et restent.
    fn cancel(&self) {
        self.entries.borrow_mut().retain(|e| e.prompt.kind == PromptKind::File);
    }

    pub fn cancel_all(&self) {
        self.entries.borrow_mut().clear();
    }

    /// Retire les codes affichés pour cet appareil.
    pub fn close_shown(&self, device: &str) {
        self.entries.borrow_mut().retain(|e| e.prompt.kind != PromptKind::Show || e.prompt.device != device);
    }

    /// Retire la question d'un appareil qui a renoncé à envoyer son fichier.
    pub fn close_file(&self, device: &str) {
        self.entries.borrow_mut().retain(|e| e.prompt.kind != PromptKind::File || e.prompt.device != device);
    }

    /// Met à jour le code affiché pour cet appareil. Rend faux s'il ne l'était pas encore.
    fn refresh_shown(&self, question: &Question) -> bool {
        let mut entries = self.entries.borrow_mut();
        let shown =
            entries.iter_mut().find(|e| e.prompt.kind == PromptKind::Show && e.prompt.device == question.device);
        let Some(entry) = shown else { return false };
        entry.prompt.code.clone_from(&question.code);
        entry.prompt.entered = question.entered;
        true
    }
}

pub async fn serve(agent: Rc<Agent>, mut messages: mpsc::UnboundedReceiver<Message>) {
    while let Some(message) = messages.recv().await {
        match message {
            Message::Cancel => {
                agent.prompts.cancel();
                agent.desktop.close_question();
            }
            Message::Ask(question) => ask(&agent, question),
        }
        agent.touch();
    }
}

fn ask(agent: &Rc<Agent>, question: Question) {
    let Question { kind, ref device, ref code, entered, ref detail, .. } = question;
    let name = agent.device_name(device);
    let prompt =
        Prompt { id: 0, kind, device: device.clone(), name, code: code.clone(), entered, detail: detail.clone() };
    if kind == PromptKind::Show {
        // Le démon n'attend pas que l'utilisateur ait fini de taper.
        if !agent.prompts.refresh_shown(&question) {
            let prompt = agent.prompts.add(prompt, None);
            agent.announce(&prompt);
        }
        let _ = question.reply.send(Answer { accept: true, ..Default::default() });
        return;
    }
    let (me, device) = (agent.clone(), question.device);
    let reply = question.reply;
    spawn_local(async move {
        let answer = question_user(&me, prompt).await;
        if let Some(answer) = answer {
            if answer.accept && answer.always {
                me.trust(&device).await;
            }
            let _ = reply.send(answer);
        }
        me.touch();
    });
}

/// Pose une question et attend la réponse. Rend `None` si la question est retirée.
pub async fn question_user(agent: &Agent, prompt: Prompt) -> Option<Answer> {
    let (reply, answer) = oneshot::channel();
    let prompt = agent.prompts.add(prompt, Some(reply));
    agent.announce(&prompt);
    answer.await.ok()
}
