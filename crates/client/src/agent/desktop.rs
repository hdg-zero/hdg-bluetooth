//! Notifications du bureau, avec boutons, et ouverture des fichiers reçus.

use super::{Agent, sentence};
use crate::ipc::{Answer, Prompt, PromptKind};
use futures_util::StreamExt;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
};
use tokio::task::spawn_local;
use zbus::{Connection, MatchRule, MessageStream, Variant, message::Type};

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

/// Ce que déclenche un bouton.
#[derive(Clone)]
enum Purpose {
    Question(u64),
    File(PathBuf),
}

#[derive(Default)]
pub struct Desktop {
    /// Absente hors d'une session graphique : l'agent continue sans notifications.
    session: Option<Connection>,
    shown: Rc<RefCell<HashMap<u32, Purpose>>>,
    question: Rc<Cell<u32>>,
}

impl Desktop {
    pub async fn connect() -> Self {
        let session = Connection::session().await;
        if let Err(error) = &session {
            eprintln!("pas de notifications : {error}");
        }
        Self { session: session.ok(), ..Default::default() }
    }

    pub fn tell(&self, icon: &str, title: &str, text: &str) {
        self.notify(icon, title, text, &[], None);
    }

    /// Un fichier est arrivé.
    pub fn received(&self, name: &str, file: &str, path: PathBuf) {
        let actions = ["default", "Ouvrir", "folder", "Dossier"];
        self.notify("document-save", file, &format!("Reçu de {name}"), &actions, Some(Purpose::File(path)));
    }

    pub fn ask(&self, prompt: &Prompt) {
        let mut text = sentence(prompt.kind).to_owned();
        for extra in [&prompt.code, &prompt.detail].into_iter().flatten() {
            text = format!("{extra}\n{text}");
        }
        let actions: &[&str] = match prompt.kind {
            PromptKind::Confirm | PromptKind::Pairing | PromptKind::File => {
                &["accept", "Accepter", "refuse", "Refuser"]
            }
            PromptKind::Service => &["accept", "Accepter", "always", "Toujours", "refuse", "Refuser"],
            PromptKind::Pin | PromptKind::Passkey => &["default", "Saisir le code"],
            PromptKind::Show => &[],
        };
        self.notify("bluetooth", &prompt.name, &text, actions, Some(Purpose::Question(prompt.id)));
    }

    /// Retire la question affichée, qui n'attend plus de réponse.
    pub fn close_question(&self) {
        let id = self.question.take();
        if let (Some(session), true) = (self.session.clone(), id != 0) {
            spawn_local(async move {
                let _ = session.call_method(Some(SERVICE), PATH, Some(SERVICE), "CloseNotification", &id).await;
            });
        }
    }

    fn notify(&self, icon: &str, title: &str, text: &str, actions: &[&str], purpose: Option<Purpose>) {
        let Some(session) = self.session.clone() else { return };
        let actions: Vec<String> = actions.iter().map(|&a| a.to_owned()).collect();
        let (icon, title, text) = (icon.to_owned(), title.to_owned(), escape(text));
        let is_question = matches!(purpose, Some(Purpose::Question(_)));
        // Une question reste à l'écran jusqu'à la réponse.
        let (urgency, timeout) = if is_question { (2u8, 0) } else { (1, -1) };
        let (shown, question) = (self.shown.clone(), self.question.clone());
        spawn_local(async move {
            let hints: HashMap<&str, Variant<'_>> =
                HashMap::from([("urgency", urgency.into()), ("desktop-entry", "hdg-bluetooth".into())]);
            let body = ("Bluetooth", 0u32, icon, title, text, actions, hints, timeout);
            let reply = session.call_method(Some(SERVICE), PATH, Some(SERVICE), "Notify", &body).await;
            let id = reply.and_then(|r| r.body().deserialize::<u32>());
            match (id, purpose) {
                (Ok(id), Some(purpose)) => {
                    if is_question {
                        question.set(id);
                    }
                    shown.borrow_mut().insert(id, purpose);
                }
                (Ok(_), None) => {}
                (Err(error), _) => eprintln!("notification : {error}"),
            }
        });
    }
}

/// Le texte d'une notification accepte un balisage, qu'un appareil ne doit pas pouvoir injecter.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

pub fn open(path: &Path) -> anyhow::Result<()> {
    let child = Command::new("xdg-open").arg(path).stdin(Stdio::null()).stdout(Stdio::null()).spawn()?;
    // Attendu ailleurs, pour ne pas laisser de processus zombie.
    let mut child = child;
    tokio::task::spawn_blocking(move || child.wait());
    Ok(())
}

/// Suit les boutons pressés.
pub async fn serve(agent: Rc<Agent>) {
    let Some(session) = agent.desktop.session.clone() else { return };
    let rule = MatchRule::builder().msg_type(Type::Signal).interface(SERVICE).build();
    let stream = async { MessageStream::for_match_rule(rule?, &session, None).await };
    let mut stream = match stream.await {
        Ok(stream) => stream,
        Err(error) => return eprintln!("notifications : {error}"),
    };
    while let Some(Ok(message)) = stream.next().await {
        let member = message.header().member().map(ToString::to_string).unwrap_or_default();
        match member.as_str() {
            "ActionInvoked" => {
                let Ok((id, action)) = message.body().deserialize::<(u32, String)>() else { continue };
                let purpose = agent.desktop.shown.borrow_mut().remove(&id);
                if let Some(purpose) = purpose {
                    react(&agent, purpose, &action);
                }
            }
            // Fermer une notification n'est pas répondre : la question attend toujours dans l'interface.
            "NotificationClosed" => {
                let Ok((id, _)) = message.body().deserialize::<(u32, u32)>() else { continue };
                agent.desktop.shown.borrow_mut().remove(&id);
            }
            _ => {}
        }
    }
}

fn react(agent: &Rc<Agent>, purpose: Purpose, action: &str) {
    let result = match (purpose, action) {
        (Purpose::File(path), "folder") => open(path.parent().unwrap_or(&path)),
        (Purpose::File(path), _) => open(&path),
        (Purpose::Question(_), "default") => crate::ui::launch_detached(),
        (Purpose::Question(prompt), action) => {
            let answer = Answer { prompt, accept: action != "refuse", always: action == "always", value: None };
            let result = agent.prompts.answer(answer);
            agent.touch();
            result
        }
    };
    if let Err(error) = result {
        eprintln!("notification : {error:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_from_devices_is_neutralised() {
        assert_eq!(escape("<b>A&B</b>"), "&lt;b&gt;A&amp;B&lt;/b&gt;");
    }
}
