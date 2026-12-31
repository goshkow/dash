use prost::Message;

use crate::{
    connection::{Connection, ConnectionState},
    emsg::EMsg,
    eresult::EResult,
    error::{Error, Result},
    message::Packet,
    protobuf::CMsgProtoBufHeader,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceMethod {
    pub target_job_name: String,
}

impl ServiceMethod {
    pub fn new(target_job_name: impl Into<String>) -> Self {
        Self {
            target_job_name: target_job_name.into(),
        }
    }
}

pub async fn call<Req, Resp>(
    connection: &Connection,
    method: &ServiceMethod,
    request: &Req,
) -> Result<Resp>
where
    Req: Message,
    Resp: Message + Default,
{
    let packet = connection
        .request(
            EMsg::ServiceMethodCallFromClientNonAuthed,
            CMsgProtoBufHeader {
                target_job_name: Some(method.target_job_name.clone()),
                ..Default::default()
            },
            request,
        )
        .await?;

    packet.decode_body::<Resp>()
}

/// Like `call` but uses `ServiceMethodCallFromClient` with the logged-on session
/// headers (steamid + client_sessionid). Required for user-scoped service methods.
pub async fn call_authed<Req, Resp>(
    connection: &Connection,
    state: &ConnectionState,
    method: &ServiceMethod,
    request: &Req,
) -> Result<Resp>
where
    Req: Message,
    Resp: Message + Default,
{
    let packet = connection
        .request(
            EMsg::ServiceMethodCallFromClient,
            CMsgProtoBufHeader {
                steamid: state.steamid,
                client_sessionid: state.client_session_id,
                target_job_name: Some(method.target_job_name.clone()),
                ..Default::default()
            },
            request,
        )
        .await?;

    decode_authed(&packet, state, method)
}

fn decode_authed<Resp: Message + Default>(
    packet: &Packet,
    state: &ConnectionState,
    method: &ServiceMethod,
) -> Result<Resp> {
    // The reader routes by job ID. Steam need not echo the request headers,
    // but any that it does echo must identify the same session and method.
    if packet
        .header
        .steamid
        .is_some_and(|id| Some(id) != state.steamid)
        || packet
            .header
            .client_sessionid
            .is_some_and(|id| Some(id) != state.client_session_id)
        || packet
            .target_job_name()
            .is_some_and(|name| name != method.target_job_name)
    {
        return Err(Error::InvalidResponse("mismatched Steam service reply"));
    }

    // Error replies can have an empty yet perfectly decodable protobuf body.
    // CMsgProtoBufHeader defaults to Fail for eresult and OK for transport_error.
    if packet.emsg != EMsg::ServiceMethodResponse.raw()
        || packet.header.eresult != Some(EResult::Ok as i32)
        || packet
            .header
            .transport_error
            .is_some_and(|code| code != EResult::Ok as i32)
    {
        return Err(Error::InvalidResponse("unsuccessful Steam service reply"));
    }
    packet.decode_body::<Resp>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protobuf::CPlayerGetLastPlayedTimesResponse;

    #[test]
    fn only_a_successful_reply_can_report_empty_playtime() {
        let state = ConnectionState {
            steamid: Some(12),
            client_session_id: Some(34),
            ..Default::default()
        };
        let method = ServiceMethod::new("Player.ClientGetLastPlayedTimes#1");
        let decode = |packet: &Packet| {
            decode_authed::<CPlayerGetLastPlayedTimesResponse>(packet, &state, &method)
        };
        let mut packet = Packet {
            emsg: EMsg::ServiceMethodResponse.raw(),
            header: CMsgProtoBufHeader::default(),
            body: Default::default(),
        };
        for result in [None, Some(0), Some(2), Some(15), Some(16)] {
            packet.header.eresult = result;
            assert!(decode(&packet).is_err());
        }
        packet.header.eresult = Some(1);
        assert!(decode(&packet).unwrap().games.is_empty());
        packet.header.transport_error = Some(16);
        assert!(decode(&packet).is_err());
        packet.header.transport_error = Some(1);
        assert!(decode(&packet).unwrap().games.is_empty());
        packet.header.steamid = Some(13);
        assert!(decode(&packet).is_err());
        packet.header.steamid = state.steamid;
        packet.header.client_sessionid = Some(35);
        assert!(decode(&packet).is_err());
        packet.header.client_sessionid = state.client_session_id;
        packet.header.target_job_name = Some("Player.GetNicknameList#1".into());
        assert!(decode(&packet).is_err());
        packet.header.target_job_name = Some(method.target_job_name.clone());
        assert!(decode(&packet).unwrap().games.is_empty());
        packet.emsg = EMsg::ServiceMethod.raw();
        assert!(decode(&packet).is_err());
    }
}
