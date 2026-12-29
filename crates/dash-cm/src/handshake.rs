//! Connection setup has a separate deadline from the time the player
//! needs to scan a QR. No credentials enter the endpoint retry loop.
use super::*;
use steam_cm_protocol::serverlist::CmServer;

fn candidates(mut servers: Vec<CmServer>) -> Vec<String> {
    // Several otherwise healthy networks block outbound 270xx. Keep the
    // directory's load order within each tier and diversify data centers.
    servers.sort_by_key(|s| !s.endpoint.ends_with(":443"));
    let mut seen = std::collections::HashSet::new();
    let mut primary = Vec::new();
    let mut rest = Vec::new();
    for owner in servers {
        let Some((host, _)) = owner.endpoint.rsplit_once(':') else {
            continue;
        };
        if !seen.insert(owner.endpoint.as_str().to_lowercase()) {
            continue;
        }
        let center = owner.data_center.as_deref().unwrap_or(host);
        if primary.iter().all(|(dc, _)| dc != center) {
            primary.push((center.to_owned(), owner.websocket_url()));
        } else {
            rest.push(owner.websocket_url());
        }
    }
    primary
        .into_iter()
        .map(|(_, uri)| uri)
        .chain(rest)
        .take(4)
        .collect()
}

async fn hello(url: String, want_qr: bool) -> Result<(Connection, Option<qr::QrChallenge>)> {
    let connection = Connection::connect(&url).await?;
    connection
        .send_message(
            EMsg::ClientHello,
            &CMsgProtoBufHeader::default(),
            &CMsgClientHello {
                protocol_version: Some(PROTOCOL_VERSION),
            },
        )
        .await?;
    let challenge = if want_qr {
        Some(
            qr::begin(
                &connection,
                DEFAULT_DEVICE_NAME,
                EAuthTokenPlatformType::KEAuthTokenPlatformTypeSteamClient as i32,
                build_device_details(),
                DEFAULT_WEBSITE_ID,
            )
            .await?,
        )
    } else {
        None
    };
    Ok((connection, challenge))
}

async fn try_candidates<T, F: std::future::Future<Output = Result<T>>>(
    addresses: Vec<String>,
    limit: Duration,
    mut attempt: impl FnMut(String) -> F,
) -> Result<T> {
    let mut cause = Error::Transport("no available CM endpoint".into());
    for address in addresses {
        match timeout(limit, attempt(address)).await {
            Ok(Ok(value)) => return Ok(value),
            Ok(Err(
                e @ (Error::Transport(_)
                | Error::Closed
                | Error::WebSocket(_)
                | Error::Io(_)
                | Error::Http(_)),
            )) => cause = e,
            Ok(Err(e)) => return Err(e),
            Err(_) => cause = Error::Transport("CM handshake deadline".into()),
        }
    }
    Err(cause)
}

pub(super) async fn open(
    directory: &ServerListCache,
    want_qr: bool,
) -> Result<(Connection, Option<qr::QrChallenge>)> {
    let list = match timeout(Duration::from_secs(5), directory.list(false)).await {
        Ok(Ok(list)) => list,
        Ok(Err(Error::Http(_))) | Err(_) => timeout(Duration::from_secs(5), directory.list(true))
            .await
            .map_err(|_| Error::Transport("CM directory deadline".into()))??,
        Ok(Err(e)) => return Err(e),
    };
    try_candidates(candidates(list), Duration::from_secs(4), |url| {
        hello(url, want_qr)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prefer_https_port_then_different_data_centers() {
        let s = |ep: &str, dc: &str| CmServer {
            endpoint: ep.into(),
            data_center: Some(dc.into()),
            legacy_endpoint: None,
            realm: None,
            load: None,
            weighted_load: None,
        };
        assert_eq!(
            candidates(vec![
                s("a:27018", "e"),
                s("a:443", "e"),
                s("a:443", "e"),
                s("b:443", "e"),
                s("c:443", "w")
            ]),
            [
                "wss://a:443/cmsocket/",
                "wss://c:443/cmsocket/",
                "wss://b:443/cmsocket/",
                "wss://a:27018/cmsocket/"
            ]
        );
    }
    #[tokio::test(flavor = "current_thread")]
    async fn a_stalled_handshake_or_disconnect_gets_a_second_endpoint() {
        let value = try_candidates(
            vec!["stall".into(), "closed".into(), "ok".into()],
            Duration::from_millis(12),
            |address| async move {
                match address.as_str() {
                    "stall" => std::future::pending().await,
                    "closed" => Err(Error::Closed),
                    _ => Ok(address),
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(value, "ok");
    }
    #[tokio::test(flavor = "current_thread")]
    async fn refusal_is_final() {
        let mut count = 0;
        let result = try_candidates(
            vec!["first".into(), "second".into()],
            Duration::from_secs(1),
            |_| {
                count += 1;
                std::future::ready(Err::<(), _>(Error::Authentication("declined".into())))
            },
        )
        .await;
        assert!(matches!(result, Err(Error::Authentication(_))));
        assert_eq!(count, 1);
    }
}
