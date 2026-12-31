// Modified by Aurelia; see README.
use reqwest::Client;

use crate::Error;

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct ContentServer {
    pub r#type: String,
    pub source_id: u64,
    pub cell_id: Option<u32>,
    pub load: u32,
    pub weighted_load: f64,
    pub num_entries_in_client_list: u32,
    pub host: String,
    pub vhost: String,
    pub https_support: String,
    pub priority_class: u32,
    #[serde(default)]
    pub realm: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ContentServerDirectoryInner {
    pub servers: Vec<ContentServer>,
}

#[derive(Debug, Deserialize)]
struct ContentServerDirectory {
    pub response: ContentServerDirectoryInner,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct CDNServer {
    pub r#type: String,
    pub https: bool,
    pub host: String,
    pub vhost: String,
    pub port: u16,
    pub cell_id: u32,
    pub load: u32,
    pub weighted_load: f64,
    pub auth_token: Option<String>,
}

impl CDNServer {
    /// Otherwise reqwest derives the Host header from the request URL.
    pub(crate) fn host_override(&self) -> Option<&str> {
        (!self.vhost.is_empty() && !self.vhost.eq_ignore_ascii_case(&self.host))
            .then_some(self.vhost.as_str())
    }
}

/// Largest accepted server-list body.
pub const MAX_SERVER_LIST_LEN: usize = 4 << 20;

pub async fn get_servers_for_steam_pipe(cell_id: u32) -> Result<Vec<CDNServer>, Error> {
    let response = Client::new()
        .get("https://api.steampowered.com/IContentServerDirectoryService/GetServersForSteamPipe/v1/")
        .query(&[("cell_id", cell_id)])
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(Error::Request(format!(
            "server list returned HTTP {}",
            response.status()
        )));
    }
    let body = crate::cdn::inner::read_paced(response, None, MAX_SERVER_LIST_LEN).await?;
    let servers = prefer_https(parse_server_list(&body)?);
    if servers.is_empty() {
        return Err(Error::Request("empty Steam content server list".into()));
    }
    Ok(servers)
}

/// Parse GetServersForSteamPipe's JSON.
fn parse_server_list(body: &[u8]) -> Result<Vec<CDNServer>, Error> {
    let directory: ContentServerDirectory = serde_json::from_slice(body)
        .map_err(|e| Error::Request(format!("bad server list: {e}")))?;
    Ok(directory
        .response
        .servers
        .into_iter()
        .filter(|server| {
            let ty = server.r#type.as_str();
            let valid_type =
                ty.eq_ignore_ascii_case("CDN") || ty.eq_ignore_ascii_case("SteamCache");
            let is_china = server.host.contains("steamchina")
                || server.vhost.contains("steamchina")
                || server.host.contains("cs.steampowered.com")
                || server
                    .realm
                    .as_deref()
                    .is_some_and(|r| r.eq_ignore_ascii_case("steamchina"));
            valid_type && !is_china
        })
        .map(|server| {
            let https = supports_https(&server.https_support);
            CDNServer {
                r#type: server.r#type,
                https,
                host: server.host,
                vhost: server.vhost,
                port: if https { 443 } else { 80 },
                cell_id: server.cell_id.unwrap_or(0),
                load: server.load,
                weighted_load: server.weighted_load,
                auth_token: None,
            }
        })
        .collect())
}

/// Whether `https_support` allows TLS.
pub fn supports_https(https_support: &str) -> bool {
    matches!(https_support, "mandatory" | "optional")
}

/// A refusal applies to one route. The same endpoint can serve other virtual hosts.
pub(crate) fn distinct_servers(mut servers: Vec<CDNServer>) -> Vec<CDNServer> {
    let mut seen = std::collections::HashSet::new();
    servers.retain(|server| {
        let effective_host = server.host_override().unwrap_or(&server.host);
        seen.insert((
            server.https,
            server.host.to_ascii_lowercase(),
            server.port,
            effective_host.to_ascii_lowercase(),
        ))
    });
    servers
}

/// Keep HTTPS servers when any exist.
pub fn prefer_https(servers: Vec<CDNServer>) -> Vec<CDNServer> {
    if servers.iter().any(|s| s.https) {
        servers.into_iter().filter(|s| s.https).collect()
    } else {
        if !servers.is_empty() {
            tracing::warn!("No HTTPS content servers; using plain HTTP");
        }
        servers
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_server_list() {
        let raw = br#"{"response":{"servers":[{"type":"CDN","source_id":1,"cell_id":5,"load":1,"weighted_load":2,"num_entries_in_client_list":1,"host":"a.example","vhost":"a.example","https_support":"mandatory","priority_class":0}]}}"#;
        let servers = parse_server_list(raw).unwrap();
        assert_eq!(servers.len(), 1);
        assert!(servers[0].https);
        assert_eq!(servers[0].weighted_load, 2.0);
        assert!(parse_server_list(b"not json").is_err());
    }

    #[test]
    fn accepts_fractional_steam_pipe_load_without_rounding() {
        // CContentServerDirectory_ServerInfo.weighted_load is a float.
        let raw = br#"{"response":{"servers":[{"type":"CDN","source_id":1,"cell_id":5,"load":1,"weighted_load":178.75,"num_entries_in_client_list":1,"host":"a.example","vhost":"a.example","https_support":"mandatory","priority_class":0}]}}"#;
        let servers = parse_server_list(raw).unwrap();
        assert_eq!(servers[0].weighted_load, 178.75);
    }

    fn server(host: &str, https: bool) -> CDNServer {
        CDNServer {
            r#type: "CDN".into(),
            https,
            host: host.into(),
            vhost: host.into(),
            port: if https { 443 } else { 80 },
            cell_id: 0,
            load: 0,
            weighted_load: 0.0,
            auth_token: None,
        }
    }

    #[test]
    fn optional_and_mandatory_mean_https() {
        assert!(supports_https("mandatory"));
        assert!(supports_https("optional"));
        assert!(!supports_https("none"));
        assert!(!supports_https(""));
    }

    #[test]
    fn repeats_of_one_endpoint_do_not_consume_the_retry_budget() {
        let unique = distinct_servers(vec![
            server("a", true),
            server("A", true),
            server("a", false),
            server("b", true),
        ]);
        assert_eq!(
            unique
                .iter()
                .map(|s| (s.host.as_str(), s.port))
                .collect::<Vec<_>>(),
            [("a", 443), ("a", 80), ("b", 443)]
        );
    }

    #[test]
    fn retries_keep_distinct_virtual_hosts_and_schemes_on_one_endpoint() {
        let route = |https, vhost: &str| CDNServer {
            vhost: vhost.into(),
            port: 8443,
            ..server("edge.example", https)
        };
        let unique = distinct_servers(vec![
            route(true, "first.example"),
            route(true, "FIRST.example"),
            route(true, "second.example"),
            route(true, ""),
            route(true, "EDGE.example"),
            route(false, "first.example"),
        ]);
        assert_eq!(
            unique
                .iter()
                .map(|s| (s.https, s.host_override()))
                .collect::<Vec<_>>(),
            [
                (true, Some("first.example")),
                (true, Some("second.example")),
                (true, None),
                (false, Some("first.example")),
            ]
        );
    }

    #[test]
    fn https_servers_win_when_present() {
        let kept = prefer_https(vec![server("a", false), server("b", true)]);
        assert_eq!(
            kept.iter().map(|s| s.host.as_str()).collect::<Vec<_>>(),
            ["b"]
        );
    }

    #[test]
    fn plain_http_only_when_nothing_else() {
        assert_eq!(prefer_https(vec![server("a", false)]).len(), 1);
    }
}
