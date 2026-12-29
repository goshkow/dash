//! A single Steam Cloud copy. Signed paths and headers stay in this request.
use dash_cm::cloud::Download;
use flate2::{Crc, Decompress, FlushDecompress, Status};
use reqwest::{
    header::{HeaderMap, HeaderName, HeaderValue, CONTENT_ENCODING, CONTENT_RANGE},
    Client, StatusCode, Url,
};
use sha1::{Digest, Sha1};
use std::time::Duration;

const LIMIT: u64 = 128 * 1024 * 1024;
const ADDRESS: &str = "Адрес загрузки Steam Cloud не поддерживается.";
const HEADERS: &str = "Недопустимые заголовки Steam Cloud.";
const SIZE: &str = "Размер копии не совпадает с данными Steam.";
const ZIP: &str = "Архив Steam Cloud повреждён или не поддерживается.";
const NETWORK: &str = "Не удалось получить копию из Steam Cloud.";
type CopyResult<T> = Result<T, &'static str>;

// S3 is shared by unrelated tenants. Match individual Steam buckets, never
// the whole AWS domain or a user-controlled bucket with a similar prefix.
fn cloud_host(host: &str) -> bool {
    matches!(
        host,
        "cloud-1.steamusercontent.com"
            | "cloud-2.steamusercontent.com"
            | "cloud-3.steamusercontent.com"
            | "cloud-4.steamusercontent.com"
            | "steamuserimages-a.akamaihd.net"
            | "steamcloud-dub.s3.amazonaws.com"
            | "steamcloud-dub.s3.dualstack.eu-west-1.amazonaws.com"
            | "steamcloud-frf.s3.dualstack.eu-central-1.amazonaws.com"
            | "steamcloud-sg.s3.dualstack.ap-southeast-1.amazonaws.com"
            | "steamcloud-tyo.s3.dualstack.ap-northeast-1.amazonaws.com"
            | "steamcloud-us-east.s3.dualstack.us-east-1.amazonaws.com"
            | "steamcloud-us-west3.s3.dualstack.us-west-2.amazonaws.com"
    )
}

fn endpoint(host: &str, path: &str) -> CopyResult<Url> {
    if host.len() > 253 || !host.is_ascii() || path.len() > 16 * 1024 {
        return Err(ADDRESS);
    }
    let host = host
        .strip_suffix(":443")
        .unwrap_or(host)
        .to_ascii_lowercase();
    if !cloud_host(&host)
        || !path.starts_with('/')
        || path.starts_with("//")
        || !path
            .bytes()
            .all(|c| c.is_ascii_graphic() && c != b'\\' && c != b'#')
    {
        return Err(ADDRESS);
    }
    let resource = path.split('?').next().ok_or(ADDRESS)?;
    if resource.len() < 2 {
        return Err(ADDRESS);
    }
    for (i, _) in path.match_indices('%') {
        let hex = path.get(i + 1..i + 3).ok_or(ADDRESS)?;
        if !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(ADDRESS);
        }
        let byte = u8::from_str_radix(hex, 16).map_err(|_| ADDRESS)?;
        if byte.is_ascii_control() || (i < resource.len() && matches!(byte, b'/' | b'\\')) {
            return Err(ADDRESS);
        }
    }
    // URL normalization would change the signed resource, e.g. for dot segments.
    let exact = format!("https://{host}{path}");
    let url = Url::parse(&exact).map_err(|_| ADDRESS)?;
    if url.as_str() != exact
        || url.host_str() != Some(host.as_str())
        || url.port_or_known_default() != Some(443)
    {
        return Err(ADDRESS);
    }
    Ok(url)
}

fn request_headers(pairs: &[(String, String)]) -> CopyResult<HeaderMap> {
    let mut headers = HeaderMap::new();
    if pairs.len() > 16 {
        return Err(HEADERS);
    }
    for (name, value) in pairs {
        if name.len() > 64
            || value.len() > 4096
            || value.is_empty()
            || value.trim() != value
            || !value.bytes().all(|c| c == b' ' || c.is_ascii_graphic())
        {
            return Err(HEADERS);
        }
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| HEADERS)?;
        match name.as_str() {
            "accept"
            | "if-match"
            | "if-unmodified-since"
            | "x-amz-date"
            | "x-amz-content-sha256" => {}
            "accept-encoding" if value.eq_ignore_ascii_case("identity") => {}
            _ => return Err(HEADERS),
        }
        let mut value = HeaderValue::from_str(value).map_err(|_| HEADERS)?;
        value.set_sensitive(true);
        if headers.insert(name, value).is_some() {
            return Err(HEADERS);
        }
    }
    Ok(headers)
}

fn sizes(plan: &Download) -> CopyResult<(usize, usize)> {
    if plan.bytes > LIMIT || plan.raw_bytes > LIMIT {
        return Err("Размер копии Steam Cloud превышает 128 МиБ.");
    }
    if plan.bytes == 0 && plan.raw_bytes != 0 {
        return Err(SIZE);
    }
    Ok((plan.bytes as usize, plan.raw_bytes as usize))
}

fn check_response(
    status: StatusCode,
    headers: &HeaderMap,
    length: Option<u64>,
    expected: u64,
) -> CopyResult<()> {
    if status != StatusCode::OK
        || headers.contains_key(CONTENT_RANGE)
        || headers
            .get_all(CONTENT_ENCODING)
            .iter()
            .any(|v| !v.as_bytes().eq_ignore_ascii_case(b"identity"))
    {
        return Err(NETWORK);
    }
    if length.is_some_and(|n| n != expected) {
        return Err(SIZE);
    }
    Ok(())
}

pub(crate) async fn fetch(plan: Download) -> Result<Vec<u8>, &'static str> {
    let (size, raw) = sizes(&plan)?;
    let url = endpoint(&plan.host, &plan.path)?;
    let headers = request_headers(&plan.headers)?;
    let client = Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_proxy()
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(240))
        .build()
        .map_err(|_| NETWORK)?;
    let mut response = client
        .get(url)
        .headers(headers)
        .send()
        .await
        .map_err(|_| NETWORK)?;
    check_response(
        response.status(),
        response.headers(),
        response.content_length(),
        plan.bytes,
    )?;
    let mut data = Vec::new();
    data.try_reserve_exact(size)
        .map_err(|_| "Недостаточно памяти для копии.")?;
    while let Some(chunk) = response.chunk().await.map_err(|_| NETWORK)? {
        if chunk.len() > size - data.len() {
            return Err(SIZE);
        }
        data.extend_from_slice(&chunk);
    }
    let sha1 = plan.sha1;
    tokio::task::spawn_blocking(move || verify(data, size, raw, sha1))
        .await
        .map_err(|_| NETWORK)?
}

fn verify(data: Vec<u8>, size: usize, raw: usize, sha1: [u8; 20]) -> CopyResult<Vec<u8>> {
    if data.len() != size {
        return Err(SIZE);
    }
    let plain = if size == raw {
        data
    } else {
        unpack(&data, raw)?
    };
    let digest: [u8; 20] = Sha1::digest(&plain).into();
    if digest != sha1 {
        return Err("Контрольная сумма копии не совпадает с данными Steam.");
    }
    Ok(plain)
}

fn short(data: &[u8], at: usize) -> CopyResult<u16> {
    let bytes = data.get(at..at + 2).ok_or(ZIP)?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn word(data: &[u8], at: usize) -> CopyResult<u32> {
    let bytes = data.get(at..at + 4).ok_or(ZIP)?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

// Steam wraps a compressed save in a single-entry ZIP. Check the directory
// against its local record and never interpret the member name as a disk path.
fn unpack(data: &[u8], raw: usize) -> CopyResult<Vec<u8>> {
    let (archive, end) = data.split_at(data.len().checked_sub(22).ok_or(ZIP)?);
    if &end[..12] != b"PK\x05\x06\0\0\0\0\x01\0\x01\0" || short(end, 20)? != 0 {
        return Err(ZIP);
    }
    let offset = word(end, 16)? as usize;
    let (local, dir) = archive.split_at_checked(offset).ok_or(ZIP)?;
    if dir.len() != word(end, 12)? as usize
        || !dir.starts_with(b"PK\x01\x02")
        || !local.starts_with(b"PK\x03\x04")
        || short(dir, 34)? != 0
        || word(dir, 42)? != 0
        || word(dir, 24)? as usize != raw
    {
        return Err(ZIP);
    }
    let name = short(dir, 28)? as usize;
    let flags = short(dir, 8)?;
    let method = short(dir, 10)?;
    // Only the deflate level, optional data descriptor and UTF-8 name flags.
    if flags & !0x080e != 0
        || !matches!(method, 0 | 8)
        || name == 0
        || dir.len() != 46 + name + short(dir, 30)? as usize + short(dir, 32)? as usize
        || short(local, 26)? as usize != name
        || local.get(30..30 + name) != Some(&dir[46..46 + name])
        || local[6..10] != dir[8..12]
    {
        return Err(ZIP);
    }
    let start = 30 + name + short(local, 28)? as usize;
    let (packed, tail) = local
        .get(start..)
        .ok_or(ZIP)?
        .split_at_checked(word(dir, 20)? as usize)
        .ok_or(ZIP)?;
    let fields = &dir[16..28];
    if flags & 8 == 0 {
        if !tail.is_empty() || &local[14..26] != fields {
            return Err(ZIP);
        }
    } else if (tail != fields && tail.strip_prefix(b"PK\x07\x08") != Some(fields))
        || (local[14..26] != [0; 12] && &local[14..26] != fields)
    {
        return Err(ZIP);
    }

    let mut output = Vec::new();
    output
        .try_reserve_exact(raw.max(1))
        .map_err(|_| "Недостаточно памяти для копии.")?;
    if method == 0 {
        if packed.len() != raw {
            return Err(SIZE);
        }
        output.extend_from_slice(packed);
    } else {
        output.resize(raw.max(1), 0);
        let mut decoder = Decompress::new(false);
        let status = decoder
            .decompress(packed, &mut output, FlushDecompress::Finish)
            .map_err(|_| ZIP)?;
        if status != Status::StreamEnd
            || decoder.total_in() != packed.len() as u64
            || decoder.total_out() != raw as u64
        {
            return Err(ZIP);
        }
        output.truncate(raw);
    }
    let mut crc = Crc::new();
    crc.update(&output);
    if crc.sum() != word(dir, 16)? {
        return Err(ZIP);
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const CLOUD: &str = "cloud-3.steamusercontent.com";
    const EU: &str = "steamcloud-frf.s3.dualstack.eu-central-1.amazonaws.com";

    #[test]
    fn signed_paths_keep_their_origin_and_query() {
        let path = "/saved/data%20one?X-Amz-Credential=a%2Fb&test=one+two";
        assert_eq!(
            endpoint(EU, path).unwrap().as_str(),
            format!("https://{EU}{path}")
        );
        assert_eq!(
            endpoint(&format!("{CLOUD}:443"), path).unwrap().host_str(),
            Some(CLOUD)
        );
        for host in [
            "cloud-3.steamusercontent.com.invalid",
            "notcloud-3.steamusercontent.com",
            "cloud-3.steamusercontent.com@localhost",
            "localhost@cloud-3.steamusercontent.com",
            "cloud-3.steamusercontent.com:80",
            "cloud-3.steamusercontent.com.",
            "user.s3.dualstack.eu-central-1.amazonaws.com",
            "127.0.0.1",
            "[::1]",
            "",
        ] {
            assert_eq!(endpoint(host, path), Err(ADDRESS));
        }
        for path in [
            "",
            "/",
            "relative",
            "//other.invalid",
            "/a#x",
            "/a\\b",
            "/a\r\nb",
            "/a/../b",
            "/a/%2e%2E/b",
            "/%2fother",
            "/%5cother",
            "/%00",
            "/%",
            "/a?bad=%0d%0a",
            "/bad path",
        ] {
            assert_eq!(endpoint(CLOUD, path), Err(ADDRESS));
        }
    }

    #[test]
    fn header_allowlist_rejects_credentials_and_request_overrides() {
        for name in [
            "Host",
            "COOKIE",
            "authorization",
            "Proxy-Authorization",
            "Connection",
            "Content-Length",
            "Transfer-Encoding",
            "Range",
            "Referer",
            "X-HTTP-Method-Override",
            "Accept-Encoding",
            "X-Amz-Security-Token",
            "X-Unexpected",
            " Accept",
        ] {
            assert!(request_headers(&[(name.into(), "test".into())]).is_err());
        }
        assert!(request_headers(&[("If-Match".into(), "x\r\nbad".into())]).is_err());
        assert!(
            request_headers(&[("Accept".into(), "a".into()), ("accept".into(), "b".into())])
                .is_err()
        );
        assert!(request_headers(&[("Accept-Encoding".into(), "identity".into())]).is_ok());
    }

    #[test]
    fn only_a_full_unencoded_response_can_carry_a_copy() {
        let mut headers = HeaderMap::new();
        assert_eq!(check_response(StatusCode::OK, &headers, None, 4), Ok(()));
        assert_eq!(
            check_response(StatusCode::OK, &headers, Some(3), 4),
            Err(SIZE)
        );
        for status in [
            StatusCode::FOUND,
            StatusCode::PARTIAL_CONTENT,
            StatusCode::FORBIDDEN,
        ] {
            assert_eq!(check_response(status, &headers, Some(4), 4), Err(NETWORK));
        }
        headers.insert(CONTENT_RANGE, HeaderValue::from_static("bytes 0-3/8"));
        assert!(check_response(StatusCode::OK, &headers, Some(4), 4).is_err());
        headers.remove(CONTENT_RANGE);
        headers.append(CONTENT_ENCODING, HeaderValue::from_static("identity"));
        assert!(check_response(StatusCode::OK, &headers, Some(4), 4).is_ok());
        headers.append(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        assert!(check_response(StatusCode::OK, &headers, Some(4), 4).is_err());
    }

    #[test]
    fn limits_and_sha1_apply_to_unwrapped_saves_too() {
        let mut plan = Download {
            host: CLOUD.into(),
            path: "/save".into(),
            headers: vec![],
            bytes: LIMIT,
            raw_bytes: LIMIT,
            sha1: [0; 20],
        };
        assert!(sizes(&plan).is_ok());
        plan.bytes += 1;
        assert!(sizes(&plan).is_err());
        plan.bytes = 8;
        plan.raw_bytes += 1;
        assert!(sizes(&plan).is_err());
        let save = b"PK\x03\x04save";
        let sha = Sha1::digest(save).into();
        assert_eq!(verify(save.to_vec(), 8, 8, sha).unwrap(), save.as_slice());
        assert!(verify(save.to_vec(), 9, 8, sha).is_err());
        assert!(verify(save.to_vec(), 8, 8, [0; 20]).is_err());
        assert!(verify(vec![], 0, 0, Sha1::digest([]).into())
            .unwrap()
            .is_empty());
    }

    // Generate a single record, optionally with a streaming data descriptor.
    fn zip(save: &[u8], descriptor: bool) -> Vec<u8> {
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(save).unwrap();
        let packed = encoder.finish().unwrap();
        let mut crc = Crc::new();
        crc.update(save);
        let mut local = vec![0; 30];
        local[..4].copy_from_slice(b"PK\x03\x04");
        local[4] = 20;
        local[6] = if descriptor { 8 } else { 0 };
        local[8] = 8;
        local[14..18].copy_from_slice(&crc.sum().to_le_bytes());
        local[18..22].copy_from_slice(&(packed.len() as u32).to_le_bytes());
        local[22..26].copy_from_slice(&(save.len() as u32).to_le_bytes());
        local[26] = 1;
        let mut dir = vec![0; 46];
        dir[..4].copy_from_slice(b"PK\x01\x02");
        dir[6..32].copy_from_slice(&local[4..30]);
        if descriptor {
            local[14..26].fill(0);
        }
        local.push(b'f');
        local.extend_from_slice(&packed);
        if descriptor {
            local.extend_from_slice(b"PK\x07\x08");
            local.extend_from_slice(&dir[16..28]);
        }
        dir.push(b'f');
        let mut end = vec![0; 22];
        end[..4].copy_from_slice(b"PK\x05\x06");
        end[8] = 1;
        end[10] = 1;
        end[12..16].copy_from_slice(&(dir.len() as u32).to_le_bytes());
        end[16..20].copy_from_slice(&(local.len() as u32).to_le_bytes());
        [local, dir, end].concat()
    }

    #[test]
    fn steam_zip_checks_the_decompressed_payload_and_exact_sizes() {
        let save = vec![7; 128 * 1024];
        let sha = Sha1::digest(&save).into();
        for descriptor in [true, false] {
            let data = zip(&save, descriptor);
            assert_eq!(
                verify(data.clone(), data.len(), save.len(), sha).unwrap(),
                save
            );
            assert!(verify(data.clone(), data.len(), save.len(), [0; 20]).is_err());
            assert!(unpack(&data, save.len() - 1).is_err());
            assert!(unpack(&data, save.len() + 1).is_err());
            let mut undersized = data.clone();
            let dir = data.len() - 22 - 47;
            undersized[dir + 24..dir + 28].copy_from_slice(&16u32.to_le_bytes());
            let at = if descriptor { dir - 4 } else { 22 };
            undersized[at..at + 4].copy_from_slice(&16u32.to_le_bytes());
            assert!(unpack(&undersized, 16).is_err());
        }
    }

    #[test]
    fn malformed_zip_never_returns_partial_data() {
        let data = zip(b"save", false);
        for len in 0..data.len() {
            assert!(unpack(&data[..len], 4).is_err());
        }
        let dir = data.len() - 22 - 47;
        let mut bad = data.clone();
        bad[14] ^= 1;
        bad[dir + 16] ^= 1;
        assert!(unpack(&bad, 4).is_err());
        let mut encrypted = data.clone();
        encrypted[6] = 1;
        encrypted[dir + 8] = 1;
        assert!(unpack(&encrypted, 4).is_err());
        for at in [
            0,
            8,
            26,
            28,
            30,
            dir,
            dir + 28,
            dir + 42,
            data.len() - 12,
            data.len() - 6,
        ] {
            let mut bad = data.clone();
            bad[at] ^= 0xff;
            assert!(unpack(&bad, 4).is_err());
        }
    }
}
