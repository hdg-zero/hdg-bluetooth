//! Télécommande AVRCP : touches des casques, volume synchronisé et morceau en cours.

use crate::{
    a2dp,
    bus::{Error, Result},
    device::Device,
    sys::{
        socket::{Port, Security, Socket},
        uinput::Remote,
    },
};
use hdg_bluetooth_proto::{
    AddrType,
    avctp::{self, Assembler, Body, Ctype, Frame, Incoming, error as code, event, pdu},
    avdtp::Role,
    uuid,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    io,
    rc::Rc,
    time::Duration,
};
use tokio::{sync::oneshot, time::timeout};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REPLY_TIMEOUT: Duration = Duration::from_secs(3);
const PACKET: usize = 1024;
/// Longueur maximale d'un champ texte, pour qu'une réponse tienne dans un paquet.
const MAX_TEXT: usize = 100;
/// Durée ou position inconnue.
const UNKNOWN: u32 = 0xFFFF_FFFF;

pub struct Session {
    device: Rc<Device>,
    socket: Socket,
    label: Cell<u8>,
    replies: RefCell<HashMap<u8, oneshot::Sender<Frame>>>,
    /// Volume de l'appareil, connu s'il sait le régler.
    volume: Cell<Option<u8>>,
    /// Notifications que l'appareil attend, par événement.
    registered: RefCell<HashMap<u8, Frame>>,
    status: Cell<u8>,
    keys: RefCell<Option<Remote>>,
}

pub async fn connect(device: &Rc<Device>) -> io::Result<()> {
    let known = [uuid::AVRCP, uuid::AVRCP_TARGET, uuid::AVRCP_CONTROLLER].iter().any(|u| device.has_service(*u));
    if !known || device.sessions.remote.borrow().is_some() {
        return Ok(());
    }
    let peer = (device.addr(), AddrType::BrEdr);
    let open = Socket::l2cap(device.adapter.addr, peer, Port::Psm(avctp::PSM), Security::Medium, None);
    let socket = timeout(CONNECT_TIMEOUT, open).await??;
    accept(device, socket);
    Ok(())
}

pub fn accept(device: &Rc<Device>, socket: Socket) {
    if device.sessions.remote.borrow().is_some() {
        return;
    }
    let session = Rc::new(Session {
        device: device.clone(),
        socket,
        label: Cell::default(),
        replies: RefCell::default(),
        volume: Cell::default(),
        registered: RefCell::default(),
        status: Cell::default(),
        keys: RefCell::default(),
    });
    session.status.set(session.play_status());
    *device.sessions.remote.borrow_mut() = Some(session.clone());
    tracing::debug!(addr = %device.addr(), "télécommande connectée");
    let me = session.clone();
    device.tasks.spawn(async move {
        if me.device.has_service(uuid::AUDIO_SINK) {
            me.follow_volume().await;
        }
    });
    device.tasks.spawn(async move {
        session.read().await;
        session.close();
    });
}

impl Session {
    pub fn volume(&self) -> Option<u8> {
        self.volume.get()
    }

    pub fn close(&self) {
        self.socket.shutdown();
        self.replies.borrow_mut().clear();
        self.device.sessions.remote.borrow_mut().take_if(|s| std::ptr::eq(s.as_ref(), self));
    }

    async fn read(self: &Rc<Self>) {
        let mut assembler = Assembler::default();
        while let Ok(packet) = self.socket.recv(PACKET).await {
            match assembler.push(&packet) {
                Ok(Incoming::Frame(frame)) if frame.response => self.on_response(frame),
                Ok(Incoming::Frame(frame)) => {
                    let reply = self.answer(&frame);
                    self.send(&reply).await;
                }
                Ok(Incoming::WrongProfile(reply)) => drop(self.socket.send(&reply).await),
                Ok(Incoming::Partial) => {}
                Err(error) => tracing::debug!(addr = %self.device.addr(), %error, "AVRCP"),
            }
        }
    }

    async fn send(&self, frame: &Frame) {
        if let Err(error) = self.socket.send(&frame.encode()).await {
            tracing::debug!(addr = %self.device.addr(), %error, "AVRCP");
        }
    }

    /// Envoi sans attente, depuis une fonction synchrone.
    fn post(self: &Rc<Self>, frame: Frame) {
        let me = self.clone();
        self.device.tasks.spawn(async move { me.send(&frame).await });
    }

    fn next_label(&self) -> u8 {
        self.label.replace((self.label.get() + 1) % 16)
    }

    async fn request(&self, ctype: Ctype, pdu: u8, params: Vec<u8>) -> Option<Frame> {
        let label = self.next_label();
        let (sender, receiver) = oneshot::channel();
        self.replies.borrow_mut().insert(label, sender);
        self.send(&Frame::command(label, ctype, pdu, params)).await;
        let reply = timeout(REPLY_TIMEOUT, receiver).await;
        self.replies.borrow_mut().remove(&label);
        reply.ok()?.ok()
    }

    /// S'abonne au volume de l'appareil, s'il le propose.
    async fn follow_volume(self: &Rc<Self>) {
        const EVENTS: u8 = 3;
        let reply = self.request(Ctype::Status, pdu::GET_CAPABILITIES, vec![EVENTS]).await;
        if let Some(Frame { ctype: Ctype::Stable, body: Body::Avrcp { params, .. }, .. }) = reply
            && let [EVENTS, _, events @ ..] = params.as_slice()
            && events.contains(&event::VOLUME_CHANGED)
        {
            self.register_volume();
        }
    }

    fn register_volume(self: &Rc<Self>) {
        let params = vec![event::VOLUME_CHANGED, 0, 0, 0, 0];
        self.post(Frame::command(self.next_label(), Ctype::Notify, pdu::REGISTER_NOTIFICATION, params));
    }

    fn on_response(self: &Rc<Self>, frame: Frame) {
        if let Body::Avrcp { pdu: pdu::REGISTER_NOTIFICATION, params } = &frame.body {
            if let [event::VOLUME_CHANGED, volume, ..] = *params.as_slice()
                && matches!(frame.ctype, Ctype::Interim | Ctype::Changed)
            {
                self.note_volume(volume & 0x7F);
                // Un abonnement ne sert qu'une fois.
                if frame.ctype == Ctype::Changed {
                    self.register_volume();
                }
            }
            return;
        }
        if let Some(sender) = self.replies.borrow_mut().remove(&frame.label) {
            let _ = sender.send(frame);
        }
    }

    fn note_volume(&self, volume: u8) {
        self.volume.set(Some(volume));
        a2dp::volume_changed(&self.device, volume);
    }

    /// Volume choisi sur la machine.
    pub async fn set_volume(self: &Rc<Self>, volume: u8) -> Result<()> {
        if a2dp::local_role(&self.device) == Some(Role::Sink) {
            // La machine reçoit le son : c'est son propre volume, que l'appareil affiche.
            self.note_volume(volume);
            self.notify(event::VOLUME_CHANGED, &[volume]);
            return Ok(());
        }
        if self.volume.get().is_none() {
            return Err(Error::not_supported("l'appareil ne règle pas le volume"));
        }
        let reply = self.request(Ctype::Control, pdu::SET_ABSOLUTE_VOLUME, vec![volume]).await;
        match reply {
            Some(Frame { ctype: Ctype::Accepted, body: Body::Avrcp { params, .. }, .. }) => {
                // L'appareil arrondit parfois à ses propres paliers.
                self.note_volume(params.first().map_or(volume, |v| v & 0x7F));
                Ok(())
            }
            _ => Err(Error::failed("volume refusé par l'appareil")),
        }
    }

    fn play_status(&self) -> u8 {
        const PLAYING: u8 = 1;
        const PAUSED: u8 = 2;
        let playing = self.device.adapter.daemon.media.player.playing();
        if playing.unwrap_or_else(|| a2dp::is_streaming(&self.device)) { PLAYING } else { PAUSED }
    }

    /// La lecture ou le morceau ont changé.
    pub fn player_changed(self: &Rc<Self>) {
        let status = self.play_status();
        if self.status.replace(status) != status {
            self.notify(event::PLAYBACK_STATUS_CHANGED, &[status]);
        }
        self.notify(event::TRACK_CHANGED, &[0; 8]);
    }

    fn notify(self: &Rc<Self>, event: u8, data: &[u8]) {
        let request = self.registered.borrow_mut().remove(&event);
        if let Some(request) = request {
            let params = [&[event], data].concat();
            self.post(request.reply_avrcp(Ctype::Changed, pdu::REGISTER_NOTIFICATION, params));
        }
    }

    fn answer(&self, frame: &Frame) -> Frame {
        match &frame.body {
            Body::UnitInfo => frame.reply(Ctype::Stable, Body::UnitInfo),
            Body::SubunitInfo => frame.reply(Ctype::Stable, Body::SubunitInfo),
            Body::PassThrough { key, pressed } => {
                let ctype = if self.press(*key, *pressed) { Ctype::Accepted } else { Ctype::NotImplemented };
                frame.reply(ctype, frame.body.clone())
            }
            Body::Avrcp { pdu, params } => {
                let (ctype, params) =
                    self.answer_avrcp(frame, *pdu, params).unwrap_or_else(|code| (Ctype::Rejected, vec![code]));
                frame.reply_avrcp(ctype, *pdu, params)
            }
            Body::Other { .. } => frame.reply(Ctype::NotImplemented, frame.body.clone()),
        }
    }

    fn answer_avrcp(&self, frame: &Frame, pdu: u8, params: &[u8]) -> Result<(Ctype, Vec<u8>), u8> {
        let sink = a2dp::local_role(&self.device) == Some(Role::Sink);
        match (pdu, params) {
            (pdu::GET_CAPABILITIES, [2, ..]) => Ok((Ctype::Stable, vec![2, 1, 0x00, 0x19, 0x58])),
            (pdu::GET_CAPABILITIES, [3, ..]) => {
                let mut events = vec![event::PLAYBACK_STATUS_CHANGED, event::TRACK_CHANGED];
                if sink || self.device.has_service(uuid::AUDIO_SOURCE) {
                    events.push(event::VOLUME_CHANGED);
                }
                Ok((Ctype::Stable, [vec![3, events.len() as u8], events].concat()))
            }
            (pdu::GET_ELEMENT_ATTRIBUTES, [_, _, _, _, _, _, _, _, count, ids @ ..]) => {
                let ids: Vec<u32> = ids
                    .chunks_exact(4)
                    .take((*count).into())
                    .map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]]))
                    .collect();
                Ok((Ctype::Stable, self.attributes(&ids)))
            }
            (pdu::GET_PLAY_STATUS, _) => {
                let duration = self.device.adapter.daemon.media.player.track().duration.unwrap_or(UNKNOWN);
                let mut out = [duration.to_be_bytes(), UNKNOWN.to_be_bytes()].concat();
                out.push(self.play_status());
                Ok((Ctype::Stable, out))
            }
            (pdu::REGISTER_NOTIFICATION, [event, ..]) => {
                let data = match *event {
                    event::PLAYBACK_STATUS_CHANGED => vec![self.play_status()],
                    // Identifiant du morceau : zéro, « sélectionné », sans navigation dans les fichiers.
                    event::TRACK_CHANGED => vec![0; 8],
                    event::VOLUME_CHANGED => vec![self.volume.get().unwrap_or(0x7F)],
                    _ => return Err(code::INVALID_PARAMETER),
                };
                self.registered.borrow_mut().insert(*event, frame.clone());
                Ok((Ctype::Interim, [vec![*event], data].concat()))
            }
            (pdu::SET_ABSOLUTE_VOLUME, [volume, ..]) => {
                let volume = volume & 0x7F;
                self.note_volume(volume);
                Ok((Ctype::Accepted, vec![volume]))
            }
            (pdu::GET_CAPABILITIES | pdu::SET_ABSOLUTE_VOLUME | pdu::REGISTER_NOTIFICATION, _) => {
                Err(code::INVALID_PARAMETER)
            }
            _ => Err(code::INVALID_COMMAND),
        }
    }

    /// Titre, artiste, album et durée. Une liste vide demande tout.
    fn attributes(&self, wanted: &[u32]) -> Vec<u8> {
        const UTF8: u16 = 106;
        let track = self.device.adapter.daemon.media.player.track();
        let duration = track.duration.map(|d| d.to_string()).unwrap_or_default();
        let fields = [(1u32, track.title), (2, track.artist), (3, track.album), (7, duration)];
        let mut out = vec![0];
        for (id, text) in fields.into_iter().filter(|(id, _)| wanted.is_empty() || wanted.contains(id)) {
            let mut end = text.len().min(MAX_TEXT);
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            out[0] += 1;
            out.extend(id.to_be_bytes());
            out.extend(UTF8.to_be_bytes());
            out.extend((end as u16).to_be_bytes());
            out.extend(&text.as_bytes()[..end]);
        }
        out
    }

    /// Transmet une touche au noyau, comme le ferait un clavier multimédia.
    fn press(&self, key: u8, pressed: bool) -> bool {
        let Some(code) = avctp::key_code(key) else { return false };
        let mut keys = self.keys.borrow_mut();
        if keys.is_none() {
            match Remote::create(&format!("{} (AVRCP)", self.device.alias())) {
                Ok(remote) => *keys = Some(remote),
                Err(error) => {
                    tracing::warn!(%error, "/dev/uinput inutilisable : touches ignorées");
                    return false;
                }
            }
        }
        keys.as_ref().is_some_and(|k| k.key(code, pressed).is_ok())
    }
}
