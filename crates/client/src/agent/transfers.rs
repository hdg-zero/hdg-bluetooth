//! Envoi et réception de fichiers par le profil « Object Push » (OBEX sur RFCOMM).

use super::{Agent, prompts::question_user};
use crate::{
    bluez::{self, get},
    ipc::{Prompt, PromptKind, Status, Transfer},
};
use anyhow::{Context, bail, ensure};
use hdg_bluetooth_proto::{
    obex::{self, Header, Packet, op, status},
    uuid,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::OsStr,
    os::{fd::OwnedFd, unix::net::UnixStream as StdStream},
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    sync::{Notify, mpsc, oneshot},
    task::spawn_local,
    time::timeout,
};
use zbus::{OwnedObjectPath, OwnedVariant};

/// Un appareil muet plus longtemps a abandonné.
const IDLE: Duration = Duration::from_secs(60);
/// Transferts terminés gardés dans la liste.
const HISTORY: usize = 20;

/// Canal ouvert par le démon.
pub struct Channel {
    device: String,
    fd: OwnedFd,
}

pub fn channel() -> (mpsc::UnboundedSender<Channel>, mpsc::UnboundedReceiver<Channel>) {
    mpsc::unbounded_channel()
}

/// Objet `org.bluez.Profile1`, auquel le démon remet les canaux.
pub struct ProfileObject {
    channels: mpsc::UnboundedSender<Channel>,
}

impl ProfileObject {
    pub fn new(channels: mpsc::UnboundedSender<Channel>) -> Self {
        Self { channels }
    }
}

#[zbus::interface(name = "org.bluez.Profile1")]
impl ProfileObject {
    async fn release(&self) {}

    async fn request_disconnection(&self, _device: OwnedObjectPath) {}

    async fn new_connection(
        &self,
        device: OwnedObjectPath,
        fd: zbus::OwnedFd,
        _properties: HashMap<String, OwnedVariant>,
    ) {
        let _ = self.channels.send(Channel { device: device.to_string(), fd: fd.into() });
    }
}

struct Entry {
    transfer: Transfer,
    cancel: Rc<Notify>,
    /// Fichier reçu, une fois complet.
    saved: Option<PathBuf>,
}

#[derive(Default)]
pub struct Transfers {
    entries: RefCell<Vec<Entry>>,
    last: Cell<u64>,
    /// Envois qui attendent leur canal, par appareil.
    expected: RefCell<HashMap<String, oneshot::Sender<OwnedFd>>>,
}

impl Transfers {
    pub fn list(&self) -> Vec<Transfer> {
        self.entries.borrow().iter().rev().map(|e| e.transfer.clone()).collect()
    }

    pub fn clear(&self) {
        self.entries.borrow_mut().retain(|e| !e.transfer.status.is_over());
    }

    pub fn cancel(&self, id: u64) -> anyhow::Result<()> {
        let entries = self.entries.borrow();
        let entry = entries.iter().find(|e| e.transfer.id == id).context("transfert inconnu")?;
        entry.cancel.notify_one();
        Ok(())
    }

    pub fn saved(&self, id: u64) -> anyhow::Result<PathBuf> {
        let entries = self.entries.borrow();
        let entry = entries.iter().find(|e| e.transfer.id == id).context("transfert inconnu")?;
        entry.saved.clone().context("ce fichier n'a pas été reçu")
    }
}

/// Transfert en cours, qui tient la liste à jour.
struct Progress {
    agent: Rc<Agent>,
    id: u64,
    cancel: Rc<Notify>,
}

impl Progress {
    fn new(agent: &Rc<Agent>, incoming: bool, device: &str, file: &str, size: u64) -> Self {
        let list = &agent.transfers;
        list.last.set(list.last.get() + 1);
        let transfer = Transfer {
            id: list.last.get(),
            incoming,
            device: device.to_owned(),
            name: agent.device_name(device),
            file: file.to_owned(),
            size,
            done: 0,
            status: Status::Waiting,
            error: None,
        };
        let (id, cancel) = (transfer.id, Rc::new(Notify::new()));
        let mut entries = list.entries.borrow_mut();
        entries.push(Entry { transfer, cancel: cancel.clone(), saved: None });
        while entries.len() > HISTORY
            && let Some(old) = entries.iter().position(|e| e.transfer.status.is_over())
        {
            entries.remove(old);
        }
        agent.touch();
        Self { agent: agent.clone(), id, cancel }
    }

    fn update(&self, change: impl FnOnce(&mut Entry)) {
        if let Some(entry) = self.agent.transfers.entries.borrow_mut().iter_mut().find(|e| e.transfer.id == self.id) {
            change(entry);
        }
        self.agent.touch();
    }

    fn advance(&self, done: u64) {
        self.update(|e| {
            e.transfer.status = Status::Active;
            e.transfer.done = done;
        });
    }

    fn end(&self, status: Status, error: Option<String>) {
        self.update(|e| (e.transfer.status, e.transfer.error) = (status, error));
    }

    /// Mène un transfert à son terme, sauf si l'utilisateur l'annule. Rend faux dans ce cas.
    async fn unless_cancelled(&self, work: impl Future<Output = anyhow::Result<()>>) -> anyhow::Result<bool> {
        let result = tokio::select! {
            result = work => result,
            () = self.cancel.notified() => {
                self.end(Status::Cancelled, None);
                return Ok(false);
            }
        };
        match &result {
            Ok(()) => self.end(Status::Done, None),
            Err(error) => self.end(Status::Failed, Some(format!("{error:#}"))),
        }
        result.map(|()| true)
    }
}

/// Dialogue OBEX sur un canal RFCOMM.
struct Obex {
    stream: UnixStream,
    max_packet: usize,
}

impl Obex {
    fn new(fd: OwnedFd) -> anyhow::Result<Self> {
        // Tokio n'a pas de type pour les sockets RFCOMM. Une fois connectées, elles se lisent et s'écrivent
        // exactement comme les sockets Unix en mode flux.
        let stream = StdStream::from(fd);
        stream.set_nonblocking(true)?;
        Ok(Self { stream: UnixStream::from_std(stream)?, max_packet: obex::MIN_PACKET.into() })
    }

    async fn write(&mut self, packet: &Packet) -> anyhow::Result<()> {
        timeout(IDLE, self.stream.write_all(&packet.encode())).await.context("l'appareil ne lit plus")??;
        Ok(())
    }

    /// Lit un paquet entier. `connect` indique la réponse à une connexion, dont le format diffère.
    async fn read(&mut self, connect: bool) -> anyhow::Result<Packet> {
        let read = async {
            let mut head = [0; 3];
            self.stream.read_exact(&mut head).await.context("connexion fermée par l'appareil")?;
            let len = Packet::announced_len(head);
            ensure!(len >= head.len(), "paquet OBEX invalide");
            let mut data = vec![0; len];
            data[..3].copy_from_slice(&head);
            self.stream.read_exact(&mut data[3..]).await.context("connexion fermée par l'appareil")?;
            Ok(Packet::parse(&data, connect || head[0] == op::CONNECT)?)
        };
        timeout(IDLE, read).await.context("l'appareil ne répond plus")?
    }

    async fn request(&mut self, packet: &Packet) -> anyhow::Result<Packet> {
        self.write(packet).await?;
        self.read(packet.code == op::CONNECT).await
    }

    async fn connect(&mut self) -> anyhow::Result<()> {
        let reply = self.request(&Packet::connect(op::CONNECT, obex::PREFERRED_PACKET)).await?;
        accepted(&reply, status::SUCCESS)?;
        self.max_packet = reply.max_packet.unwrap_or(obex::MIN_PACKET).min(obex::PREFERRED_PACKET).into();
        Ok(())
    }

    async fn put(&mut self, path: &Path, name: &str, size: u32, progress: &Progress) -> anyhow::Result<()> {
        // Code, longueur et en-tête de données.
        const OVERHEAD: usize = 6;
        let mut file = File::open(path).await.with_context(|| path.display().to_string())?;
        // Android refuse un fichier dont il ne reconnaît ni l'extension ni le type.
        let kind = b"application/octet-stream\0".to_vec();
        let mut headers = vec![Header::Name(name.to_owned()), Header::Length(size), Header::Kind(kind)];
        let mut buffer = vec![0; self.max_packet - OVERHEAD];
        let mut done = 0;
        loop {
            // Le premier paquet ne porte que la description : l'appareil peut refuser avant tout envoi.
            let read = if headers.is_empty() { fill(&mut file, &mut buffer).await? } else { 0 };
            done += read as u64;
            let last = headers.is_empty() && done >= u64::from(size);
            ensure!(done <= u64::from(size) && (read > 0 || last || !headers.is_empty()), "le fichier a changé");
            let data = buffer[..read].to_vec();
            let packet = if !headers.is_empty() {
                Packet::new(op::PUT, std::mem::take(&mut headers))
            } else if last {
                Packet::new(op::PUT_FINAL, vec![Header::EndOfBody(data)])
            } else {
                Packet::new(op::PUT, vec![Header::Body(data)])
            };
            let reply = self.request(&packet).await?;
            accepted(&reply, if last { status::SUCCESS } else { status::CONTINUE })?;
            progress.advance(done);
            if last {
                return Ok(());
            }
        }
    }
}

async fn fill(file: &mut File, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut len = 0;
    while len < buffer.len() {
        match file.read(&mut buffer[len..]).await? {
            0 => break,
            read => len += read,
        }
    }
    Ok(len)
}

fn accepted(reply: &Packet, expected: u8) -> anyhow::Result<()> {
    match reply.code {
        code if code == expected => Ok(()),
        status::FORBIDDEN => bail!("refusé par l'appareil"),
        status::DATABASE_FULL => bail!("l'appareil n'a plus de place"),
        code => bail!("refusé par l'appareil (réponse {code:#04x})"),
    }
}

/// Envoie des fichiers, l'un après l'autre sur une seule connexion.
pub async fn send(agent: &Rc<Agent>, device: &str, files: Vec<PathBuf>) -> anyhow::Result<()> {
    ensure!(!files.is_empty(), "aucun fichier à envoyer");
    let properties = agent.bluez.properties(device, bluez::DEVICE).context("appareil inconnu")?;
    let services: Vec<String> = get(&properties, "UUIDs");
    ensure!(services.contains(&uuid::OBEX_PUSH.to_string()), "cet appareil n'accepte pas de fichiers");
    let mut queue = Vec::new();
    for path in files {
        let name = path.file_name().map(OsStr::to_string_lossy).context("nom de fichier manquant")?.into_owned();
        let info = tokio::fs::metadata(&path).await.with_context(|| path.display().to_string())?;
        ensure!(info.is_file(), "{name} n'est pas un fichier");
        let size = u32::try_from(info.len()).ok().with_context(|| format!("{name} dépasse 4 Gio"))?;
        queue.push((path, name, size));
    }
    let queue: Vec<_> = queue
        .into_iter()
        .map(|(path, name, size)| {
            let progress = Progress::new(agent, false, device, &name, size.into());
            (path, name, size, progress)
        })
        .collect();

    let mut link = match open(agent, device).await {
        Ok(link) => link,
        Err(error) => {
            queue.iter().for_each(|(.., p)| p.end(Status::Failed, Some(format!("{error:#}"))));
            return Err(error);
        }
    };
    let mut failure = None;
    for (path, name, size, progress) in &queue {
        match progress.unless_cancelled(link.put(path, name, *size, progress)).await {
            Ok(true) => {}
            // L'appareil a pu recevoir un paquet incomplet : repartir d'une connexion neuve.
            Ok(false) => match open(agent, device).await {
                Ok(fresh) => link = fresh,
                Err(error) => failure = Some(error),
            },
            Err(error) => failure = Some(error),
        }
        if failure.is_some() {
            break;
        }
    }
    let Some(error) = failure else {
        let _ = link.request(&Packet::new(op::DISCONNECT, vec![])).await;
        return Ok(());
    };
    for (.., progress) in &queue {
        progress.update(|e| {
            if !e.transfer.status.is_over() {
                (e.transfer.status, e.transfer.error) = (Status::Failed, Some(format!("{error:#}")));
            }
        });
    }
    Err(error)
}

async fn open(agent: &Rc<Agent>, device: &str) -> anyhow::Result<Obex> {
    let (sender, receiver) = oneshot::channel();
    {
        let mut expected = agent.transfers.expected.borrow_mut();
        ensure!(!expected.contains_key(device), "un envoi vers cet appareil se prépare déjà");
        expected.insert(device.to_owned(), sender);
    }
    let service = uuid::OBEX_PUSH.to_string();
    let opened = agent.bluez.call(device, bluez::DEVICE, "ConnectProfile", &service).await;
    let fd = match opened {
        // Le canal est remis avant que l'appel ne se termine.
        Ok(()) => timeout(Duration::from_secs(1), receiver).await.ok().and_then(Result::ok),
        Err(_) => None,
    };
    agent.transfers.expected.borrow_mut().remove(device);
    opened?;
    let mut link = Obex::new(fd.context("un transfert est déjà en cours avec cet appareil")?)?;
    link.connect().await?;
    Ok(link)
}

/// Répartit les canaux : ceux attendus par un envoi, et ceux ouverts par un appareil.
pub async fn serve(agent: Rc<Agent>, mut channels: mpsc::UnboundedReceiver<Channel>) {
    while let Some(Channel { device, fd }) = channels.recv().await {
        let expected = agent.transfers.expected.borrow_mut().remove(&device);
        if let Some(sender) = expected {
            let _ = sender.send(fd);
            continue;
        }
        let me = agent.clone();
        spawn_local(async move {
            if let Err(error) = receive(&me, &device, fd).await {
                eprintln!("réception de fichiers : {error:#}");
            }
        });
    }
}

async fn receive(agent: &Rc<Agent>, device: &str, fd: OwnedFd) -> anyhow::Result<()> {
    let mut link = Obex::new(fd)?;
    // Une réponse vaut pour toute la connexion : un lot de photos ne pose qu'une question.
    let mut allowed = false;
    loop {
        let packet = match link.read(false).await {
            Ok(packet) => packet,
            Err(_) => return Ok(()), // L'appareil a fini et raccroche sans le dire.
        };
        let code = match packet.code {
            op::CONNECT => {
                link.write(&Packet::connect(status::SUCCESS, obex::PREFERRED_PACKET)).await?;
                continue;
            }
            op::DISCONNECT => {
                link.write(&Packet::new(status::SUCCESS, vec![])).await?;
                return Ok(());
            }
            op::PUT | op::PUT_FINAL => {
                if !receive_file(agent, device, &mut link, packet, &mut allowed).await? {
                    return Ok(());
                }
                continue;
            }
            op::ABORT => status::SUCCESS,
            // Lecture de la carte de visite : rien à donner.
            op::GET | op::GET_FINAL => status::NOT_FOUND,
            _ => status::NOT_IMPLEMENTED,
        };
        link.write(&Packet::new(code, vec![])).await?;
    }
}

/// Reçoit un fichier. Rend faux si la connexion n'est plus utilisable.
async fn receive_file(
    agent: &Rc<Agent>,
    device: &str,
    link: &mut Obex,
    first: Packet,
    allowed: &mut bool,
) -> anyhow::Result<bool> {
    let name = obex::safe_file_name(first.name().unwrap_or_default());
    let size = first.length().unwrap_or(0);
    let progress = Progress::new(agent, true, device, &name, size.into());
    if !*allowed {
        let detail = if size > 0 { format!("{name} ({})", human_size(size.into())) } else { name.clone() };
        let prompt = Prompt {
            id: 0,
            kind: PromptKind::File,
            device: device.to_owned(),
            name: agent.device_name(device),
            code: None,
            entered: 0,
            detail: Some(detail),
        };
        // L'appareil peut renoncer avant la réponse.
        let answer = tokio::select! {
            answer = question_user(agent, prompt) => answer,
            () = gave_up(&link.stream) => None,
            () = progress.cancel.notified() => None,
        };
        *allowed = answer.is_some_and(|a| a.accept);
        if !*allowed {
            agent.prompts.close_file(device);
            agent.desktop.close_question();
            progress.end(Status::Cancelled, None);
            return link.write(&Packet::new(status::FORBIDDEN, vec![])).await.map(|()| true);
        }
    }
    let mut incoming = Incoming::create(&downloads(), &name).await;
    let result = match &mut incoming {
        Ok(incoming) => {
            let work = async {
                incoming.fill(link, first, size.into(), &progress).await?;
                let path = incoming.finish().await?;
                progress.update(|e| e.saved = Some(path));
                Ok(())
            };
            progress.unless_cancelled(work).await
        }
        Err(error) => {
            progress.end(Status::Failed, Some(format!("{error:#}")));
            Ok(false)
        }
    };
    match (result, incoming) {
        (Ok(true), _) => {
            let path = agent.transfers.saved(progress.id)?;
            let shown = path.file_name().map(OsStr::to_string_lossy).unwrap_or_default().into_owned();
            agent.desktop.received(&agent.device_name(device), &shown, path);
            link.write(&Packet::new(status::SUCCESS, vec![])).await.map(|()| true)
        }
        (result, incoming) => {
            if let Ok(incoming) = incoming {
                incoming.discard().await;
            }
            let _ = link.write(&Packet::new(status::FORBIDDEN, vec![])).await;
            result.map(|_| false)
        }
    }
}

/// Se termine quand l'appareil raccroche ou renonce : il n'a rien d'autre à dire tant qu'il attend une réponse.
async fn gave_up(stream: &UnixStream) {
    loop {
        if stream.readable().await.is_err() {
            return;
        }
        match stream.try_read(&mut [0]) {
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            _ => return,
        }
    }
}

/// Fichier en cours de réception, sous un nom provisoire jusqu'à ce qu'il soit complet.
struct Incoming {
    file: File,
    partial: PathBuf,
    dir: PathBuf,
    name: String,
}

impl Incoming {
    async fn create(dir: &Path, name: &str) -> anyhow::Result<Self> {
        tokio::fs::create_dir_all(dir).await.with_context(|| dir.display().to_string())?;
        for attempt in 0..100 {
            let partial = dir.join(format!(".{name}.{attempt}.part"));
            match File::create_new(&partial).await {
                Ok(file) => return Ok(Self { file, partial, dir: dir.to_owned(), name: name.to_owned() }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error).with_context(|| partial.display().to_string()),
            }
        }
        bail!("trop de réceptions inachevées de {name}")
    }

    /// Écrit le fichier. `announced` est la taille montrée à l'utilisateur, ou zéro si l'appareil n'en donne pas.
    async fn fill(
        &mut self,
        link: &mut Obex,
        first: Packet,
        announced: u64,
        progress: &Progress,
    ) -> anyhow::Result<()> {
        let (mut packet, mut done) = (first, 0);
        loop {
            let (data, _) = packet.body();
            done += data.len() as u64;
            ensure!(announced == 0 || done <= announced, "l'appareil envoie plus que la taille annoncée");
            self.file.write_all(&data).await.context("écriture")?;
            progress.advance(done);
            if packet.code == op::PUT_FINAL {
                self.file.flush().await.context("écriture")?;
                return Ok(());
            }
            packet = link.request(&Packet::new(status::CONTINUE, vec![])).await?;
            match packet.code {
                op::PUT | op::PUT_FINAL => {}
                op::ABORT => bail!("annulé par l'appareil"),
                _ => bail!("l'appareil a interrompu l'envoi"),
            }
        }
    }

    /// Donne au fichier son nom définitif, sans jamais en remplacer un autre.
    async fn finish(&self) -> anyhow::Result<PathBuf> {
        for attempt in 0..1000 {
            let path = self.dir.join(numbered(&self.name, attempt));
            // Un lien échoue si le nom existe, contrairement à un renommage.
            match tokio::fs::hard_link(&self.partial, &path).await {
                Ok(()) => {
                    tokio::fs::remove_file(&self.partial).await?;
                    return Ok(path);
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                // Système de fichiers sans liens, comme FAT.
                Err(_) if !tokio::fs::try_exists(&path).await.unwrap_or(true) => {
                    tokio::fs::rename(&self.partial, &path).await?;
                    return Ok(path);
                }
                Err(_) => {}
            }
        }
        bail!("trop de fichiers nommés {}", self.name)
    }

    async fn discard(self) {
        let _ = tokio::fs::remove_file(&self.partial).await;
    }
}

/// `photo.jpg`, puis `photo (1).jpg`, `photo (2).jpg`…
fn numbered(name: &str, attempt: u32) -> String {
    if attempt == 0 {
        return name.to_owned();
    }
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => format!("{stem} ({attempt}).{extension}"),
        _ => format!("{name} ({attempt})"),
    }
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["Kio", "Mio", "Gio", "Tio"];
    if bytes < 1024 {
        return format!("{bytes} o");
    }
    let (mut value, mut unit) = (bytes as f64 / 1024.0, 0);
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let text = if value < 10.0 { format!("{value:.1}") } else { format!("{value:.0}") };
    format!("{} {}", text.replace('.', ","), UNITS[unit])
}

/// Dossier de téléchargement de l'utilisateur, tel que le définit xdg-user-dirs.
fn downloads() -> PathBuf {
    let home = std::env::home_dir().unwrap_or_else(|| "/tmp".into());
    let config = std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
    let text = std::fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
    parse_downloads(&text, &home).unwrap_or_else(|| home.join("Downloads"))
}

fn parse_downloads(text: &str, home: &Path) -> Option<PathBuf> {
    let value = text.lines().find_map(|line| line.trim().strip_prefix("XDG_DOWNLOAD_DIR="))?.trim_matches('"');
    match value.strip_prefix("$HOME") {
        Some(rest) => Some(home.join(rest.trim_start_matches('/'))),
        None => Some(PathBuf::from(value)).filter(|p| p.is_absolute()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_numbered_before_the_extension() {
        assert_eq!(numbered("photo.jpg", 0), "photo.jpg");
        assert_eq!(numbered("photo.jpg", 2), "photo (2).jpg");
        assert_eq!(numbered("notes", 1), "notes (1)");
    }

    #[test]
    fn sizes_are_readable() {
        assert_eq!(human_size(900), "900 o");
        assert_eq!(human_size(1536), "1,5 Kio");
        assert_eq!(human_size(5 * 1024 * 1024 * 1024), "5,0 Gio");
        assert_eq!(human_size(1023 * 1024), "1,0 Mio");
    }

    #[test]
    fn the_download_folder_follows_the_user() {
        let home = Path::new("/home/x");
        let text = "# commentaire\nXDG_DOWNLOAD_DIR=\"$HOME/Téléchargements\"\n";
        assert_eq!(parse_downloads(text, home), Some(home.join("Téléchargements")));
        assert_eq!(parse_downloads("XDG_DOWNLOAD_DIR=\"/data/dl\"", home), Some("/data/dl".into()));
        assert_eq!(parse_downloads("", home), None);
    }

    #[tokio::test]
    async fn received_files_never_replace_others() {
        let dir = std::env::temp_dir().join(format!("hdg-bluetooth-test-{}", std::process::id()));
        for (content, expected) in [("un", "a.txt"), ("deux", "a (1).txt")] {
            let mut incoming = Incoming::create(&dir, "a.txt").await.unwrap();
            incoming.file.write_all(content.as_bytes()).await.unwrap();
            incoming.file.flush().await.unwrap();
            let path = incoming.finish().await.unwrap();
            assert_eq!(path, dir.join(expected));
            assert_eq!(std::fs::read_to_string(path).unwrap(), content);
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
