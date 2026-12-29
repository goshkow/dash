use super::*;
use prost::Message;

const OWNER: u64 = 76561197960265770;
const PEER: u64 = OWNER + 1;
const CHAT: u64 = u64::MAX - 17;
const SDP: &str = "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\nc=IN IP4 0.0.0.0\r\n";

fn packet(method: &str, body: impl Message) -> Packet {
    Packet {
        emsg: EMsg::ServiceMethod.raw(),
        header: CMsgProtoBufHeader {
            steamid: Some(OWNER),
            client_sessionid: Some(42),
            target_job_name: Some(method.to_owned()),
            ..Default::default()
        },
        body: body.encode_to_vec().into(),
    }
}

fn connected() -> wire::Session {
    wire::Session {
        ssrc: 17,
        client_ip: 33,
        client_port: 2020,
        server_ip: 55,
        server_port: 5050,
    }
}

#[test]
fn incoming_answer_preserves_full_ids_and_explicit_rejection() {
    for accepted in [false, true] {
        let body = wire::Answer {
            chat: CHAT,
            peer: PEER,
            accepted,
        }
        .encode_to_vec();
        assert!(body.ends_with(&[24, u8::from(accepted)]));
        let decoded = wire::Response::decode(body.as_slice()).unwrap();
        assert_eq!(
            (decoded.chat, decoded.peer, decoded.accepted),
            (CHAT, PEER, accepted)
        );
    }
}

#[tokio::test]
async fn only_current_friends_can_ring_and_another_device_cancels_the_invitation() {
    let service = Service::default();
    let social = &service.handle;
    let mut changes = social.voice_changes();
    service.set_owner(Some(OWNER));
    *social.voice.0.write().unwrap() = Some(Session {
        runtime: Handle::current(),
        owner: OWNER,
        id: 42,
        connection: Weak::new(),
        lease: Weak::new(),
        route: None,
        inbox: Default::default(),
    });
    let invite = packet(
        wire::REQUESTED,
        wire::Requested {
            chat: CHAT,
            peer: PEER,
        },
    );
    service.observe_voice(&invite);
    assert!(!changes.has_changed().unwrap());
    {
        let mut r = social.roster.write().unwrap();
        r.ready = true;
        r.people.insert(PEER, (Relation::Friend, String::new()));
    }
    let mut wrong = invite.clone();
    wrong.header.client_sessionid = Some(43);
    service.observe_voice(&wrong);
    assert!(!changes.has_changed().unwrap());
    service.observe_voice(&invite);
    assert!(changes.has_changed().unwrap());
    changes.borrow_and_update();
    service.observe_voice(&invite);
    service.observe_voice(&packet(
        wire::ENDED,
        wire::Ended {
            chat: CHAT,
            group: 7,
            ..Default::default()
        },
    ));
    assert!(!changes.has_changed().unwrap());
    service.observe_voice(&packet(
        wire::JOINED,
        wire::Member {
            chat: CHAT,
            user: OWNER,
            ..Default::default()
        },
    ));
    assert!(changes.has_changed().unwrap());
    changes.borrow_and_update();
    service.observe_voice(&invite);
    assert!(!changes.has_changed().unwrap());
    assert!(
        social
            .voice
            .0
            .read()
            .unwrap()
            .as_ref()
            .unwrap()
            .inbox
            .pending
            .is_none()
    );
}

#[test]
fn incoming_ring_is_unique_single_use_and_can_end_before_media() {
    let mut r = Roster {
        owner: Some(OWNER),
        ready: true,
        ..Default::default()
    };
    r.people.insert(PEER, (Relation::Friend, String::new()));
    let create = || {
        let mut inbox = incoming::Inbox::default();
        assert!(inbox.request(
            &r,
            OWNER,
            wire::Requested {
                chat: CHAT,
                peer: PEER
            },
            false,
            None
        ));
        inbox
    };
    let mut inbox = create();
    let ring = inbox.pending.clone().unwrap();
    assert!(!format!("{ring:?}").contains(&CHAT.to_string()));
    assert!(!inbox.claim(PEER, None));
    assert!(!inbox.claim(PEER, create().pending.as_ref()));
    assert!(inbox.claim(PEER, Some(&ring)));
    assert!(!inbox.claim(PEER, Some(&ring)));
    assert!(create().claim(PEER + 1, None));
    let mut call = State::new(Some(ring.clone()));
    assert!(matches!(
        call.notice(
            &packet(
                wire::ENDED,
                wire::Ended {
                    chat: CHAT,
                    ..Default::default()
                }
            ),
            OWNER,
            PEER
        ),
        Ok(Some(Event::Ended(CHAT)))
    ));
    assert!(matches!(
        State::new(Some(ring)).notice(
            &packet(
                wire::LEFT,
                wire::Member {
                    chat: CHAT,
                    user: PEER,
                    ..Default::default()
                }
            ),
            OWNER,
            PEER
        ),
        Ok(Some(Event::Ended(CHAT)))
    ));
}

#[test]
fn session_wire_reorders_endpoints_and_preserves_full_width_ids() {
    // Independent protobuf fixture. Session notifications list the client
    // endpoint first, while bind and acknowledgement list the server first.
    let session = wire::Session::decode(&[8u8, 17, 16, 33, 24, 44, 32, 55, 40, 66][..]).unwrap();
    let relay = Connected(Arc::new(session));
    let ack = relay.ack(1u64 << 32).encode_to_vec();
    assert_eq!(
        ack,
        [8, 55, 16, 66, 24, 33, 32, 44, 40, 128, 128, 128, 128, 16]
    );
    let binding = relay.binding(CHAT).encode_to_vec();
    assert_eq!(binding[0], 9);
    assert_eq!(&binding[1..9], &CHAT.to_le_bytes());
    assert_eq!(&binding[9..19], &[16, 55, 24, 66, 32, 33, 40, 44, 48, 17]);
    let mut reply = vec![9];
    reply.extend_from_slice(&CHAT.to_le_bytes());
    reply.push(17);
    reply.extend_from_slice(&PEER.to_le_bytes());
    reply.extend_from_slice(&[24, 1]);
    let decoded = wire::Response::decode(reply.as_slice()).unwrap();
    assert_eq!(
        (decoded.chat, decoded.peer, decoded.accepted),
        (CHAT, PEER, true)
    );
}

fn response(chat: u64, peer: u64, accepted: bool) -> Packet {
    packet(
        wire::RESPONSE,
        wire::Response {
            chat,
            peer,
            accepted,
        },
    )
}

#[test]
fn answer_and_hangup_must_match_local_pair_and_call() {
    let mut state = State {
        initiated: true,
        chat: Some(CHAT),
        ..Default::default()
    };
    for msg in [
        response(CHAT, PEER + 1, true),
        response(CHAT + 1, PEER, false),
    ] {
        assert!(state.notice(&msg, OWNER, PEER).unwrap().is_none());
    }
    let accepted = response(CHAT, PEER, true);
    assert!(matches!(
        state.notice(&accepted, OWNER, PEER),
        Ok(Some(Event::Accepted(CHAT)))
    ));
    assert!(state.notice(&accepted, OWNER, PEER).unwrap().is_none());
    let mut end = wire::Ended {
        chat: CHAT,
        lower: OWNER,
        higher: PEER + 1,
        ..Default::default()
    };
    assert!(
        state
            .notice(&packet(wire::ENDED, end.clone()), OWNER, PEER)
            .unwrap()
            .is_none()
    );
    end.higher = PEER;
    assert!(matches!(
        state.notice(&packet(wire::ENDED, end), OWNER, PEER),
        Ok(Some(Event::Ended(CHAT)))
    ));
    assert!(state.chat.is_none());
    state = State {
        initiated: true,
        chat: Some(CHAT),
        ..Default::default()
    };
    assert!(matches!(
        state.notice(&response(CHAT, PEER, false), OWNER, PEER),
        Ok(Some(Event::Declined(CHAT)))
    ));
    assert!(state.chat.is_none());
}

#[test]
fn early_update_waits_for_local_session_and_only_exposes_peer_streams() {
    let mut state = State::default();
    let relay = packet(wire::SESSION, connected());
    assert!(state.notice(&relay, OWNER, PEER).unwrap().is_none());
    state.initiated = true;
    state
        .relays
        .push((connected().server_ip, connected().server_port));
    let version = u64::MAX - 2;
    let update = packet(
        wire::UPDATE,
        wire::Remote {
            description: serde_json::json!({"type":"offer", "sdp":SDP}).to_string(),
            version: Some(version),
            streams: vec![
                wire::Stream {
                    account: OWNER as u32,
                    ssrc: 44,
                },
                wire::Stream {
                    account: PEER as u32,
                    ssrc: 55,
                },
            ],
        },
    );
    assert!(state.notice(&update, OWNER, PEER).unwrap().is_none());
    assert!(
        matches!(state.pending.as_ref(), Some(Event::Description {version:v, peer_ssrcs:p, ..}) if *v == version && p == &[55])
    );
    let Some(Event::Connected(ticket)) = state.notice(&relay, OWNER, PEER).unwrap() else {
        panic!()
    };
    assert!(state.notice(&relay, OWNER, PEER).unwrap().is_none());
    assert!(state.notice(&update, OWNER, PEER).unwrap().is_none());
    state.chat = Some(CHAT);
    assert!(!state.accepts_binding(CHAT, &ticket));
    state.accepted = true;
    assert!(state.accepts_binding(CHAT, &ticket.clone()));
    assert!(!state.accepts_binding(CHAT, &Connected(Arc::new(connected()))));
    assert!(!state.accepts_binding(CHAT - 1, &ticket));
    state.bound = true;
    assert!(!state.accepts_binding(CHAT, &ticket));
}

#[test]
fn malformed_session_or_unversioned_remote_is_not_connected() {
    let mut state = State {
        initiated: true,
        ..Default::default()
    };
    for info in [
        wire::Session::default(),
        wire::Session {
            server_port: 65_536,
            ..connected()
        },
    ] {
        assert!(
            state
                .notice(&packet(wire::SESSION, info), OWNER, PEER)
                .is_err()
        );
    }
    assert!(state.connected.is_none());
    assert!(
        state
            .notice(&packet(wire::UPDATE, wire::Remote::default()), OWNER, PEER)
            .is_err()
    );
}

#[tokio::test]
async fn route_rejects_stale_session_wrong_emsg_oversize_and_drops_on_overflow() {
    let service = Service::default();
    service.set_owner(Some(OWNER));
    let social = &service.handle;
    assert!(social.voice(OWNER, PEER).is_none());
    let (tx, mut rx) = mpsc::channel(1);
    *social.voice.0.write().unwrap() = Some(Session {
        runtime: Handle::current(),
        connection: Weak::new(),
        owner: OWNER,
        id: 42,
        route: Some((PEER, tx)),
        lease: Weak::new(),
        inbox: Default::default(),
    });
    let good = packet(wire::SESSION, connected());
    let mut bad = good.clone();
    bad.header.client_sessionid = Some(41);
    service.observe_voice(&bad);
    bad = good.clone();
    bad.header.steamid = Some(OWNER + 1);
    service.observe_voice(&bad);
    bad = good.clone();
    bad.emsg = EMsg::ServiceMethodResponse.raw();
    service.observe_voice(&bad);
    bad = good.clone();
    bad.body = vec![0; wire::MAX_PUSH + 1].into();
    service.observe_voice(&bad);
    assert!(rx.try_recv().is_err() && !rx.is_closed());
    service.observe_voice(&good);
    service.observe_voice(&good);
    assert!(rx.is_closed());
    assert_eq!(rx.try_recv().unwrap(), good);
}

#[tokio::test]
async fn disconnect_and_friend_removal_invalidate_only_the_current_route() {
    let service = Service::default();
    service.set_owner(Some(OWNER));
    let hub = &service.handle.voice;
    let mut roster = Roster {
        owner: Some(OWNER),
        ready: true,
        ..Default::default()
    };
    roster
        .people
        .insert(PEER, (Relation::Friend, String::new()));
    for drop_guard in [true, false] {
        let (tx, rx) = mpsc::channel(1);
        *hub.0.write().unwrap() = Some(Session {
            runtime: Handle::current(),
            connection: Weak::new(),
            owner: OWNER,
            id: 42,
            route: Some((PEER, tx)),
            lease: Weak::new(),
            inbox: Default::default(),
        });
        hub.retain_friend(&roster);
        assert!(!rx.is_closed());
        if drop_guard {
            drop(Guard(hub.clone()));
        } else {
            roster.people.remove(&PEER);
            hub.retain_friend(&roster);
        }
        assert!(rx.is_closed());
    }
}

#[test]
fn session_notification_must_match_the_relay_in_this_answer() {
    let remote = wire::Remote {
        description: serde_json::json!({"type":"answer", "sdp":format!("{SDP}a=candidate:1 1 UDP 42 155.133.248.1 5050 typ host\r\n")}).to_string(),
        ..Default::default()
    };
    let (_, relays) = remote.sdp("answer").unwrap();
    let mut state = State {
        initiated: true,
        relays,
        ..Default::default()
    };
    let ip = u32::from_be_bytes([155, 133, 248, 1]);
    for (server_ip, server_port) in [(ip + 1, 5050), (ip, 5000)] {
        let stale = packet(
            wire::SESSION,
            wire::Session {
                server_ip,
                server_port,
                ..connected()
            },
        );
        assert!(state.notice(&stale, OWNER, PEER).unwrap().is_none());
    }
    let ours = packet(
        wire::SESSION,
        wire::Session {
            server_ip: ip,
            ..connected()
        },
    );
    assert!(matches!(
        state.notice(&ours, OWNER, PEER),
        Ok(Some(Event::Connected(_)))
    ));
}

#[tokio::test]
async fn lost_route_allows_only_the_original_worker_to_release_its_call() {
    for remove in [true, false] {
        let service = Service::default();
        service.set_owner(Some(OWNER));
        let social = &service.handle;
        {
            let mut r = social.roster.write().unwrap();
            r.ready = true;
            r.people.insert(PEER, (Relation::Friend, String::new()));
        }
        let (tx, incoming) = mpsc::channel(1);
        let (_commands, requests) = mpsc::channel(1);
        let (events, _rx) = mpsc::channel(1);
        let lease = Arc::new(());
        *social.voice.0.write().unwrap() = Some(Session {
            runtime: Handle::current(),
            connection: Weak::new(),
            owner: OWNER,
            id: 42,
            route: Some((PEER, tx)),
            lease: Arc::downgrade(&lease),
            inbox: Default::default(),
        });
        let worker = Worker {
            lease,
            owner: OWNER,
            peer: PEER,
            session: 42,
            social: social.clone(),
            connection: Weak::new(),
            incoming,
            requests,
            events,
            call: State {
                chat: Some(CHAT),
                ..Default::default()
            },
        };
        assert!(worker.may_send(Delivery::Rpc));
        if remove {
            let mut r = social.roster.write().unwrap();
            r.people.remove(&PEER);
            social.voice.retain_friend(&r);
        } else {
            let p = packet(wire::SESSION, connected());
            service.observe_voice(&p);
            service.observe_voice(&p);
        }
        assert!(worker.incoming.is_closed());
        assert!(!worker.may_send(Delivery::Rpc));
        assert!(!worker.may_send(Delivery::Notify));
        assert!(worker.may_send(Delivery::Release));
        // Even a new call to the same SteamID on the same connection must
        // never admit a delayed, partner-only End from the old attempt.
        let next = Arc::new(());
        social.voice.0.write().unwrap().as_mut().unwrap().lease = Arc::downgrade(&next);
        assert!(!worker.may_send(Delivery::Release));
        social.voice.reset();
        assert!(!worker.may_send(Delivery::Release));
    }
}

#[test]
fn relay_requires_audio_and_public_ipv4_candidates() {
    fn answer(ip: &str) -> wire::Remote {
        let sdp = format!("{SDP}a=candidate:1 1 UDP 42 {ip} 5000 typ host\r\n");
        wire::Remote {
            description: serde_json::json!({"type":"answer", "sdp":sdp}).to_string(),
            ..Default::default()
        }
    }
    assert!(wire::Offer::new(SDP, "").is_ok());
    assert!(wire::Offer::new(SDP, "149.0.8120.10").is_ok());
    for version in [
        ".",
        "2..2",
        "1.2.3.4.5",
        "Chrome/146",
        "1\n2",
        "12345678901",
    ] {
        assert!(wire::Offer::new(SDP, version).is_err());
    }
    let valid = answer("155.133.248.1");
    let (remote, _) = valid.sdp("answer").unwrap();
    assert!(wire::Offer::new(&remote, "").is_err());
    assert!(valid.sdp("offer").is_err());
    assert!(wire::Offer::new(&format!("{SDP}m=video 9 RTP/SAVPF 100\r\n"), "").is_err());
    for ip in [
        "127.0.0.1",
        "0.0.0.0",
        "10.3.2.1",
        "192.168.1.1",
        "100.64.1.1",
        "169.254.1.2",
        "192.0.2.1",
        "239.1.1.1",
        "::1",
        "host.local",
        "invalid",
        "155.133.248.1 5000 typ host raddr 10.1.2.3 rport",
    ] {
        assert!(answer(ip).sdp("answer").is_err(), "{ip}");
    }
}
