//! Direct messages on the authenticated Friends connection. An RPC's reply
//! belongs to its caller, even if Steam rewrites the submitted text.
use super::*;
use steam_cm_protocol::protobuf::{
    CFriendMessagesAckMessageNotification,
    CFriendMessagesGetRecentMessagesRequest as HistoryRequest,
    CFriendMessagesGetRecentMessagesResponse as HistoryResponse,
    CFriendsMessagesGetActiveMessageSessionsRequest as SessionsRequest,
    CFriendsMessagesGetActiveMessageSessionsResponse as SessionsResponse,
};

const PAGE: u32 = 50;
type Cursor = (u32, u32);
type History = (Vec<ChatMessage>, bool, reactions::History);
type Sessions = Vec<(u64, u32, u32)>;
type Reply<T> = oneshot::Sender<Result<T, SocialError>>;

pub(crate) enum Request {
    History(u64, u64, Option<Cursor>, Reply<History>),
    Text(u64, u64, String, Reply<()>),
    Read(u64, u64, u32, Reply<()>),
    Sessions(u64, Reply<Sessions>),
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ChatRequest")
    }
}

impl Social {
    async fn chat<T>(&self, make: impl FnOnce(Reply<T>) -> Request) -> Result<T, SocialError> {
        let (tx, rx) = oneshot::channel();
        self.sender
            .try_send(Work::Chat(make(tx)))
            .map_err(|_| SocialError::Unconfirmed)?;
        rx.await.unwrap_or(Err(SocialError::Unconfirmed))
    }

    /// Oldest first, strictly preceding (timestamp, ordinal) when supplied.
    pub async fn history(
        &self,
        owner: u64,
        id: u64,
        before: Option<Cursor>,
    ) -> Result<History, SocialError> {
        self.chat(|reply| Request::History(owner, id, before, reply))
            .await
    }

    pub async fn send_text(&self, owner: u64, id: u64, body: String) -> Result<(), SocialError> {
        if body.trim().is_empty() || body.chars().count() > 512 || body.contains('\0') {
            return Err(SocialError::Rejected(8));
        }
        self.chat(|reply| Request::Text(owner, id, body, reply))
            .await
    }

    /// Steam defines AckMessage as a one-way notification, not a result RPC.
    /// Success means the authenticated connection accepted the write.
    pub async fn acknowledge_read(
        &self,
        owner: u64,
        id: u64,
        timestamp: u32,
    ) -> Result<(), SocialError> {
        self.chat(|reply| Request::Read(owner, id, timestamp, reply))
            .await
    }

    /// Friend's SteamID, last activity (server time), unread count.
    pub async fn recent_chats(&self, owner: u64) -> Result<Sessions, SocialError> {
        self.chat(|reply| Request::Sessions(owner, reply)).await
    }

    pub(super) fn accepts_chat(&self, owner: u64, peer: Option<u64>) -> bool {
        self.roster.read().is_ok_and(|r| {
            r.ready
                && is_person(owner)
                && r.owner == Some(owner)
                && peer.is_none_or(|id| r.relation(id) == Some(Relation::Friend))
        })
    }
}

pub(super) struct Rpc<'a> {
    pub(super) connection: &'a Mutex<Connection>,
    pub(super) social: &'a Social,
}

impl Rpc<'_> {
    async fn read(
        &self,
        owner: u64,
        id: u64,
        timestamp: u32,
        reply: &Reply<()>,
    ) -> Result<(), SocialError> {
        timeout(WAIT, async {
            let connection = self.connection.lock().await;
            let state = connection.state_snapshot().await;
            if reply.is_closed()
                || state.steamid != Some(owner)
                || !self.social.accepts_chat(owner, Some(id))
            {
                return Err(SocialError::Changed);
            }
            let (header, notification) = read_notification(&state, id, timestamp)?;
            connection
                .send_message(EMsg::ServiceMethodCallFromClient, &header, &notification)
                .await
                .map_err(|_| SocialError::Unconfirmed)
        })
        .await
        .unwrap_or(Err(SocialError::Unconfirmed))
    }

    pub(super) async fn call<T>(
        &self,
        owner: u64,
        peer: Option<u64>,
        reply: &Reply<T>,
        method: &'static str,
        request: &impl prost::Message,
    ) -> Result<Packet, SocialError> {
        timeout(WAIT, async {
            let response = {
                let connection = self.connection.lock().await;
                let state = connection.state_snapshot().await;
                if reply.is_closed()
                    || state.steamid != Some(owner)
                    || !self.social.accepts_chat(owner, peer)
                {
                    return Err(SocialError::Changed);
                }
                let header = CMsgProtoBufHeader {
                    steamid: Some(owner),
                    client_sessionid: state.client_session_id,
                    target_job_name: Some(method.into()),
                    ..Default::default()
                };
                connection
                    .send_request(EMsg::ServiceMethodCallFromClient, header, request)
                    .await
                    .map_err(|_| SocialError::Unconfirmed)?
            };
            // A slow history response must not block sends, presence or licensing.
            let packet = response
                .await
                .ok()
                .and_then(Result::ok)
                .ok_or(SocialError::Unconfirmed)?;
            if !self.social.accepts_chat(owner, peer) {
                return Err(SocialError::Changed);
            }
            confirmed(packet)
        })
        .await
        .unwrap_or(Err(SocialError::Unconfirmed))
    }
}

impl Request {
    pub(super) async fn run(
        self,
        connection: &Mutex<Connection>,
        social: &Social,
        events: &mpsc::UnboundedSender<friends::FriendsEvent>,
    ) {
        let rpc = Rpc { connection, social };
        match self {
            Self::Read(owner, id, timestamp, reply) => {
                let result = rpc.read(owner, id, timestamp, &reply).await;
                let _ = reply.send(result);
            }
            Self::History(owner, id, before, reply) => {
                let request = history_request(owner, id, before);
                let result = rpc
                    .call(
                        owner,
                        Some(id),
                        &reply,
                        "FriendMessages.GetRecentMessages#1",
                        &request,
                    )
                    .await
                    .and_then(|packet| {
                        if !reactions::check_history(&packet.body, PAGE as usize * 4) {
                            return Err(SocialError::Unconfirmed);
                        }
                        let data = packet
                            .decode_body::<HistoryResponse>()
                            .map_err(|_| SocialError::Unconfirmed)?;
                        page(data, owner, id, before)
                    });
                // A canceled preload must not repopulate history via the event stream.
                if before.is_none()
                    && !reply.is_closed()
                    && let Ok((rows, _, _)) = &result
                {
                    let _ = events.send(friends::FriendsEvent::RecentMessages {
                        steamid: id,
                        messages: rows.clone(),
                    });
                }
                let _ = reply.send(result);
            }
            Self::Text(owner, id, body, reply) => {
                let request = text_request(id, body);
                let result = rpc
                    .call(
                        owner,
                        Some(id),
                        &reply,
                        "FriendMessages.SendMessage#1",
                        &request,
                    )
                    .await
                    .and_then(|packet| sent_message(packet, request))
                    .map(|sent| {
                        let _ = events.send(friends::FriendsEvent::MessageSent(sent));
                    });
                let _ = reply.send(result);
            }
            Self::Sessions(owner, reply) => {
                let request = SessionsRequest {
                    only_sessions_with_messages: Some(true),
                    ..Default::default()
                };
                let result = rpc
                    .call(
                        owner,
                        None,
                        &reply,
                        "FriendMessages.GetActiveMessageSessions#1",
                        &request,
                    )
                    .await
                    .and_then(|packet| {
                        let data = packet
                            .decode_body::<SessionsResponse>()
                            .map_err(|_| SocialError::Unconfirmed)?;
                        let roster = social.roster.read().map_err(|_| SocialError::Changed)?;
                        Ok(data
                            .message_sessions
                            .into_iter()
                            .filter_map(|row| {
                                let id = (owner & !0xffff_ffff) | u64::from(row.accountid_friend?);
                                (roster.relation(id) == Some(Relation::Friend)).then_some((
                                    id,
                                    row.last_message?,
                                    row.unread_message_count.unwrap_or(0),
                                ))
                            })
                            .collect())
                    });
                let _ = reply.send(result);
            }
        }
    }
}

fn read_notification(
    state: &ConnectionState,
    id: u64,
    timestamp: u32,
) -> Result<(CMsgProtoBufHeader, CFriendMessagesAckMessageNotification), SocialError> {
    let owner = state
        .steamid
        .filter(|&o| is_person(o))
        .ok_or(SocialError::Changed)?;
    if timestamp == 0 || !is_person(id) || id == owner {
        return Err(SocialError::Changed);
    }
    let header = CMsgProtoBufHeader {
        steamid: Some(owner),
        client_sessionid: state.client_session_id,
        target_job_name: Some("FriendMessages.AckMessage#1".into()),
        ..Default::default()
    };
    let notification = CFriendMessagesAckMessageNotification {
        steamid_partner: Some(id),
        timestamp: Some(timestamp),
    };
    Ok((header, notification))
}

fn history_request(owner: u64, peer: u64, before: Option<Cursor>) -> HistoryRequest {
    HistoryRequest {
        steamid1: Some(owner),
        steamid2: Some(peer),
        count: Some(PAGE),
        // Match official SteamUI parameters: start=0:0, time_last=INT32_MAX on initial fetch.
        rtime32_start_time: Some(0),
        start_ordinal: Some(0),
        time_last: Some(before.map_or(i32::MAX as u32, |c| c.0)),
        ordinal_last: Some(before.map_or(0, |c| c.1)),
        bbcode_format: Some(false),
        ..Default::default()
    }
}

fn page(
    data: HistoryResponse,
    owner: u64,
    peer: u64,
    before: Option<Cursor>,
) -> Result<History, SocialError> {
    let more = data
        .more_available
        .unwrap_or(data.messages.len() >= PAGE as usize);
    let mut rows = Vec::with_capacity(data.messages.len().min(PAGE as usize));
    let mut reactions = reactions::History::new();
    for row in data.messages {
        let from_local = match row.accountid {
            Some(id) if id == owner as u32 => true,
            Some(id) if id == peer as u32 => false,
            _ => continue,
        };
        let Some(timestamp) = row.timestamp.filter(|&t| t != 0) else {
            continue;
        };
        let ordinal = row.ordinal.unwrap_or(0);
        if before.is_some_and(|cursor| (timestamp, ordinal) >= cursor) {
            continue;
        }
        reactions
            .entry((timestamp, ordinal))
            .or_insert_with(|| reactions::history(owner, peer, row.reactions));
        rows.push(ChatMessage {
            steamid: peer,
            from_local,
            timestamp,
            ordinal,
            message: steam_cm_protocol::chat::GameInvite::display_message(
                row.message.unwrap_or_default(),
                false,
            ),
        });
    }
    rows.sort_by_key(|m| (m.timestamp, m.ordinal));
    rows.dedup_by_key(|m| (m.timestamp, m.ordinal));
    // Never auto-fetch a page whose server cursor cannot advance.
    if more && rows.is_empty() {
        return Err(SocialError::Unconfirmed);
    }
    Ok((rows, more, reactions))
}

#[cfg(test)]
mod tests {
    use super::*;
    use steam_cm_protocol::protobuf::c_friend_messages_get_recent_messages_response::FriendMessage;

    const OWNER: u64 = 0x0110_0001_0000_0001;
    const FRIEND: u64 = OWNER + 1;

    #[test]
    fn read_notification_targets_only_the_displayed_partner_and_timestamp() {
        let state = ConnectionState {
            steamid: Some(OWNER),
            client_session_id: Some(12),
            ..Default::default()
        };
        let (header, body) = read_notification(&state, FRIEND, 789).unwrap();
        assert_eq!(
            header.target_job_name.as_deref(),
            Some("FriendMessages.AckMessage#1")
        );
        assert_eq!(
            (header.steamid, header.client_sessionid),
            (Some(OWNER), Some(12))
        );
        assert!(header.jobid_source.is_none());
        assert_eq!(
            (body.steamid_partner, body.timestamp),
            (Some(FRIEND), Some(789))
        );
        assert!(read_notification(&state, OWNER, 789).is_err());
        assert!(read_notification(&state, FRIEND, 0).is_err());
    }

    fn row(account: u32, time: u32, ordinal: u32) -> FriendMessage {
        FriendMessage {
            accountid: Some(account),
            timestamp: Some(time),
            ordinal: Some(ordinal),
            message: Some("тест".into()),
            ..Default::default()
        }
    }

    #[test]
    fn history_invites_match_live_messages_without_credentials() {
        let mut invite = row(2, 11, 3);
        invite.message =
            Some(r#"[gameinvite appid="400" remoteplay="auth=private"][/gameinvite]"#.into());
        let data = HistoryResponse {
            messages: vec![invite, row(1, 10, 4)],
            more_available: Some(false),
        };
        let (rows, _, _) = page(data, OWNER, FRIEND, None).unwrap();
        assert_eq!(rows[0].message, "тест");
        assert_eq!(
            rows[1].message,
            r#"[gameinvite appid="400" remoteplay="1"][/gameinvite]"#
        );
    }

    #[test]
    fn history_uses_both_parts_of_the_cursor_and_both_participants() {
        let before = Some((11, 3));
        let request = history_request(OWNER, FRIEND, before);
        assert_eq!(
            (request.time_last, request.ordinal_last),
            (Some(11), Some(3))
        );
        assert_eq!(
            (request.steamid1, request.steamid2),
            (Some(OWNER), Some(FRIEND))
        );
        assert_eq!(request.rtime32_start_time, Some(0));
        assert_eq!(request.start_ordinal, Some(0));
        let initial = history_request(OWNER, FRIEND, None);
        assert_eq!(
            (
                initial.rtime32_start_time,
                initial.start_ordinal,
                initial.time_last,
                initial.ordinal_last
            ),
            (Some(0), Some(0), Some(i32::MAX as u32), Some(0))
        );
        let data = HistoryResponse {
            messages: vec![
                row(2, 11, 3),
                row(2, 11, 2),
                row(1, 10, 4),
                row(2, 11, 2),
                row(9, 9, 8),
            ],
            more_available: Some(true),
        };
        let (rows, more, reactions) = page(data, OWNER, FRIEND, before).unwrap();
        assert_eq!(
            reactions.keys().copied().collect::<Vec<_>>(),
            [(10, 4), (11, 2)]
        );
        assert!(more && rows.len() == 2 && rows[0].from_local && !rows[1].from_local);
        assert_eq!((rows[1].timestamp, rows[1].ordinal), (11, 2));
    }

    #[test]
    fn invalid_history_cannot_loop_or_cross_profiles() {
        let data = HistoryResponse {
            messages: vec![row(2, 9, 1)],
            more_available: Some(true),
        };
        assert_eq!(
            page(data, OWNER, FRIEND, Some((9, 1))),
            Err(SocialError::Unconfirmed)
        );
        let service = Service::default();
        service.set_owner(Some(OWNER));
        assert!(!service.handle.accepts_chat(OWNER, Some(FRIEND)));
        let mut roster = service.handle.roster.write().unwrap();
        roster.ready = true;
        roster
            .people
            .insert(FRIEND, (Relation::Friend, String::new()));
        drop(roster);
        assert!(service.handle.accepts_chat(OWNER, Some(FRIEND)));
        assert!(!service.handle.accepts_chat(OWNER + 2, Some(FRIEND)));
        assert!(!service.handle.accepts_chat(OWNER, Some(FRIEND + 1)));
    }

    #[test]
    fn history_check_accepts_boundary_overflow_beyond_fifty_messages() {
        use prost::Message;
        let page_with = |n: usize| {
            HistoryResponse {
                messages: (0..n)
                    .map(|i| row(1, 100 + i as u32, 0))
                    .collect(),
                more_available: Some(false),
            }
            .encode_to_vec()
        };
        assert!(reactions::check_history(&page_with(60), PAGE as usize * 4));
        assert!(!reactions::check_history(&page_with(201), PAGE as usize * 4));
    }
}
