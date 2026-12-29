//! Minimal wire types for the VoiceChat and WebRTCClient unified services.
//! Field numbers: SteamTracking/Protobufs, webui/service_{voicechat,webrtc}.proto.
use super::{BAD_DATA, Connected, Result};
use prost::Message;

const MAX_SDP: usize = 96 * 1024;
pub(super) const MAX_PUSH: usize = MAX_SDP * 2;
pub(super) const SESSION: &str = "WebRTCClientNotifications.NotifyWebRTCSessionConnected#1";
pub(super) const UPDATE: &str = "WebRTCClientNotifications.NotifyWebRTCUpdateRemoteDescription#1";
pub(super) const RESPONSE: &str = "VoiceChatClient.NotifyOneOnOneChatResponse#1";
pub(super) const REQUESTED: &str = "VoiceChatClient.NotifyOneOnOneChatRequested#1";
pub(super) const ENDED: &str = "VoiceChatClient.NotifyVoiceChatEnded#1";
pub(super) const JOINED: &str = "VoiceChatClient.NotifyUserJoinedVoiceChat#1";
pub(super) const LEFT: &str = "VoiceChatClient.NotifyUserLeftVoiceChat#1";

fn audio(sdp: &str) -> bool {
    sdp.len() <= MAX_SDP
        && !sdp.contains('\0')
        && sdp.lines().next() == Some("v=0")
        && sdp.lines().any(|line| line.starts_with("m=audio "))
}

fn public_ip(address: &str) -> bool {
    let Ok(ip) = address.parse::<std::net::Ipv4Addr>() else {
        return false;
    };
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_documentation()
        || a == 0
        || a >= 224
        || matches!(
            (a, b, c),
            (100, 64..=127, _) | (192, 0, 0) | (192, 88, 99) | (198, 18..=19, _)
        ))
}

// CM is the sole source of remote SDP. Only accept literal public relay
// candidates. In particular, never ask the browser to resolve an mDNS name.
pub(super) type Relays = Vec<(u32, u32)>;
fn relay(sdp: &str, initial: bool) -> Result<Relays> {
    let mut found = Vec::new();
    for line in sdp.split(['\r', '\n']).map(str::trim) {
        let mut words = line.split_ascii_whitespace();
        let Some(attr) = words.next() else { continue };
        if attr
            .get(..12)
            .is_some_and(|s| s.eq_ignore_ascii_case("a=candidate:"))
        {
            let address = words.nth(3).filter(|ip| public_ip(ip)).ok_or(BAD_DATA)?;
            let ip = address
                .parse::<std::net::Ipv4Addr>()
                .map_err(|_| BAD_DATA)?;
            let port = words
                .next()
                .and_then(|v| v.parse::<u16>().ok())
                .filter(|&p| p != 0)
                .ok_or(BAD_DATA)?;
            while let Some(key) = words.next() {
                if key.eq_ignore_ascii_case("raddr") && !words.next().is_some_and(public_ip) {
                    return Err(BAD_DATA);
                }
            }
            found.push((u32::from(ip), u32::from(port)));
        } else if attr.eq_ignore_ascii_case("c=IN") || attr.starts_with("a=rtcp:") {
            // Wildcard c= and rtcp placeholders are common even with ICE.
            if let Some(address) = words.last()
                && !matches!(address, "0.0.0.0" | "::")
                && !public_ip(address)
            {
                return Err(BAD_DATA);
            }
        }
    }
    if initial && found.is_empty() {
        return Err(BAD_DATA);
    }
    Ok(found)
}

#[derive(Clone, Message)]
pub(super) struct Offer {
    #[prost(string, tag = "1")]
    description: String,
    #[prost(string, tag = "2")]
    browser: String,
    #[prost(string, optional, tag = "3")]
    version: Option<String>,
}

impl Offer {
    pub fn new(sdp: &str, version: &str) -> Result<Self> {
        if !version.is_empty()
            && (version.len() > 43
                || version.split('.').count() > 4
                || version.split('.').any(|part| {
                    part.is_empty() || part.len() > 10 || !part.bytes().all(|b| b.is_ascii_digit())
                }))
        {
            return Err(BAD_DATA);
        }
        // The relay needs the offer before ICE gathering. Never forward a
        // local candidate list (or offer a video/data channel).
        if !audio(sdp)
            || sdp.lines().any(|line| {
                line.starts_with("a=candidate:")
                    || line.starts_with("m=") && !line.starts_with("m=audio ")
            })
        {
            return Err(BAD_DATA);
        }
        Ok(Self {
            description: serde_json::json!({"type":"offer", "sdp":sdp}).to_string(),
            browser: "Chrome".into(),
            version: Some(version.to_owned()),
        })
    }
}

#[derive(Clone, Message)]
pub(super) struct Remote {
    #[prost(string, tag = "1")]
    pub description: String,
    #[prost(uint64, optional, tag = "2")]
    pub version: Option<u64>,
    #[prost(message, repeated, tag = "3")]
    pub streams: Vec<Stream>,
}

#[derive(Clone, Message)]
pub(super) struct Stream {
    #[prost(uint32, tag = "1")]
    pub ssrc: u32,
    #[prost(uint32, tag = "2")]
    pub account: u32,
}

impl Remote {
    pub fn sdp(&self, kind: &str) -> Result<(String, Relays)> {
        if self.description.len() > MAX_PUSH {
            return Err(BAD_DATA);
        }
        let mut document: serde_json::Value =
            serde_json::from_str(&self.description).map_err(|_| BAD_DATA)?;
        if document.get("type").and_then(|v| v.as_str()) != Some(kind) {
            return Err(BAD_DATA);
        }
        match document.get_mut("sdp").map(serde_json::Value::take) {
            Some(serde_json::Value::String(sdp)) if audio(&sdp) => {
                let relays = relay(&sdp, kind == "answer")?;
                Ok((sdp, relays))
            }
            _ => Err(BAD_DATA),
        }
    }
}

#[derive(Clone, Message)]
pub(super) struct Session {
    #[prost(uint32, tag = "1")]
    pub ssrc: u32,
    #[prost(uint32, tag = "2")]
    pub client_ip: u32,
    #[prost(uint32, tag = "3")]
    pub client_port: u32,
    #[prost(uint32, tag = "4")]
    pub server_ip: u32,
    #[prost(uint32, tag = "5")]
    pub server_port: u32,
}

impl Session {
    pub fn valid(&self) -> bool {
        self.ssrc != 0
            && self.client_ip != 0
            && self.server_ip != 0
            && (1..=65535).contains(&self.client_port)
            && (1..=65535).contains(&self.server_port)
    }
}

#[derive(Clone, Message)]
pub(super) struct Binding {
    #[prost(fixed64, tag = "1")]
    chat: u64,
    #[prost(uint32, tag = "2")]
    server_ip: u32,
    #[prost(uint32, tag = "3")]
    server_port: u32,
    #[prost(uint32, tag = "4")]
    client_ip: u32,
    #[prost(uint32, tag = "5")]
    client_port: u32,
    #[prost(uint32, tag = "6")]
    ssrc: u32,
    #[prost(string, tag = "7")]
    agent: String,
    #[prost(bool, optional, tag = "8")]
    worklets: Option<bool>,
    #[prost(bool, optional, tag = "9")]
    data_channel: Option<bool>,
    #[prost(bool, optional, tag = "10")]
    receive_video: Option<bool>,
    #[prost(bool, optional, tag = "11")]
    send_video: Option<bool>,
}

#[derive(Clone, Message)]
pub(super) struct Ack {
    #[prost(uint32, tag = "1")]
    server_ip: u32,
    #[prost(uint32, tag = "2")]
    server_port: u32,
    #[prost(uint32, tag = "3")]
    client_ip: u32,
    #[prost(uint32, tag = "4")]
    client_port: u32,
    #[prost(uint64, required, tag = "5")]
    version: u64,
}

impl Connected {
    pub(super) fn binding(&self, chat: u64) -> Binding {
        Binding {
            chat,
            server_ip: self.0.server_ip,
            server_port: self.0.server_port,
            client_ip: self.0.client_ip,
            client_port: self.0.client_port,
            ssrc: self.0.ssrc,
            agent: "DASH (Windows; WebView2)".into(),
            worklets: Some(true),
            data_channel: Some(false),
            receive_video: Some(false),
            send_video: Some(false),
        }
    }

    pub(super) fn ack(&self, version: u64) -> Ack {
        Ack {
            server_ip: self.0.server_ip,
            server_port: self.0.server_port,
            client_ip: self.0.client_ip,
            client_port: self.0.client_port,
            version,
        }
    }
}

#[derive(Clone, Message)]
pub(super) struct Id {
    #[prost(fixed64, tag = "1")]
    pub chat: u64,
}

#[derive(Clone, Message)]
pub(super) struct Requested {
    #[prost(fixed64, tag = "1")]
    pub chat: u64,
    #[prost(fixed64, tag = "2")]
    pub peer: u64,
}

#[derive(Clone, Message)]
pub(super) struct Answer {
    #[prost(fixed64, tag = "1")]
    pub chat: u64,
    #[prost(fixed64, tag = "2")]
    pub peer: u64,
    // Include the explicit false on rejection, per the proto2 request schema.
    #[prost(bool, required, tag = "3")]
    pub accepted: bool,
}

#[derive(Clone, Message)]
pub(super) struct Response {
    #[prost(fixed64, tag = "1")]
    pub chat: u64,
    #[prost(fixed64, tag = "2")]
    pub peer: u64,
    #[prost(bool, tag = "3")]
    pub accepted: bool,
}

#[derive(Clone, Message)]
pub(super) struct Member {
    #[prost(fixed64, tag = "1")]
    pub chat: u64,
    #[prost(fixed64, tag = "2")]
    pub user: u64,
    #[prost(uint64, tag = "3")]
    pub room: u64,
    #[prost(fixed64, tag = "4")]
    pub lower: u64,
    #[prost(fixed64, tag = "5")]
    pub higher: u64,
    #[prost(uint64, tag = "6")]
    pub group: u64,
}

impl Member {
    pub(super) fn matches(&self, owner: u64, peer: u64, chat: u64) -> bool {
        self.chat == chat
            && self.group == 0
            && self.room == 0
            && (self.lower == 0 || self.lower == owner.min(peer))
            && (self.higher == 0 || self.higher == owner.max(peer))
    }
}

#[derive(Clone, Message)]
pub(super) struct Ended {
    #[prost(fixed64, tag = "1")]
    pub chat: u64,
    #[prost(fixed64, tag = "2")]
    pub lower: u64,
    #[prost(fixed64, tag = "3")]
    pub higher: u64,
    #[prost(uint64, tag = "4")]
    pub room: u64,
    #[prost(uint64, tag = "5")]
    pub group: u64,
}

impl Ended {
    pub(super) fn matches(&self, owner: u64, peer: u64, chat: u64) -> bool {
        self.chat == chat
            && self.group == 0
            && self.room == 0
            && (self.lower == 0 || self.lower == owner.min(peer))
            && (self.higher == 0 || self.higher == owner.max(peer))
    }
}

#[derive(Clone, Message)]
pub(super) struct Leave {
    #[prost(fixed64, tag = "1")]
    pub peer: u64,
    #[prost(fixed64, tag = "2")]
    pub chat: u64,
}

#[derive(Clone, Message)]
pub(super) struct Status {
    #[prost(fixed64, tag = "1")]
    pub chat: u64,
    #[prost(fixed64, tag = "2")]
    pub owner: u64,
    #[prost(bool, required, tag = "3")]
    pub muted: bool,
    #[prost(bool, required, tag = "4")]
    pub deafened: bool,
    #[prost(bool, required, tag = "5")]
    pub no_mic: bool,
    #[prost(int32, tag = "6")]
    pub rate: i32,
    #[prost(bool, required, tag = "7")]
    pub video: bool,
}
