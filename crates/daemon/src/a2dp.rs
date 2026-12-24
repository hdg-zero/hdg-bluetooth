//! Audio A2DP : négocie les flux avec l'appareil et confie le canal ouvert à PipeWire.
//!
//! Le démon ne voit jamais le son : PipeWire encode et écrit directement dans la socket.

use crate::{
    bus::{CALL_TIMEOUT, Error, Properties, Result, path as object_path, value},
    device::{Bearer, Device},
    media::{ENDPOINT, LocalEndpoint, TRANSPORT},
    services::connection_error,
    sys::socket::{Hangup, Port, Security, Socket},
};
use hdg_bluetooth_proto::{
    AddrType,
    avdtp::{self, Assembler, Capabilities, Codec, Endpoint, Kind, Message, Role, Signal, error as code},
    uuid,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    os::fd::OwnedFd,
    rc::Rc,
    time::Duration,
};
use tokio::{
    sync::{Mutex, Notify, mpsc, oneshot},
    time::timeout,
};
use zbus::{Fd, OwnedObjectPath, OwnedVariant};

/// Taille des paquets audio reçus : cinq trames radio EDR3.
pub const MEDIA_MTU: u16 = 1005;
const SIGNAL_MTU: usize = 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// Réponse à une commande AVDTP. La norme demande 4 secondes ; certains casques en prennent davantage.
const REPLY_TIMEOUT: Duration = Duration::from_secs(6);
/// Ouverture du canal audio par l'appareil après `Open`.
const MEDIA_TIMEOUT: Duration = Duration::from_secs(10);

/// Codec proposé par l'appareil.
struct RemoteEndpoint {
    path: String,
    seid: u8,
    role: Role,
    capabilities: Capabilities,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Configured,
    Open,
    Streaming,
}

/// Flux configuré, avec son objet `MediaTransport1`.
struct Stream {
    path: String,
    local: Rc<LocalEndpoint>,
    /// Identifiant du point de terminaison distant.
    seid: u8,
    delay_reporting: bool,
    state: Cell<State>,
    media: RefCell<Option<Media>>,
    /// Client D-Bus qui tient la socket.
    owner: RefCell<Option<String>>,
}

/// Canal audio.
struct Media {
    fd: OwnedFd,
    imtu: u16,
    omtu: u16,
}

pub struct Session {
    device: Rc<Device>,
    signal: Socket,
    mtu: usize,
    label: Cell<u8>,
    replies: RefCell<HashMap<u8, oneshot::Sender<Message>>>,
    remotes: RefCell<Vec<RemoteEndpoint>>,
    stream: RefCell<Option<Rc<Stream>>>,
    /// Une négociation à la fois.
    procedure: Mutex<()>,
    media_ready: Notify,
    closed: Cell<bool>,
}

/// Échec d'une commande AVDTP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// Refus de l'appareil et son code d'erreur.
    Rejected(u8),
    Unsupported,
    Lost,
}

impl From<Fault> for Error {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Rejected(code) => Self::failed(format!("refusé par l'appareil (code AVDTP {code:#04x})")),
            Fault::Unsupported => Self::not_supported("commande inconnue de l'appareil"),
            Fault::Lost => Self::connection_failed("l'appareil ne répond plus"),
        }
    }
}

/// Cette machine et l'appareil peuvent-ils échanger du son ?
pub fn is_available(device: &Device) -> bool {
    let endpoints = &device.adapter.endpoints;
    device.has_service(uuid::AUDIO_SINK) && endpoints.has(Role::Source)
        || device.has_service(uuid::AUDIO_SOURCE) && endpoints.has(Role::Sink)
}

/// Ouvre un flux, sauf s'il en existe déjà un.
pub async fn connect(device: &Rc<Device>) -> Result<()> {
    let current = || device.sessions.audio.borrow().clone();
    let session = match current() {
        Some(session) => session,
        None => {
            let peer = (device.addr(), AddrType::BrEdr);
            let open = Socket::l2cap(device.adapter.addr, peer, Port::Psm(avdtp::PSM), Security::Medium, None);
            let result = timeout(CONNECT_TIMEOUT, open).await.unwrap_or_else(|e| Err(e.into()));
            let socket = result.map_err(|e| connection_error(&e))?;
            // L'appareil a pu ouvrir sa propre session entre-temps : elle a la priorité.
            match current() {
                Some(session) => session,
                None => Session::start(device, socket),
            }
        }
    };
    session.ensure_stream().await
}

/// Session ouverte par l'appareil.
pub fn accept(device: &Rc<Device>, socket: Socket) {
    if device.sessions.audio.borrow().is_none() {
        Session::start(device, socket);
    }
}

/// Rattache le canal audio au flux qui l'attend ; rend la socket s'il s'agit d'une nouvelle session.
pub fn attach_media(device: &Device, socket: Socket) -> Option<Socket> {
    let session = device.sessions.audio.borrow().clone();
    let Some(session) = session else { return Some(socket) };
    let stream = session.stream.borrow().clone();
    match stream {
        Some(stream) if stream.media.borrow().is_none() && stream.state.get() != State::Configured => {
            session.set_media(&stream, socket);
        }
        _ => tracing::debug!(addr = %device.addr(), "canal audio inattendu"),
    }
    None
}

/// Volume choisi sur la machine.
pub async fn set_volume(device: &Device, volume: u8) -> Result<()> {
    let remote = device.sessions.remote.borrow().clone();
    let remote = remote.ok_or_else(|| Error::not_supported("l'appareil ne règle pas le volume"))?;
    remote.set_volume(volume).await
}

/// Volume choisi sur l'appareil.
pub fn volume_changed(device: &Device, volume: u8) {
    let session = device.sessions.audio.borrow().clone();
    if let Some(session) = session {
        session.publish_volume(volume);
    }
}

/// L'appareil reçoit-il du son en ce moment ?
pub fn is_streaming(device: &Device) -> bool {
    let session = device.sessions.audio.borrow().clone();
    session.is_some_and(|s| s.stream.borrow().as_ref().is_some_and(|s| s.state.get() == State::Streaming))
}

/// Rôle de la machine dans le flux ouvert.
pub fn local_role(device: &Device) -> Option<Role> {
    let session = device.sessions.audio.borrow().clone();
    session.and_then(|s| s.stream.borrow().as_ref().map(|s| s.local.role))
}

impl Session {
    fn start(device: &Rc<Device>, signal: Socket) -> Rc<Self> {
        let mtu = signal.l2cap_mtu().map_or(48, |(_, omtu)| usize::from(omtu));
        let session = Rc::new(Self {
            device: device.clone(),
            signal,
            mtu,
            label: Cell::default(),
            replies: RefCell::default(),
            remotes: RefCell::default(),
            stream: RefCell::default(),
            procedure: Mutex::default(),
            media_ready: Notify::new(),
            closed: Cell::default(),
        });
        *device.sessions.audio.borrow_mut() = Some(session.clone());
        let (commands, mut queue) = mpsc::unbounded_channel();
        let me = session.clone();
        device.tasks.spawn(async move {
            // Répondre à une commande peut demander un aller-retour avec PipeWire : la lecture continue pendant ce
            // temps, sinon une réponse de l'appareil resterait bloquée derrière sa propre commande.
            tokio::select! {
                () = me.read(commands) => {}
                () = async {
                    while let Some(command) = queue.recv().await {
                        let reply = me.answer(&command).await;
                        me.send(&reply).await;
                        me.after(&command, &reply);
                    }
                } => {}
            }
            me.close();
        });
        session
    }

    /// Ferme la session et ses flux. Sans effet la seconde fois.
    pub fn close(&self) {
        if self.closed.replace(true) {
            return;
        }
        self.drop_stream();
        let bus = &self.device.adapter.daemon.bus;
        for remote in self.remotes.take() {
            bus.remove(&remote.path);
        }
        self.replies.borrow_mut().clear();
        self.signal.shutdown();
        self.device.sessions.audio.borrow_mut().take_if(|s| std::ptr::eq(s.as_ref(), self));
    }

    async fn read(&self, commands: mpsc::UnboundedSender<Message>) {
        let mut assembler = Assembler::default();
        while let Ok(packet) = self.signal.recv(SIGNAL_MTU).await {
            match assembler.push(&packet) {
                Ok(Some(message)) if message.kind == Kind::Command => {
                    let _ = commands.send(message);
                }
                Ok(Some(message)) => {
                    if let Some(sender) = self.replies.borrow_mut().remove(&message.label) {
                        let _ = sender.send(message);
                    }
                }
                Ok(None) => {}
                Err(error) => tracing::debug!(addr = %self.device.addr(), %error, "AVDTP"),
            }
        }
    }

    async fn send(&self, message: &Message) {
        for packet in message.encode(self.mtu) {
            if let Err(error) = self.signal.send(&packet).await {
                return tracing::debug!(addr = %self.device.addr(), %error, "AVDTP");
            }
        }
    }

    async fn request(&self, signal: Signal, payload: Vec<u8>) -> Result<Vec<u8>, Fault> {
        let label = self.label.get();
        self.label.set((label + 1) % 16);
        let (sender, receiver) = oneshot::channel();
        self.replies.borrow_mut().insert(label, sender);
        self.send(&Message::command(label, signal, payload)).await;
        let reply = timeout(REPLY_TIMEOUT, receiver).await;
        self.replies.borrow_mut().remove(&label);
        let Ok(Ok(reply)) = reply else {
            tracing::debug!(addr = %self.device.addr(), ?signal, "commande AVDTP sans réponse");
            return Err(Fault::Lost);
        };
        match reply.kind {
            Kind::Accept if reply.signal() == Some(signal) => Ok(reply.payload),
            // Le code d'erreur est toujours le dernier octet, après une éventuelle catégorie ou un identifiant.
            Kind::Reject => Err(Fault::Rejected(reply.payload.last().copied().unwrap_or(0))),
            _ => Err(Fault::Unsupported),
        }
    }

    /// Lit les codecs de l'appareil et les publie.
    async fn discover(&self) -> Result<(), Fault> {
        if !self.remotes.borrow().is_empty() {
            return Ok(());
        }
        let list = self.request(Signal::Discover, Vec::new()).await?;
        let mut remotes = Vec::new();
        for endpoint in avdtp::parse_endpoints(&list).into_iter().filter(|e| e.audio) {
            let seid = vec![endpoint.seid << 2];
            let reply = match self.request(Signal::GetAllCapabilities, seid.clone()).await {
                // Appareils antérieurs à AVDTP 1.3.
                Err(Fault::Unsupported | Fault::Rejected(_)) => self.request(Signal::GetCapabilities, seid).await,
                reply => reply,
            };
            let capabilities = match reply {
                Ok(data) => Capabilities::parse(&data).unwrap_or_default(),
                Err(Fault::Lost) => return Err(Fault::Lost),
                Err(_) => continue,
            };
            let path = format!("{}/sep{}", self.device.path, endpoint.seid);
            let Endpoint { seid, role, .. } = endpoint;
            remotes.push(RemoteEndpoint { path, seid, role, capabilities });
        }
        let bus = &self.device.adapter.daemon.bus;
        for remote in &remotes {
            let Some(codec) = &remote.capabilities.codec else { continue };
            let service = if remote.role == Role::Sink { uuid::AUDIO_SINK } else { uuid::AUDIO_SOURCE };
            let properties = Properties::from([
                ("UUID", value(service.to_string())),
                ("Codec", value(codec.kind)),
                ("Capabilities", value(codec.info.clone())),
                ("Device", value(self.device.object_path())),
                ("DelayReporting", value(remote.capabilities.delay_reporting)),
            ]);
            bus.add(&remote.path, ENDPOINT, properties);
        }
        *self.remotes.borrow_mut() = remotes;
        Ok(())
    }

    async fn ensure_stream(self: &Rc<Self>) -> Result<()> {
        let _turn = self.procedure.lock().await;
        let discovered = self.discover().await;
        if self.stream.borrow().is_some() {
            // L'appareil a déjà configuré le flux. Connaître ses codecs permet encore d'en changer.
            return Ok(());
        }
        discovered?;
        let mut failure = Error::not_available("aucun codec commun");
        for local in self.device.adapter.endpoints.list() {
            let Some((seid, theirs)) = self.matching(&local) else { continue };
            let config = match self.select(&local, &theirs).await {
                Ok(config) => config,
                Err(error) => {
                    tracing::debug!(addr = %self.device.addr(), %error, "codec refusé par PipeWire");
                    continue;
                }
            };
            match self.open(local, seid, config).await {
                Ok(()) => return Ok(()),
                Err(error) => {
                    tracing::info!(addr = %self.device.addr(), %error, "flux refusé");
                    failure = error;
                    if self.closed.get() {
                        break;
                    }
                }
            }
        }
        Err(failure)
    }

    /// Point de terminaison distant compatible avec un codec local.
    fn matching(&self, local: &LocalEndpoint) -> Option<(u8, Codec)> {
        self.remotes.borrow().iter().filter(|r| r.role != local.role).find_map(|r| {
            let codec = r.capabilities.codec.as_ref()?;
            codec.same_format(&local.codec).then(|| (r.seid, codec.clone()))
        })
    }

    /// Demande à PipeWire les paramètres à utiliser.
    async fn select(&self, local: &LocalEndpoint, theirs: &Codec) -> Result<Vec<u8>> {
        let bus = &self.device.adapter.daemon.bus;
        let reply = bus.call(CALL_TIMEOUT, &local.target, ENDPOINT, "SelectConfiguration", &theirs.info).await;
        reply.and_then(|m| m.body().deserialize()).map_err(|error| Error::failed(error.to_string()))
    }

    fn supports_delay(&self, seid: u8) -> bool {
        self.remotes.borrow().iter().any(|r| r.seid == seid && r.capabilities.delay_reporting)
    }

    /// Configure et ouvre un flux de bout en bout.
    async fn open(self: &Rc<Self>, local: Rc<LocalEndpoint>, seid: u8, config: Vec<u8>) -> Result<()> {
        let codec = Codec { kind: local.codec.kind, info: config };
        let delay = local.delay_reporting && self.supports_delay(seid);
        let mut payload = vec![seid << 2, local.seid << 2];
        payload.extend(Capabilities::new(codec.clone(), delay).encode(true));
        self.request(Signal::SetConfiguration, payload).await?;
        let stream = self.new_stream(local, seid, delay);
        *self.stream.borrow_mut() = Some(stream.clone());
        let result = async {
            self.request(Signal::Open, vec![seid << 2]).await?;
            stream.state.set(State::Open);
            let peer = (self.device.addr(), AddrType::BrEdr);
            let open =
                Socket::l2cap(self.device.adapter.addr, peer, Port::Psm(avdtp::PSM), Security::Medium, Some(MEDIA_MTU));
            let result = timeout(CONNECT_TIMEOUT, open).await.unwrap_or_else(|e| Err(e.into()));
            self.set_media(&stream, result.map_err(|e| connection_error(&e))?);
            self.announce(&stream, &codec).await
        }
        .await;
        if result.is_err() {
            self.drop_stream();
            let _ = self.request(Signal::Abort, vec![seid << 2]).await;
        }
        result
    }

    fn new_stream(&self, local: Rc<LocalEndpoint>, seid: u8, delay_reporting: bool) -> Rc<Stream> {
        thread_local!(static NEXT: Cell<u32> = const { Cell::new(0) });
        let number = NEXT.replace(NEXT.get().wrapping_add(1));
        Rc::new(Stream {
            path: format!("{}/fd{number}", self.device.path),
            local,
            seid,
            delay_reporting,
            state: Cell::new(State::Configured),
            media: RefCell::default(),
            owner: RefCell::default(),
        })
    }

    /// Publie le transport et le remet à PipeWire.
    async fn announce(&self, stream: &Stream, codec: &Codec) -> Result<()> {
        let bus = &self.device.adapter.daemon.bus;
        let mut properties = Properties::from([
            ("Device", value(self.device.object_path())),
            ("UUID", value(stream.local.uuid().to_string())),
            ("Codec", value(codec.kind)),
            ("Configuration", value(codec.info.clone())),
            ("State", value("idle")),
        ]);
        if stream.delay_reporting {
            properties.insert("Delay", value(0u16));
        }
        let remote = self.remotes.borrow().iter().find(|r| r.seid == stream.seid).map(|r| r.path.clone());
        if let Some(remote) = remote {
            properties.insert("Endpoint", value(object_path(&remote)));
        }
        let volume = self.device.sessions.remote.borrow().as_ref().and_then(|r| r.volume());
        if let Some(volume) = volume {
            properties.insert("Volume", value(u16::from(volume)));
        }
        bus.add(&stream.path, TRANSPORT, properties.clone());
        let body: (OwnedObjectPath, HashMap<&str, OwnedVariant>) =
            (object_path(&stream.path), properties.into_iter().collect());
        let reply = bus.call(CALL_TIMEOUT, &stream.local.target, ENDPOINT, "SetConfiguration", &body).await;
        reply.map_err(|error| Error::failed(format!("PipeWire a refusé le flux : {error}")))?;
        tracing::info!(addr = %self.device.addr(), codec = codec.kind, transport = stream.path, "flux audio prêt");
        Ok(())
    }

    fn set_media(self: &Rc<Self>, stream: &Rc<Stream>, socket: Socket) {
        let (imtu, omtu) = socket.l2cap_mtu().unwrap_or((MEDIA_MTU, 672));
        let (fd, hangup) = match socket.into_parts() {
            Ok(parts) => parts,
            Err(error) => return tracing::error!(%error, "canal audio inutilisable"),
        };
        *stream.media.borrow_mut() = Some(Media { fd, imtu, omtu });
        self.media_ready.notify_waiters();
        // En réception, chaque paquet de son réveillerait le démon : la fermeture est alors signalée par `Close`.
        if stream.local.role == Role::Source {
            self.watch(stream, hangup);
        }
    }

    fn watch(self: &Rc<Self>, stream: &Rc<Stream>, hangup: Hangup) {
        let (me, stream) = (self.clone(), Rc::downgrade(stream));
        self.device.tasks.spawn(async move {
            hangup.wait().await;
            let current = me.stream.borrow().clone();
            if let (Some(stream), Some(current)) = (stream.upgrade(), current)
                && Rc::ptr_eq(&stream, &current)
            {
                tracing::info!(addr = %me.device.addr(), "canal audio fermé");
                me.drop_stream();
            }
        });
    }

    /// Oublie le flux : l'objet disparaît et PipeWire est prévenu.
    fn drop_stream(&self) {
        let stream = self.stream.borrow_mut().take();
        let Some(stream) = stream else { return };
        let daemon = self.device.adapter.daemon.clone();
        if daemon.bus.has(&stream.path, TRANSPORT) {
            daemon.bus.remove(&stream.path);
            let (target, path) = (stream.local.target.clone(), object_path(&stream.path));
            let me = daemon.clone();
            daemon.spawn(async move {
                // PipeWire libère le transport dès sa disparition : cet appel ne fait que confirmer.
                let _ = me.bus.call(CALL_TIMEOUT, &target, ENDPOINT, "ClearConfiguration", &path).await;
            });
        }
        if let Some(media) = stream.media.take() {
            Socket::shutdown_fd(&media.fd);
        }
        self.notify_playback();
    }

    pub fn drop_stream_if(self: &Rc<Self>, matches: impl Fn(&LocalEndpoint) -> bool) {
        let stream = self.stream.borrow().clone();
        let Some(stream) = stream.filter(|s| matches(&s.local)) else { return };
        self.drop_stream();
        let me = self.clone();
        self.device.tasks.spawn(async move { drop(me.request(Signal::Close, vec![stream.seid << 2]).await) });
    }

    /// Change de codec à la demande de PipeWire.
    pub async fn reconfigure(self: &Rc<Self>, remote: &str, local: Rc<LocalEndpoint>, config: Vec<u8>) -> Result<()> {
        let _turn = self.procedure.lock().await;
        let found = self.remotes.borrow().iter().find(|r| r.path == remote).map(|r| (r.seid, r.role));
        let (seid, role) = found.ok_or_else(|| Error::unknown_object("codec distant inconnu"))?;
        if role == local.role {
            return Err(Error::invalid_arguments("deux extrémités de même sens"));
        }
        let current = self.stream.borrow().clone();
        if let Some(current) = current {
            // `Close` ferme le flux sans couper la session ; un appareil qui le refuse accepte `Abort`.
            if self.request(Signal::Close, vec![current.seid << 2]).await.is_err() {
                self.request(Signal::Abort, vec![current.seid << 2]).await?;
            }
            self.drop_stream();
        }
        self.open(local, seid, config).await
    }

    fn stream_at(&self, path: &str) -> Result<Rc<Stream>> {
        let stream = self.stream.borrow().clone().filter(|s| s.path == path);
        stream.ok_or_else(|| Error::unknown_object("transport inconnu"))
    }

    fn set_state(&self, stream: &Stream, state: State) {
        stream.state.set(state);
        let text = match (state, stream.owner.borrow().is_some()) {
            (State::Streaming, true) => "active",
            (State::Streaming, false) => "pending",
            _ => "idle",
        };
        self.device.adapter.daemon.bus.set(&stream.path, TRANSPORT, "State", text);
        self.notify_playback();
    }

    fn notify_playback(&self) {
        let remote = self.device.sessions.remote.borrow().clone();
        if let Some(remote) = remote {
            remote.player_changed();
        }
    }

    /// Démarre le flux et rend sa socket.
    pub async fn acquire(&self, path: &str, client: &str, pending_only: bool) -> Result<(Fd<'static>, u16, u16)> {
        let _turn = self.procedure.lock().await;
        let stream = self.stream_at(path)?;
        if stream.owner.borrow().is_some() {
            return Err(Error::not_authorized("transport déjà utilisé"));
        }
        if pending_only && stream.state.get() != State::Streaming {
            return Err(Error::not_available("l'appareil n'a pas démarré le flux"));
        }
        if stream.state.get() == State::Open {
            match self.request(Signal::Start, vec![stream.seid << 2]).await {
                // L'appareil a démarré le flux au même moment.
                Err(Fault::Rejected(code::BAD_STATE)) if stream.state.get() == State::Streaming => {}
                result => drop(result?),
            }
        }
        // Le flux a pu être fermé pendant l'attente.
        let stream = self.stream_at(path)?;
        let (fd, imtu, omtu) = {
            let media = stream.media.borrow();
            let media = media.as_ref().ok_or_else(|| Error::not_available("canal audio non ouvert"))?;
            let fd = media.fd.try_clone().map_err(|error| Error::failed(error.to_string()))?;
            (fd, media.imtu, media.omtu)
        };
        *stream.owner.borrow_mut() = Some(client.to_owned());
        self.set_state(&stream, State::Streaming);
        Ok((fd.into(), imtu, omtu))
    }

    /// PipeWire n'a plus rien à jouer.
    pub async fn release(&self, path: &str, client: &str) -> Result<()> {
        let _turn = self.procedure.lock().await;
        let stream = self.stream_at(path)?;
        if stream.owner.borrow().as_deref() != Some(client) {
            return Err(Error::not_authorized("transport non détenu"));
        }
        *stream.owner.borrow_mut() = None;
        if stream.state.get() == State::Streaming {
            // Quand l'appareil émet, c'est lui qui décide de s'arrêter.
            if stream.local.role == Role::Sink {
                self.set_state(&stream, State::Streaming);
                return Ok(());
            }
            if let Err(fault) = self.request(Signal::Suspend, vec![stream.seid << 2]).await {
                tracing::debug!(addr = %self.device.addr(), ?fault, "pause refusée");
            }
        }
        self.set_state(&stream, State::Open);
        Ok(())
    }

    /// Retard de lecture mesuré par PipeWire, en dixièmes de milliseconde.
    pub async fn report_delay(&self, delay: u16) -> Result<()> {
        let stream = self.stream.borrow().clone().ok_or_else(|| Error::not_available("aucun flux"))?;
        if !stream.delay_reporting || stream.local.role != Role::Sink {
            return Err(Error::not_supported("retard non négocié"));
        }
        let [high, low] = delay.to_be_bytes();
        self.request(Signal::DelayReport, vec![stream.seid << 2, high, low]).await?;
        self.device.adapter.daemon.bus.set(&stream.path, TRANSPORT, "Delay", delay);
        Ok(())
    }

    fn publish_volume(&self, volume: u8) {
        if let Some(stream) = self.stream.borrow().as_ref() {
            self.device.adapter.daemon.bus.set(&stream.path, TRANSPORT, "Volume", u16::from(volume));
        }
    }

    /// Flux désigné par une commande de l'appareil, qui emploie notre identifiant.
    fn addressed(&self, payload: &[u8]) -> Option<Rc<Stream>> {
        let seid = payload.first()? >> 2;
        self.stream.borrow().clone().filter(|s| s.local.seid == seid)
    }

    async fn answer(self: &Rc<Self>, command: &Message) -> Message {
        let Some(signal) = command.signal() else { return command.general_reject() };
        let payload = command.payload.as_slice();
        let endpoints = &self.device.adapter.endpoints;
        let refuse = |code: u8| command.reject(vec![code]);
        // `Start` et `Suspend` répètent l'identifiant fautif avant le code.
        let refuse_stream = |code: u8| command.reject(vec![payload.first().copied().unwrap_or(0), code]);
        match signal {
            Signal::Discover => {
                let used = self.stream.borrow().as_ref().map(|s| s.local.seid);
                let list: Vec<Endpoint> = endpoints
                    .list()
                    .iter()
                    .map(|e| Endpoint { seid: e.seid, in_use: used == Some(e.seid), audio: true, role: e.role })
                    .collect();
                if list.is_empty() { refuse(code::BAD_STATE) } else { command.accept(avdtp::encode_endpoints(&list)) }
            }
            Signal::GetCapabilities | Signal::GetAllCapabilities => {
                match payload.first().and_then(|b| endpoints.by_seid(b >> 2)) {
                    Some(e) => {
                        let capabilities = Capabilities::new(e.codec.clone(), e.delay_reporting);
                        command.accept(capabilities.encode(signal == Signal::GetAllCapabilities))
                    }
                    None => refuse(code::BAD_ACP_SEID),
                }
            }
            Signal::SetConfiguration => match self.accept_configuration(payload).await {
                Ok(()) => command.accept(Vec::new()),
                Err(code) => command.reject(vec![0, code]),
            },
            Signal::Open => match self.addressed(payload) {
                Some(stream) if stream.state.get() == State::Configured => {
                    stream.state.set(State::Open);
                    command.accept(Vec::new())
                }
                Some(_) => refuse(code::BAD_STATE),
                None => refuse(code::BAD_ACP_SEID),
            },
            Signal::Start => match self.addressed(payload) {
                Some(stream) if stream.state.get() != State::Configured && self.has_media(&stream).await => {
                    command.accept(Vec::new())
                }
                Some(_) => refuse_stream(code::BAD_STATE),
                None => refuse_stream(code::BAD_ACP_SEID),
            },
            Signal::Suspend => match self.addressed(payload) {
                Some(stream) if stream.state.get() == State::Streaming => command.accept(Vec::new()),
                Some(_) => refuse_stream(code::BAD_STATE),
                None => refuse_stream(code::BAD_ACP_SEID),
            },
            Signal::Close | Signal::Abort => match self.addressed(payload) {
                Some(_) => command.accept(Vec::new()),
                None => refuse(code::BAD_ACP_SEID),
            },
            Signal::DelayReport => match (self.addressed(payload), payload) {
                (Some(stream), [_, high, low]) => {
                    let delay = u16::from_be_bytes([*high, *low]);
                    self.device.adapter.daemon.bus.set(&stream.path, TRANSPORT, "Delay", delay);
                    command.accept(Vec::new())
                }
                (Some(_), _) => refuse(code::BAD_LENGTH),
                (None, _) => refuse(code::BAD_ACP_SEID),
            },
            Signal::GetConfiguration | Signal::Reconfigure | Signal::SecurityControl => {
                refuse(code::NOT_SUPPORTED_COMMAND)
            }
        }
    }

    /// Effets d'une commande, une fois la réponse envoyée.
    fn after(&self, command: &Message, reply: &Message) {
        if reply.kind != Kind::Accept {
            return;
        }
        let Some(stream) = self.addressed(&command.payload) else { return };
        match command.signal() {
            Some(Signal::Start) => self.set_state(&stream, State::Streaming),
            Some(Signal::Suspend) => {
                stream.owner.borrow_mut().take();
                self.set_state(&stream, State::Open);
            }
            Some(Signal::Close | Signal::Abort) => self.drop_stream(),
            _ => {}
        }
    }

    /// Attend le canal audio que l'appareil ouvre juste après `Open`.
    async fn has_media(&self, stream: &Stream) -> bool {
        let ready = async {
            while stream.media.borrow().is_none() {
                let notified = self.media_ready.notified();
                if stream.media.borrow().is_none() {
                    notified.await;
                }
            }
        };
        timeout(MEDIA_TIMEOUT, ready).await.is_ok()
    }

    /// L'appareil choisit le codec ; PipeWire doit l'accepter.
    async fn accept_configuration(self: &Rc<Self>, payload: &[u8]) -> Result<(), u8> {
        let [acceptor, initiator, categories @ ..] = payload else { return Err(code::BAD_LENGTH) };
        if self.stream.borrow().is_some() || self.procedure.try_lock().is_err() {
            return Err(code::SEP_IN_USE);
        }
        let local = self.device.adapter.endpoints.by_seid(acceptor >> 2).ok_or(code::BAD_ACP_SEID)?;
        let config = Capabilities::parse(categories).map_err(|_| code::BAD_LENGTH)?;
        let codec = config.codec.filter(|c| c.same_format(&local.codec)).ok_or(code::UNSUPPORTED_CONFIGURATION)?;
        let stream = self.new_stream(local, initiator >> 2, config.delay_reporting);
        *self.stream.borrow_mut() = Some(stream.clone());
        if let Err(error) = self.announce(&stream, &codec).await {
            tracing::info!(addr = %self.device.addr(), %error, "configuration refusée");
            self.drop_stream();
            return Err(code::UNSUPPORTED_CONFIGURATION);
        }
        self.device.set_resolved(self.device.is_up(Bearer::BrEdr));
        Ok(())
    }
}
