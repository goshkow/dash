use super::*;
use crate::social::{Target, WAIT, confirmed};
use steam_cm_protocol::protobuf::CMsgProtoBufHeader;
use tokio::time::timeout;

#[cfg(test)]
mod tests;

const REJECTED: &str = "Steam не подтвердил голосовое соединение";
const EXPIRED: &str = "Steam не ответил вовремя";
const RING: &str = "VoiceChat.RequestOneOnOneChat#1";
const ANSWER: &str = "VoiceChat.AnswerOneOnOneChat#1";
const CANCEL: &str = "VoiceChat.EndOneOnOneChat#1";

#[derive(Clone, Copy, PartialEq)]
enum Delivery {
    Rpc,
    Notify,
    Release,
}

#[derive(Default)]
pub(super) struct State {
    incoming: Option<Incoming>,
    initiated: bool,
    relays: wire::Relays,
    connected: Option<Connected>,
    pending: Option<Event>,
    versions: Vec<u64>,
    chat: Option<u64>,
    accepted: bool,
    bound: bool,
}

impl State {
    pub(super) fn new(incoming: Option<Incoming>) -> Self {
        Self {
            incoming,
            ..Default::default()
        }
    }

    fn notice(&mut self, packet: &Packet, owner: u64, peer: u64) -> Result<Option<Event>> {
        // Incoming calls have a Steam ID before the offer. Hangup can race
        // microphone permission or arrive before the first WebRTC request.
        if let Some(chat) = self
            .chat
            .or_else(|| self.incoming.as_ref().map(Incoming::chat))
        {
            let ended = match packet.target_job_name() {
                Some(wire::ENDED) => packet
                    .decode_body::<wire::Ended>()
                    .is_ok_and(|end| end.matches(owner, peer, chat)),
                Some(wire::LEFT) => packet
                    .decode_body::<wire::Member>()
                    .is_ok_and(|left| left.user == peer && left.matches(owner, peer, chat)),
                _ => false,
            };
            if ended {
                self.chat = None;
                return Ok(Some(Event::Ended(chat)));
            }
        }
        if !self.initiated {
            return Ok(None);
        }
        match packet.target_job_name() {
            Some(wire::SESSION) if self.connected.is_none() => {
                let info: wire::Session = packet.decode_body().map_err(|_| BAD_DATA)?;
                if !info.valid() {
                    return Err(BAD_DATA);
                }
                // A late push from another attempt on the same CM session
                // may arrive during the new offer RPC. Keep waiting for ours.
                if !self.relays.iter().any(|&(ip, port)| {
                    port == info.server_port
                        && (ip == info.server_ip || ip.swap_bytes() == info.server_ip)
                }) {
                    return Ok(None);
                }
                let connected = Connected(Arc::new(info));
                self.connected = Some(connected.clone());
                Ok(Some(Event::Connected(connected)))
            }
            Some(wire::UPDATE) => {
                let remote: wire::Remote = packet.decode_body().map_err(|_| BAD_DATA)?;
                let version = remote.version.ok_or(BAD_DATA)?;
                if self.versions.contains(&version) {
                    return Ok(None);
                }
                let (sdp, relays) = remote.sdp("offer")?;
                if relays.iter().any(|relay| !self.relays.contains(relay)) {
                    return Err(BAD_DATA);
                }
                let peer_ssrcs = remote
                    .streams
                    .iter()
                    .filter(|s| s.account == peer as u32 && s.ssrc != 0)
                    .map(|s| s.ssrc)
                    .take(32)
                    .collect();
                let update = Event::Description {
                    version,
                    sdp,
                    peer_ssrcs,
                };
                if self.connected.is_none() {
                    // The initial answer can be followed by an offer before
                    // the session notification gives us its ACK destination.
                    self.pending = Some(update);
                    self.versions.clear();
                    self.versions.push(version);
                    return Ok(None);
                }
                if self.versions.len() >= CAPACITY {
                    return Err(BUSY);
                }
                self.versions.push(version);
                Ok(Some(update))
            }
            Some(wire::RESPONSE) if self.chat.is_some() && !self.accepted => {
                let Ok(answer) = packet.decode_body::<wire::Response>() else {
                    return Ok(None);
                };
                if Some(answer.chat) != self.chat || answer.peer != peer {
                    return Ok(None);
                }
                if answer.accepted {
                    self.accepted = true;
                    Ok(Some(Event::Accepted(answer.chat)))
                } else {
                    self.chat = None;
                    Ok(Some(Event::Declined(answer.chat)))
                }
            }
            _ => Ok(None),
        }
    }

    fn accepts_binding(&self, chat: u64, connection: &Connected) -> bool {
        self.chat == Some(chat)
            && self.accepted
            && !self.bound
            && self
                .connected
                .as_ref()
                .is_some_and(|session| Arc::ptr_eq(&session.0, &connection.0))
    }
}

impl Worker {
    // Removing a friend or overflowing the push queue stops the conversation,
    // but we still own its final hangup until this worker releases its lease.
    fn owns_slot(&self) -> bool {
        !self.social.sender.is_closed()
            && self.social.voice.0.read().is_ok_and(|slot| {
                slot.as_ref().is_some_and(|s| {
                    s.owner == self.owner
                        && s.id == self.session
                        && s.connection.ptr_eq(&self.connection)
                        && s.lease.ptr_eq(&Arc::downgrade(&self.lease))
                })
            })
    }

    fn live(&self) -> bool {
        !self.incoming.is_closed()
            && !self.social.sender.is_closed()
            && self.social.accepts_chat(self.owner, Some(self.peer))
    }

    fn may_send(&self, delivery: Delivery) -> bool {
        self.owns_slot()
            && (delivery == Delivery::Release || (self.live() && !self.events.is_closed()))
    }

    fn claimed(&self, ring: &Incoming) -> bool {
        self.social.voice.0.read().is_ok_and(|slot| {
            slot.as_ref()
                .is_some_and(|s| s.inbox.claimed.as_ref() == Some(ring))
        })
    }

    fn crossed(&self) -> bool {
        self.social
            .voice
            .0
            .read()
            .map_or(true, |slot| slot.as_ref().is_none_or(|s| s.inbox.crossed))
    }

    // Keep requests serial on this call only. CM pushes are buffered while an
    // RPC is pending, including an answer arriving before the request's ID.
    pub(super) async fn run(mut self) {
        let mut notify = true;
        while self.live() {
            tokio::select! {
                biased;
                item = self.incoming.recv() => {
                    let Some(packet) = item else {break};
                    if !self.live() {break}
                    let event = match self.call.notice(&packet, self.owner, self.peer) {
                        Ok(Some(event)) => event,
                        Ok(None) => continue,
                        Err(_) => break,
                    };
                    let terminal = matches!(event, Event::Declined(_) | Event::Ended(_));
                    if self.events.try_send(event).is_err() {break}
                    if terminal {
                        notify = false;
                        break;
                    }
                    if self.call.connected.is_some() && let Some(pending) = self.call.pending.take()
                        && self.events.try_send(pending).is_err() {
                        break;
                    }
                }
                item = self.requests.recv() => {
                    let Some(command) = item else {break};
                    if self.events.is_closed() {break}
                    if self.dispatch(command).await {
                        notify = false;
                        break;
                    }
                }
            }
        }
        if notify {
            let _ = self.events.try_send(Event::Disconnected);
        }
        if let Some(chat) = self.call.chat
            && self.owns_slot()
        {
            let _ = self.end(chat).await;
        }
    }

    async fn dispatch(&mut self, command: Command) -> bool {
        match command {
            Command::Answer(accepted, tx) if !tx.is_closed() => {
                let outcome = self.answer(accepted).await;
                let stop = outcome.is_err() || !accepted;
                return tx.send(outcome).is_err() || stop;
            }
            Command::Initiate(offer, version, tx) if !tx.is_closed() => {
                let _ = tx.send(self.initiate(&offer, &version).await);
            }
            Command::Request(tx) if !tx.is_closed() => {
                // Cancellation can race with the reply that gives us the
                // first safe opportunity to release the outgoing ring.
                if tx.send(self.request().await).is_err() {
                    self.requests.close();
                }
            }
            Command::Bind(chat, relay, tx) if !tx.is_closed() => {
                let _ = tx.send(self.bind(chat, relay).await);
            }
            Command::Ack(version, tx) if !tx.is_closed() => {
                let _ = tx.send(self.ack(version).await);
            }
            Command::Status(chat, muted, tx) if !tx.is_closed() => {
                let _ = tx.send(self.status(chat, muted).await);
            }
            Command::End(chat, tx) => {
                let correct = self.call.chat == Some(chat);
                let _ = tx.send(self.end(chat).await);
                return correct;
            }
            _ => {}
        }
        false
    }

    async fn send(
        &self,
        name: &'static str,
        body: &impl prost::Message,
        delivery: Delivery,
    ) -> Result<Option<Packet>> {
        timeout(WAIT, async {
            let response = {
                let cm = self.connection.upgrade().ok_or(CLOSED)?;
                let conn = cm.lock().await;
                let state = conn.state_snapshot().await;
                if state.steamid != Some(self.owner)
                    || state.client_session_id != Some(self.session)
                    || state.close_reason.is_some()
                    || !self.may_send(delivery)
                    || (name == ANSWER
                        && !self
                            .call
                            .incoming
                            .as_ref()
                            .is_some_and(|ring| ring.current() && self.claimed(ring)))
                    || (name == CANCEL && self.crossed())
                {
                    return Err(CLOSED);
                }
                let header = CMsgProtoBufHeader {
                    steamid: Some(self.owner),
                    client_sessionid: Some(self.session),
                    target_job_name: Some(name.into()),
                    ..Default::default()
                };
                if delivery == Delivery::Notify {
                    conn.send_message(EMsg::ServiceMethodCallFromClient, &header, body)
                        .await
                        .map_err(|_| CLOSED)?;
                    return Ok(None);
                }
                conn.send_request(EMsg::ServiceMethodCallFromClient, header, body)
                    .await
                    .map_err(|_| CLOSED)?
            };
            // End and Leave still have normal job IDs. The CM dispatcher
            // can discard their replies after the write, even on Link drop.
            if delivery == Delivery::Release {
                return Ok(None);
            }
            let packet = response.await.map_err(|_| CLOSED)?.map_err(|_| CLOSED)?;
            if !self.owns_slot()
                || (!self.live() && !matches!(name, RING | ANSWER))
                || !addressed(&packet, self.owner, self.session)
            {
                return Err(CLOSED);
            }
            if packet.body.len() > wire::MAX_PUSH {
                return Err(BAD_DATA);
            }
            confirmed(packet).map(Some).map_err(|_| REJECTED)
        })
        .await
        .unwrap_or(Err(EXPIRED))
    }

    async fn rpc(&self, method: &'static str, body: &impl prost::Message) -> Result<Packet> {
        self.send(method, body, Delivery::Rpc)
            .await?
            .ok_or(REJECTED)
    }

    async fn initiate(&mut self, sdp: &str, version: &str) -> Result<String> {
        if self.call.initiated || (self.call.incoming.is_some() && !self.call.accepted) {
            return Err(BUSY);
        }
        let offer = wire::Offer::new(sdp, version)?;
        let remote: wire::Remote = self
            .rpc("WebRTCClient.InitiateWebRTCConnection#1", &offer)
            .await?
            .decode_body()
            .map_err(|_| BAD_DATA)?;
        let (answer, relays) = remote.sdp("answer")?;
        self.call.relays = relays;
        self.call.initiated = true;
        Ok(answer)
    }

    async fn request(&mut self) -> Result<u64> {
        if self.call.incoming.is_some() || self.call.connected.is_none() || self.call.chat.is_some()
        {
            return Err(BAD_DATA);
        }
        let id: wire::Id = self
            .rpc(RING, &Target { id: self.peer })
            .await?
            .decode_body()
            .map_err(|_| BAD_DATA)?;
        if id.chat == 0 {
            return Err(BAD_DATA);
        }
        self.call.chat = Some(id.chat);
        // An invalidated route can consume this ID only to cancel the ring.
        self.live().then_some(id.chat).ok_or(CLOSED)
    }

    async fn answer(&mut self, accepted: bool) -> Result<u64> {
        let ring = self.call.incoming.as_ref().ok_or(BAD_DATA)?;
        if self.call.chat.is_some()
            || self.call.initiated
            || ring.owner() != self.owner
            || ring.peer() != self.peer
            || !ring.current()
            || !self.claimed(ring)
        {
            return Err(CLOSED);
        }
        let chat = ring.chat();
        self.rpc(
            ANSWER,
            &wire::Answer {
                chat,
                peer: self.peer,
                accepted,
            },
        )
        .await?;
        if !self.claimed(ring) {
            return Err(CLOSED);
        }
        if accepted {
            // Even if the UI closed during the RPC, retain this exact ID for
            // the worker's chat-scoped Leave. Never send partner-only End.
            self.call.chat = Some(chat);
            self.call.accepted = true;
        }
        self.live().then_some(chat).ok_or(CLOSED)
    }

    async fn bind(&mut self, chat: u64, relay: Connected) -> Result<()> {
        if !self.call.accepts_binding(chat, &relay) {
            return Err(BAD_DATA);
        }
        self.rpc(
            "VoiceChat.UpdateVoiceChatWebRTCData#1",
            &relay.binding(chat),
        )
        .await?;
        if !self.live()
            || !self.owns_slot()
            || self
                .call
                .incoming
                .as_ref()
                .is_some_and(|ring| !self.claimed(ring))
        {
            return Err(CLOSED);
        }
        self.call.bound = true;
        Ok(())
    }

    async fn ack(&mut self, version: u64) -> Result<()> {
        let relay = self.call.connected.as_ref().ok_or(BAD_DATA)?;
        let index = self
            .call
            .versions
            .iter()
            .position(|v| *v == version)
            .ok_or(BAD_DATA)?;
        // A newer description supersedes any queued older offer.
        self.call.versions.drain(..=index);
        self.rpc(
            "WebRTCClient.AcknowledgeUpdatedRemoteDescription#1",
            &relay.ack(version),
        )
        .await?;
        Ok(())
    }

    async fn status(&self, chat: u64, muted: bool) -> Result<()> {
        if self.call.chat != Some(chat) || !self.call.bound {
            return Err(BAD_DATA);
        }
        let status = wire::Status {
            chat,
            owner: self.owner,
            muted,
            deafened: false,
            no_mic: false,
            rate: 48000,
            video: false,
        };
        self.send(
            "VoiceChat.NotifyUserVoiceStatus#1",
            &status,
            Delivery::Notify,
        )
        .await?;
        Ok(())
    }

    async fn end(&mut self, chat: u64) -> Result<()> {
        if self.call.chat != Some(chat) {
            return Err(BAD_DATA);
        }
        self.call.chat = None;
        if self.call.accepted || self.crossed() {
            self.send(
                "VoiceChat.LeaveOneOnOneChat#1",
                &wire::Leave {
                    peer: self.peer,
                    chat,
                },
                Delivery::Release,
            )
            .await?;
        } else {
            // End cancels an unanswered ring and only takes a partner ID.
            // Never use it to release an established call on another device.
            self.send(CANCEL, &Target { id: self.peer }, Delivery::Release)
                .await?;
        }
        Ok(())
    }
}
