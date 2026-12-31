//! Read-only Steam Cloud metadata over the exact CM login that issued the handle.
//! Wire fields follow steammessages_cloud.steamclient.proto. Enumeration uses
//! https://partner.steamgames.com/doc/webapi/ICloudService#EnumerateUserFiles
//! without extended details. Only a separate, explicit download request obtains
//! a transient HTTPS location. This module never transfers file contents.
use super::{
    CMsgProtoBufHeader, Connection, Duration, EMsg, Mutex, SteamClient, is_person, timeout,
};
use prost::Message;
use std::{
    cmp::Reverse,
    collections::BTreeMap,
    sync::{Arc, Weak},
};
use steam_cm_protocol::{connection::ConnectionState, message::Packet};

const PAGE_SIZE: u32 = 500;
const MAX_FILES: u32 = 32_000;
const MAX_PAGES: usize = 128;
const MAX_REPLY: usize = 2 * 1024 * 1024;
/// Shared limit for both Cloud metadata and downloaded file contents.
pub const MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Clone)]
pub struct Cloud {
    connection: Weak<Mutex<Connection>>,
    owner: u64,
}

impl SteamClient {
    pub fn cloud(&self, owner: u64) -> Option<Cloud> {
        if !is_person(owner) {
            return None;
        }
        Some(Cloud {
            connection: Arc::downgrade(self.connection.as_ref()?),
            owner,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Failure {
    Disconnected,
    Unconfirmed,
    Rejected(i32),
}
type Result<T> = std::result::Result<T, Failure>;

// Keep private filenames out of derived diagnostics, including the wire types.
#[derive(Clone)]
pub struct Listing {
    pub owner: u64,
    pub appid: u32,
    pub files: Vec<File>,
    pub quota: Option<Quota>,
}

#[derive(Clone)]
pub struct File {
    /// Exact, opaque Steam name, never a local filesystem path.
    pub name: String,
    /// Modification time in Unix seconds, when supplied by Steam.
    pub modified: Option<u64>,
    pub bytes: Option<u64>,
}

/// One transient Steam Cloud response. The host, path and headers can carry
/// private credentials. Deliberately neither printable nor clonable.
pub struct Download {
    pub host: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub bytes: u64,
    pub raw_bytes: u64,
    pub sha1: [u8; 20],
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 4096 && !name.chars().any(char::is_control)
}

#[derive(Clone, Copy, PartialEq, Eq, Message)]
pub struct Quota {
    #[prost(uint32, optional, tag = "1")]
    pub used_files: Option<u32>,
    #[prost(uint64, optional, tag = "2")]
    pub used_bytes: Option<u64>,
    #[prost(uint32, optional, tag = "3")]
    pub max_files: Option<u32>,
    #[prost(uint64, optional, tag = "4")]
    pub max_bytes: Option<u64>,
}

impl Quota {
    fn explicitly_zero(&self) -> bool {
        self.used_files == Some(0)
            && self.used_bytes == Some(0)
            && self.max_files == Some(0)
            && self.max_bytes == Some(0)
    }
}

#[derive(Message)]
struct Enumerate {
    #[prost(uint32, required, tag = "1")]
    appid: u32,
    #[prost(bool, required, tag = "2")]
    extended_details: bool,
    #[prost(uint32, required, tag = "3")]
    count: u32,
    #[prost(uint32, required, tag = "4")]
    start_index: u32,
}

#[derive(Message)]
struct Usage {
    #[prost(uint32, required, tag = "1")]
    appid: u32,
}

#[derive(Message)]
#[prost(skip_debug)]
struct Page {
    #[prost(message, repeated, tag = "1")]
    files: Vec<Row>,
    #[prost(uint32, optional, tag = "2")]
    total_files: Option<u32>,
}

#[derive(Message)]
#[prost(skip_debug)]
struct Row {
    #[prost(uint32, optional, tag = "1")]
    appid: Option<u32>,
    #[prost(string, tag = "3")]
    filename: String,
    #[prost(uint64, optional, tag = "4")]
    timestamp: Option<u64>,
    #[prost(uint32, optional, tag = "5")]
    file_size: Option<u32>,
    #[prost(fixed64, optional, tag = "7")]
    creator: Option<u64>,
}

// CCloud_ClientFileDownload_Request / Response. No realm or proxy overrides.
#[derive(Message)]
#[prost(skip_debug)]
struct DownloadRequest {
    #[prost(uint32, required, tag = "1")]
    appid: u32,
    #[prost(string, required, tag = "2")]
    filename: String,
}

#[derive(Message)]
#[prost(skip_debug)]
struct DownloadHeader {
    #[prost(string, tag = "1")]
    name: String,
    #[prost(string, tag = "2")]
    value: String,
}

#[derive(Message)]
#[prost(skip_debug)]
struct DownloadReply {
    #[prost(uint32, optional, tag = "1")]
    appid: Option<u32>,
    #[prost(uint32, optional, tag = "2")]
    file_size: Option<u32>,
    #[prost(uint32, optional, tag = "3")]
    raw_file_size: Option<u32>,
    #[prost(bytes = "vec", tag = "4")]
    sha_file: Vec<u8>,
    #[prost(uint64, optional, tag = "5")]
    time_stamp: Option<u64>,
    #[prost(bool, tag = "6")]
    is_explicit_delete: bool,
    #[prost(string, tag = "7")]
    url_host: String,
    #[prost(string, tag = "8")]
    url_path: String,
    #[prost(bool, tag = "9")]
    use_https: bool,
    #[prost(message, repeated, tag = "10")]
    request_headers: Vec<DownloadHeader>,
    #[prost(bool, tag = "11")]
    encrypted: bool,
}

impl DownloadReply {
    fn checked(self, appid: u32, file: &File) -> Result<Download> {
        let bytes = u64::from(self.file_size.ok_or(Failure::Unconfirmed)?);
        let raw_bytes = u64::from(self.raw_file_size.ok_or(Failure::Unconfirmed)?);
        if self.appid != Some(appid)
            || self.is_explicit_delete
            || self.encrypted
            || !self.use_https
            || self.time_stamp != file.modified
            || !matches!(self.time_stamp, Some(1..))
            || file.bytes != Some(raw_bytes)
            || raw_bytes > MAX_FILE_BYTES
            || bytes > MAX_FILE_BYTES
            || (bytes == 0 && raw_bytes != 0)
        {
            return Err(Failure::Unconfirmed);
        }
        let sha1 = self.sha_file.try_into().map_err(|_| Failure::Unconfirmed)?;
        // Validate the shape only. The HTTPS consumer enforces the trusted
        // Steam domains and verifies the content length and digest.
        let host = self.url_host.strip_suffix(":443").unwrap_or(&self.url_host);
        if host.len() > 253
            || !host.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            })
            || !self.url_path.starts_with('/')
            || self.url_path.starts_with("//")
            || !self
                .url_path
                .bytes()
                .all(|c| c.is_ascii_graphic() && c != b'#' && c != b'\\')
            || self.request_headers.len() > 64
        {
            return Err(Failure::Unconfirmed);
        }
        let mut headers = Vec::with_capacity(self.request_headers.len());
        for DownloadHeader { name, value } in self.request_headers {
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&c))
                || !value.bytes().all(|c| c.is_ascii_graphic() || c == b' ')
                || matches!(
                    name.to_ascii_lowercase().as_str(),
                    "host" | "connection" | "content-length" | "transfer-encoding"
                )
            {
                return Err(Failure::Unconfirmed);
            }
            headers.push((name, value));
        }
        Ok(Download {
            host: self.url_host,
            path: self.url_path,
            headers,
            bytes,
            raw_bytes,
            sha1,
        })
    }
}

#[derive(Clone, Copy)]
enum Read {
    Files,
    Quota,
    ConfirmQuota,
    Download,
}

impl Read {
    fn method(self) -> &'static str {
        match self {
            Self::Files => "Cloud.EnumerateUserFiles#1",
            Self::Quota | Self::ConfirmQuota => "Cloud.ClientGetAppQuotaUsage#1",
            Self::Download => "Cloud.ClientFileDownload#1",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Login {
    owner: u64,
    session: i32,
}

impl Login {
    fn verified(owner: u64, state: &ConnectionState) -> Result<Self> {
        if !is_person(owner) || state.steamid != Some(owner) || state.close_reason.is_some() {
            return Err(Failure::Disconnected);
        }
        Ok(Self {
            owner,
            session: state.client_session_id.ok_or(Failure::Disconnected)?,
        })
    }

    fn decode<T: Message + Default>(self, read: Read, packet: Packet) -> Result<T> {
        if matches!(read, Read::ConfirmQuota) {
            if packet.header.steamid != Some(self.owner)
                || packet.header.client_sessionid != Some(self.session)
            {
                return Err(Failure::Disconnected);
            }
            // Four one-byte tags and four explicit zero varints. Refuse extra
            // fields, including duplicates that could overwrite a nonzero.
            if packet.body.len() != 8 {
                return Err(Failure::Unconfirmed);
            }
        }
        if packet.header.steamid.is_some_and(|id| id != self.owner)
            || packet
                .header
                .client_sessionid
                .is_some_and(|id| id != self.session)
        {
            return Err(Failure::Disconnected);
        }
        if packet.emsg != EMsg::ServiceMethodResponse.raw()
            || packet.body.len() > MAX_REPLY
            || (matches!(read, Read::Download) && packet.body.len() > 64 * 1024)
            || packet
                .target_job_name()
                .is_some_and(|name| name != read.method())
        {
            return Err(Failure::Unconfirmed);
        }
        match packet.header.eresult {
            Some(1) => packet.decode_body::<T>().map_err(|_| Failure::Unconfirmed),
            Some(code) => Err(Failure::Rejected(code)),
            None => Err(Failure::Unconfirmed),
        }
    }
}

#[derive(Default)]
struct Pages {
    total: Option<u32>,
    files: BTreeMap<String, (Option<u64>, Option<u64>)>,
}

impl Pages {
    fn request(&self, appid: u32) -> Enumerate {
        Enumerate {
            appid,
            extended_details: false,
            count: PAGE_SIZE,
            start_index: self.files.len() as u32,
        }
    }

    fn append(&mut self, owner: u64, appid: u32, page: Page) -> Result<bool> {
        let total = page.total_files.ok_or(Failure::Unconfirmed)?;
        if total > MAX_FILES
            || self.total.is_some_and(|expected| expected != total)
            || page.files.len() > PAGE_SIZE as usize
            || self.files.len() + page.files.len() > total as usize
            || (page.files.is_empty() && total != 0)
        {
            return Err(Failure::Unconfirmed);
        }
        self.total = Some(total);
        for row in page.files {
            if row.appid != Some(appid)
                || row.creator.is_some_and(|creator| creator != owner)
                || !valid_name(&row.filename)
            {
                return Err(Failure::Unconfirmed);
            }
            let metadata = (
                row.timestamp.filter(|t| *t > 0),
                row.file_size.map(u64::from),
            );
            if self.files.insert(row.filename, metadata).is_some() {
                return Err(Failure::Unconfirmed);
            }
        }
        Ok(self.files.len() == total as usize)
    }

    fn selected(&self, appid: u32, file: &File) -> Result<DownloadRequest> {
        // The download response does not echo the name. Match the exact wire
        // key and version in this session's freshly completed enumeration.
        if self.total != Some(self.files.len() as u32)
            || self.files.get(&file.name) != Some(&(file.modified, file.bytes))
        {
            return Err(Failure::Unconfirmed);
        }
        Ok(DownloadRequest {
            appid,
            filename: file.name.clone(),
        })
    }

    fn finish(self, owner: u64, appid: u32, quota: Option<Quota>) -> Result<Listing> {
        if self.total != Some(self.files.len() as u32)
            || quota
                .and_then(|q| q.used_files)
                .is_some_and(|n| Some(n) != self.total)
            || (self.files.is_empty() && quota.and_then(|q| q.used_bytes).is_some_and(|n| n != 0))
        {
            return Err(Failure::Unconfirmed);
        }
        let mut files: Vec<_> = self
            .files
            .into_iter()
            .map(|(name, (modified, bytes))| File {
                name,
                modified,
                bytes,
            })
            .collect();
        // Stable ordering retains the name order for equal timestamps.
        files.sort_by_key(|file| Reverse(file.modified));
        Ok(Listing {
            owner,
            appid,
            files,
            quota,
        })
    }
}

impl Cloud {
    pub fn same_session(&self, other: &Self) -> bool {
        self.owner == other.owner && self.connection.ptr_eq(&other.connection)
    }

    async fn login(&self) -> Result<Login> {
        let connection = self.connection.upgrade().ok_or(Failure::Disconnected)?;
        let state = connection.lock().await.state_snapshot().await;
        Login::verified(self.owner, &state)
    }

    async fn call<T: Message + Default>(
        &self,
        login: Login,
        read: Read,
        request: &impl Message,
    ) -> Result<T> {
        let rx = {
            let connection = self.connection.upgrade().ok_or(Failure::Disconnected)?;
            let conn = connection.lock().await;
            if Login::verified(self.owner, &conn.state_snapshot().await)? != login {
                return Err(Failure::Disconnected);
            }
            let header = CMsgProtoBufHeader {
                steamid: Some(login.owner),
                client_sessionid: Some(login.session),
                target_job_name: Some(read.method().into()),
                ..Default::default()
            };
            conn.send_request(EMsg::ServiceMethodCallFromClient, header, request)
                .await
                .map_err(|_| Failure::Disconnected)?
        };
        // Connection routes the matching job ID to this receiver. Do not keep
        // its lock or a strong reference to a signed-out login while waiting.
        let packet = rx
            .await
            .map_err(|_| Failure::Disconnected)?
            .map_err(|_| Failure::Unconfirmed)?;
        login.decode(read, packet)
    }

    async fn enumerate(&self, owner: u64, appid: u32) -> Result<(Login, Pages)> {
        if owner != self.owner || !is_person(owner) {
            return Err(Failure::Disconnected);
        }
        if matches!(appid, 0 | u32::MAX) {
            return Err(Failure::Unconfirmed);
        }
        timeout(Duration::from_secs(14), async {
            let login = self.login().await?;
            let mut pages = Pages::default();
            for _ in 0..MAX_PAGES {
                let page = self.call(login, Read::Files, &pages.request(appid)).await?;
                if pages.append(owner, appid, page)? {
                    return Ok((login, pages));
                }
            }
            Err(Failure::Unconfirmed)
        })
        .await
        .map_err(|_| Failure::Unconfirmed)?
    }

    /// Issue a read-only request for the manually selected version. Recheck
    /// membership without asking Steam for quotas or download links for peers.
    pub async fn download(&self, owner: u64, appid: u32, file: &File) -> Result<Download> {
        if !valid_name(&file.name)
            || !matches!(file.modified, Some(1..))
            || !file.bytes.is_some_and(|bytes| bytes <= MAX_FILE_BYTES)
        {
            return Err(Failure::Unconfirmed);
        }
        let (login, pages) = self.enumerate(owner, appid).await?;
        let request = pages.selected(appid, file)?;
        drop(pages);
        timeout(Duration::from_secs(12), async {
            let reply: DownloadReply = self.call(login, Read::Download, &request).await?;
            if self.login().await? != login {
                return Err(Failure::Disconnected);
            }
            reply.checked(appid, file)
        })
        .await
        .map_err(|_| Failure::Unconfirmed)?
    }

    /// Request quota alone, without enumerating any filenames. Missing limits
    /// or zero usage with available capacity cannot establish absent storage.
    pub async fn confirms_no_storage(&self, owner: u64, appid: u32) -> bool {
        if owner != self.owner || !is_person(owner) || matches!(appid, 0 | u32::MAX) {
            return false;
        }
        timeout(Duration::from_secs(3), async {
            let Ok(login) = self.login().await else {
                return false;
            };
            let Ok(quota) = self
                .call::<Quota>(login, Read::ConfirmQuota, &Usage { appid })
                .await
            else {
                return false;
            };
            quota.explicitly_zero() && self.login().await == Ok(login)
        })
        .await
        .unwrap_or(false)
    }

    /// An empty success requires an explicit zero count. Partial enumeration,
    /// inconsistent pages and a lost session never become empty success.
    pub async fn list(&self, owner: u64, appid: u32) -> Result<Listing> {
        let (login, pages) = self.enumerate(owner, appid).await?;
        let quota = match timeout(
            Duration::from_secs(3),
            self.call::<Quota>(login, Read::Quota, &Usage { appid }),
        )
        .await
        {
            Ok(Ok(quota)) if quota != Quota::default() => Some(quota),
            Ok(Err(Failure::Disconnected)) => return Err(Failure::Disconnected),
            _ => None,
        };
        if timeout(Duration::from_secs(2), self.login())
            .await
            .map_err(|_| Failure::Unconfirmed)??
            != login
        {
            return Err(Failure::Disconnected);
        }
        pages.finish(owner, appid, quota)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: u64 = 0x0110_0001_0000_0012;
    const APP: u32 = 440;
    const LOGIN: Login = Login {
        owner: OWNER,
        session: 55,
    };

    fn row(name: &str, timestamp: Option<u64>) -> Row {
        Row {
            appid: Some(APP),
            filename: name.into(),
            timestamp,
            file_size: Some(0),
            creator: Some(OWNER),
        }
    }

    fn page(total: u32, files: Vec<Row>) -> Page {
        Page {
            files,
            total_files: Some(total),
        }
    }

    fn packet(body: Vec<u8>) -> Packet {
        Packet {
            emsg: EMsg::ServiceMethodResponse.raw(),
            header: CMsgProtoBufHeader {
                eresult: Some(1),
                steamid: Some(OWNER),
                client_sessionid: Some(LOGIN.session),
                ..Default::default()
            },
            body: body.into(),
        }
    }

    fn selection() -> File {
        File {
            name: "%WinSavedGames%/Игры/Slot + 1.sav".into(),
            modified: Some(23),
            bytes: Some(9),
        }
    }

    fn reply() -> DownloadReply {
        DownloadReply {
            appid: Some(APP),
            file_size: Some(4),
            raw_file_size: Some(9),
            sha_file: vec![7; 20],
            time_stamp: Some(23),
            url_host: "cloud.example".into(),
            url_path: "/object?test=1".into(),
            use_https: true,
            ..Default::default()
        }
    }

    #[test]
    fn cloud_download_preserves_exact_name_and_requires_a_complete_fresh_listing() {
        let file = selection();
        let listed = Row {
            file_size: Some(9),
            ..row(&file.name, file.modified)
        };
        let mut pages = Pages::default();
        assert!(!pages.append(OWNER, APP, page(2, vec![listed])).unwrap());
        assert!(pages.selected(APP, &file).is_err());
        assert!(
            pages
                .append(OWNER, APP, page(2, vec![row("other", None)]))
                .unwrap()
        );
        let request = pages.selected(APP, &file).unwrap();
        assert_eq!(Read::Download.method(), "Cloud.ClientFileDownload#1");
        let mut expected = vec![8, 184, 3, 18, file.name.len() as u8];
        expected.extend_from_slice(file.name.as_bytes());
        assert_eq!(request.encode_to_vec(), expected);
        for stale in [
            File {
                name: file.name.to_lowercase(),
                ..file.clone()
            },
            File {
                modified: Some(24),
                ..file.clone()
            },
            File {
                bytes: Some(10),
                ..file.clone()
            },
        ] {
            assert!(pages.selected(APP, &stale).is_err());
        }
        let result = pages.finish(OWNER, APP, None).unwrap();
        assert_eq!(result.files[0].name, file.name);
    }

    #[test]
    fn cloud_download_wire_checks_the_cm_session_and_separate_sizes() {
        let mut body = vec![8, 184, 3, 16, 4, 24, 9, 34, 20];
        body.extend([7; 20]);
        body.extend([40, 23, 48, 0, 58, 13]);
        body.extend_from_slice(b"cloud.example");
        body.extend([
            66, 2, b'/', b'x', 72, 1, 82, 6, 10, 1, b'x', 18, 1, b'y', 88, 0,
        ]);
        let mut stale = packet(body.clone());
        stale.header.client_sessionid = Some(LOGIN.session + 1);
        assert_eq!(
            LOGIN.decode::<DownloadReply>(Read::Download, stale).err(),
            Some(Failure::Disconnected)
        );
        let transfer = LOGIN
            .decode::<DownloadReply>(Read::Download, packet(body))
            .unwrap()
            .checked(APP, &selection())
            .unwrap();
        assert_eq!(transfer.host, "cloud.example");
        assert_eq!(transfer.path, "/x");
        assert_eq!(transfer.headers, [("x".to_string(), "y".to_string())]);
        assert_eq!((transfer.bytes, transfer.raw_bytes), (4, 9));
        assert_eq!(transfer.sha1, [7; 20]);
    }

    #[test]
    fn cloud_download_rejects_changed_deleted_encrypted_or_unverifiable_files() {
        for invalid in [
            DownloadReply {
                appid: Some(APP + 1),
                ..reply()
            },
            DownloadReply {
                appid: None,
                ..reply()
            },
            DownloadReply {
                is_explicit_delete: true,
                ..reply()
            },
            DownloadReply {
                encrypted: true,
                ..reply()
            },
            DownloadReply {
                use_https: false,
                ..reply()
            },
            DownloadReply {
                time_stamp: None,
                ..reply()
            },
            DownloadReply {
                time_stamp: Some(24),
                ..reply()
            },
            DownloadReply {
                file_size: None,
                ..reply()
            },
            DownloadReply {
                file_size: Some(0),
                ..reply()
            },
            DownloadReply {
                file_size: Some(MAX_FILE_BYTES as u32 + 1),
                ..reply()
            },
            DownloadReply {
                raw_file_size: Some(8),
                ..reply()
            },
            DownloadReply {
                raw_file_size: None,
                ..reply()
            },
            DownloadReply {
                sha_file: vec![1; 19],
                ..reply()
            },
            DownloadReply {
                sha_file: vec![1; 21],
                ..reply()
            },
        ] {
            assert_eq!(
                invalid.checked(APP, &selection()).err(),
                Some(Failure::Unconfirmed)
            );
        }
        for size in [MAX_FILE_BYTES, MAX_FILE_BYTES + 1] {
            let file = File {
                bytes: Some(size),
                ..selection()
            };
            let data = DownloadReply {
                raw_file_size: Some(size as u32),
                ..reply()
            };
            assert_eq!(data.checked(APP, &file).is_ok(), size == MAX_FILE_BYTES);
        }
    }

    #[test]
    fn cloud_download_rejects_invalid_transport_metadata() {
        for host in ["", "a@b", "cloud.example:80", "x/y", "x..y"] {
            let response = DownloadReply {
                url_host: host.into(),
                ..reply()
            };
            assert!(response.checked(APP, &selection()).is_err());
        }
        for path in ["", "a", "//example", "/a#b", "/a\rb", "/a\\b"] {
            let response = DownloadReply {
                url_path: path.into(),
                ..reply()
            };
            assert!(response.checked(APP, &selection()).is_err());
        }
        for (name, value) in [("Host", "other"), ("x", "a\r\nb"), ("bad name", "x")] {
            let header = DownloadHeader {
                name: name.into(),
                value: value.into(),
            };
            let response = DownloadReply {
                request_headers: vec![header],
                ..reply()
            };
            assert!(response.checked(APP, &selection()).is_err());
        }
    }

    #[tokio::test]
    async fn cloud_download_requires_the_owner_and_known_file_version_before_any_request() {
        let api = Cloud {
            owner: OWNER,
            connection: Weak::new(),
        };
        assert_eq!(
            api.download(OWNER + 1, APP, &selection()).await.err(),
            Some(Failure::Disconnected)
        );
        assert_eq!(
            api.download(OWNER, APP, &selection()).await.err(),
            Some(Failure::Disconnected)
        );
        assert_eq!(
            api.download(OWNER, 0, &selection()).await.err(),
            Some(Failure::Unconfirmed)
        );
        for invalid in [
            File {
                name: String::new(),
                ..selection()
            },
            File {
                modified: None,
                ..selection()
            },
            File {
                bytes: None,
                ..selection()
            },
            File {
                bytes: Some(MAX_FILE_BYTES + 1),
                ..selection()
            },
        ] {
            assert_eq!(
                api.download(OWNER, APP, &invalid).await.err(),
                Some(Failure::Unconfirmed)
            );
        }
    }

    #[test]
    fn cloud_wire_is_metadata_only_and_decodes_optional_quota() {
        let query = Pages::default().request(APP);
        assert_eq!(Read::Files.method(), "Cloud.EnumerateUserFiles#1");
        assert_eq!(query.encode_to_vec(), [8, 184, 3, 16, 0, 24, 244, 3, 32, 0]);
        assert_eq!(Read::Quota.method(), "Cloud.ClientGetAppQuotaUsage#1");
        assert_eq!(Usage { appid: APP }.encode_to_vec(), [8, 184, 3]);
        let quota = LOGIN
            .decode::<Quota>(Read::Quota, packet(vec![8, 1, 16, 42, 24, 7, 32, 128, 8]))
            .unwrap();
        assert_eq!((quota.used_files, quota.used_bytes), (Some(1), Some(42)));
        assert_eq!((quota.max_files, quota.max_bytes), (Some(7), Some(1024)));
        // A sender may still include a URL. Unknown fields never reach the model.
        let mut wire = row("slot", Some(5)).encode_to_vec();
        let expected = wire.clone();
        wire.extend_from_slice(&[50, 3, 97, 98, 99]);
        assert_eq!(
            Row::decode(wire.as_slice()).unwrap().encode_to_vec(),
            expected
        );
    }

    #[test]
    fn confirms_no_storage_requires_four_explicit_wire_zeroes() {
        let accept = |wire| {
            LOGIN
                .decode::<Quota>(Read::ConfirmQuota, packet(wire))
                .is_ok_and(|q| q.explicitly_zero())
        };
        assert_eq!(Read::ConfirmQuota.method(), Read::Quota.method());
        let zero = vec![8, 0, 16, 0, 24, 0, 32, 0];
        assert!(accept(zero.clone()));
        assert!(accept(vec![32, 0, 8, 0, 16, 0, 24, 0]));
        assert!(!accept(vec![]));
        for field in 0..4 {
            let mut omitted = zero.clone();
            omitted.drain(2 * field..2 * field + 2);
            // Even the normal listing decoder preserves absence as None.
            let partial = LOGIN
                .decode::<Quota>(Read::Quota, packet(omitted.clone()))
                .unwrap();
            assert!(!partial.explicitly_zero());
            assert!(!accept(omitted));
            let mut nonzero = zero.clone();
            nonzero[2 * field + 1] = 1;
            assert!(!accept(nonzero));
        }
        assert!(!accept(vec![8, 0, 16, 0, 24, 0, 24, 0]));
        assert!(!accept(vec![8, 1, 8, 0, 16, 0, 24, 0, 32, 0]));
    }

    #[test]
    fn confirms_no_storage_requires_an_explicit_matching_session_and_success() {
        let reply = || packet(vec![8, 0, 16, 0, 24, 0, 32, 0]);
        let reject = |p| LOGIN.decode::<Quota>(Read::ConfirmQuota, p).is_err();
        for owner in [None, Some(OWNER + 1)] {
            let mut p = reply();
            p.header.steamid = owner;
            assert!(reject(p));
        }
        for session in [None, Some(LOGIN.session + 1)] {
            let mut p = reply();
            p.header.client_sessionid = session;
            assert!(reject(p));
        }
        for result in [None, Some(15)] {
            let mut p = reply();
            p.header.eresult = result;
            assert!(reject(p));
        }
        let mut unrelated = reply();
        unrelated.header.target_job_name = Some(Read::Files.method().into());
        assert!(reject(unrelated));
    }

    #[test]
    fn cloud_empty_success_requires_explicit_consistent_zero() {
        let read = |body| LOGIN.decode::<Page>(Read::Files, packet(body)).unwrap();
        assert_eq!(
            Pages::default().append(OWNER, APP, read(vec![])),
            Err(Failure::Unconfirmed)
        );
        let mut pages = Pages::default();
        assert!(pages.append(OWNER, APP, read(vec![16, 0])).unwrap());
        assert!(pages.finish(OWNER, APP, None).unwrap().files.is_empty());
        let mut pages = Pages::default();
        assert!(pages.append(OWNER, APP, page(0, vec![])).unwrap());
        let conflict = Quota {
            used_files: Some(1),
            ..Default::default()
        };
        assert_eq!(
            pages.finish(OWNER, APP, Some(conflict)).err(),
            Some(Failure::Unconfirmed)
        );
    }

    #[test]
    fn cloud_pagination_orders_newest_first_and_preserves_missing_fields() {
        let mut pages = Pages::default();
        let first = page(4, vec![row("b", Some(9)), row("old", Some(5))]);
        let decoded = LOGIN
            .decode::<Page>(Read::Files, packet(first.encode_to_vec()))
            .unwrap();
        assert!(!pages.append(OWNER, APP, decoded).unwrap());
        assert_eq!(pages.request(APP).start_index, 2);
        let unknown = Row {
            file_size: None,
            creator: None,
            ..row("unknown", None)
        };
        assert!(
            pages
                .append(OWNER, APP, page(4, vec![unknown, row("a", Some(9))]))
                .unwrap()
        );
        let result = pages.finish(OWNER, APP, None).unwrap();
        assert_eq!((result.owner, result.appid), (OWNER, APP));
        assert_eq!(
            result
                .files
                .iter()
                .map(|file| file.name.as_str())
                .collect::<Vec<_>>(),
            ["a", "b", "old", "unknown"]
        );
        assert_eq!(result.files[0].bytes, Some(0));
        assert_eq!(result.files[3].bytes, None);
        assert!(result.quota.is_none());
    }

    #[test]
    fn cloud_rejects_mixed_incomplete_or_repeated_pages() {
        let sample = || row("a", Some(1));
        for bad in [
            Row {
                appid: Some(APP + 1),
                ..sample()
            },
            Row {
                creator: Some(OWNER + 1),
                ..sample()
            },
            Row {
                appid: None,
                ..sample()
            },
            row("bad\nname", None),
        ] {
            assert!(
                Pages::default()
                    .append(OWNER, APP, page(1, vec![bad]))
                    .is_err()
            );
        }
        for bad in [
            page(2, vec![]),
            page(2, vec![sample()]),
            page(3, vec![row("b", None)]),
        ] {
            let mut pages = Pages::default();
            assert!(!pages.append(OWNER, APP, page(2, vec![sample()])).unwrap());
            assert!(pages.append(OWNER, APP, bad).is_err());
        }
        assert!(
            Pages::default()
                .append(OWNER, APP, page(MAX_FILES + 1, vec![sample()]))
                .is_err()
        );
        assert!(
            Pages::default()
                .append(OWNER, APP, page(0, vec![sample()]))
                .is_err()
        );
    }

    #[test]
    fn cloud_rejects_stale_session_wrong_operation_and_non_success() {
        let mut state = ConnectionState {
            steamid: Some(OWNER),
            client_session_id: Some(LOGIN.session),
            ..Default::default()
        };
        assert!(Login::verified(OWNER, &state).unwrap() == LOGIN);
        assert!(Login::verified(OWNER + 1, &state).is_err());
        state.close_reason = Some("fixture".into());
        assert!(Login::verified(OWNER, &state).is_err());
        let check = |packet| LOGIN.decode::<Page>(Read::Files, packet).err();
        let mut wrong = packet(vec![]);
        wrong.header.steamid = Some(OWNER + 1);
        assert_eq!(check(wrong), Some(Failure::Disconnected));
        let mut stale = packet(vec![]);
        stale.header.client_sessionid = Some(LOGIN.session + 1);
        assert_eq!(check(stale), Some(Failure::Disconnected));
        let mut unrelated = packet(vec![]);
        unrelated.header.target_job_name = Some(Read::Quota.method().into());
        assert_eq!(check(unrelated), Some(Failure::Unconfirmed));
        let mut denied = packet(vec![]);
        denied.header.eresult = Some(15);
        assert_eq!(check(denied), Some(Failure::Rejected(15)));
        let mut missing = packet(vec![16, 0]);
        missing.header.eresult = None;
        assert_eq!(check(missing), Some(Failure::Unconfirmed));
        assert_eq!(check(packet(vec![10, 4, 8])), Some(Failure::Unconfirmed));
    }

    #[tokio::test]
    async fn cloud_no_session_never_produces_an_empty_library() {
        let cloud = Cloud {
            owner: OWNER,
            connection: Weak::new(),
        };
        assert_eq!(
            cloud.list(OWNER + 1, APP).await.err(),
            Some(Failure::Disconnected)
        );
        assert_eq!(cloud.list(OWNER, 0).await.err(), Some(Failure::Unconfirmed));
        assert_eq!(
            cloud.list(OWNER, APP).await.err(),
            Some(Failure::Disconnected)
        );
    }
}
