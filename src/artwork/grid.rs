//! SteamGridDB v2. Called on a GPUI worker only on explicit user requests.
use super::Slot;
use reqwest::{Client, StatusCode};
use serde_json::Value;
use std::{sync::LazyLock, time::Duration};
use url::Url;

mod credentials;
#[cfg(test)]
mod tests;

type Reply<T> = Result<T, &'static str>;
const API: &str = "https://www.steamgriddb.com/api/v2/";
const CDN: &str = "https://cdn2.steamgriddb.com/";
const LIMIT: usize = 6;
const NETWORK: &str = "Нет связи со SteamGridDB. Повторите попытку позже.";
const INVALID: &str = "Не удалось прочитать ответ SteamGridDB.";
const BAD_IMAGE: &str = "Не удалось загрузить изображение SteamGridDB.";
const BAD_KEY: &str = "SteamGridDB не принял ключ API. Проверьте ключ в профиле SteamGridDB.";
const NOT_FOUND: &str = "Игра не найдена в SteamGridDB. Попробуйте поиск по названию.";
pub(super) const MISSING: &str = "Подключите SteamGridDB, чтобы выбрать оформление";

#[derive(Clone)]
pub(crate) struct Item {
    pub id: u64,
    pub thumb: String,
    pub url: String,
    pub author: String,
    pub width: u32,
    pub height: u32,
}

pub(crate) struct Page {
    pub items: Vec<Item>,
    pub more: bool,
    pub title: String,
}

#[derive(Clone)]
pub(crate) struct Match {
    pub id: u64,
    pub name: String,
}

pub(super) fn configured() -> bool {
    credentials::read().is_ok()
}

pub(super) fn connect(key: &str) -> Reply<()> {
    let key = key.trim();
    if !credentials::valid(key) {
        return Err(BAD_KEY);
    }
    // Verify against a fixed public game, without sending the user's library.
    // A failed check must leave any previously connected key intact.
    game_info(key, 220, None)?;
    credentials::save(key)
}

pub(super) fn disconnect() -> Reply<()> {
    credentials::delete()
}

fn endpoint(parts: &[&str]) -> Reply<Url> {
    let mut url = Url::parse(API).map_err(|_| INVALID)?;
    url.path_segments_mut()
        .map_err(|_| INVALID)?
        .pop_if_empty()
        .extend(parts);
    Ok(url)
}

fn search_url(title: &str) -> Reply<Url> {
    let title = title.trim();
    if matches!(title, "" | "." | "..") || title.len() > 512 || title.chars().any(char::is_control)
    {
        return Err("Введите название игры для поиска.");
    }
    endpoint(&["search", "autocomplete", title])
}

fn game_url(steam: u32, game: Option<u64>) -> Reply<Url> {
    match game {
        Some(0) => Err(NOT_FOUND),
        Some(id) => endpoint(&["games", "id", &id.to_string()]),
        None if steam != 0 => endpoint(&["games", "steam", &steam.to_string()]),
        None => Err(NOT_FOUND),
    }
}

fn images_url(slot: Slot, id: u64, page: usize) -> Reply<Url> {
    let kind = match slot {
        Slot::Cover => "grids",
        Slot::Hero => "heroes",
        Slot::Logo => "logos",
        Slot::Icon => "icons",
    };
    let mut url = endpoint(&[kind, "game", &id.to_string()])?;
    url.query_pairs_mut()
        .append_pair("types", "static")
        .append_pair("nsfw", "false")
        .append_pair("humor", "false")
        .append_pair("epilepsy", "false")
        .append_pair("limit", &LIMIT.to_string())
        .append_pair("page", &page.to_string());
    match slot {
        Slot::Cover => {
            url.query_pairs_mut().append_pair("dimensions", "600x900");
        }
        Slot::Icon => {
            url.query_pairs_mut().append_pair("mimes", "image/png");
        }
        _ => {}
    }
    Ok(url)
}

fn cdn_url(raw: &str) -> Reply<Url> {
    let path = raw.strip_prefix(CDN).ok_or(BAD_IMAGE)?;
    if path.len() > 512
        || !path.split('/').all(|s| !matches!(s, "" | "." | ".."))
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/_-.".contains(&b))
        || !matches!(
            path.rsplit('.').next(),
            Some("jpg" | "jpeg" | "png" | "webp")
        )
    {
        return Err(BAD_IMAGE);
    }
    Url::parse(raw).map_err(|_| BAD_IMAGE)
}

fn append(body: &mut Vec<u8>, chunk: &[u8], limit: usize) -> Reply<()> {
    if chunk.len() > limit.saturating_sub(body.len()) {
        return Err("Размер ответа SteamGridDB превышает допустимый.");
    }
    body.extend_from_slice(chunk);
    Ok(())
}

fn get(url: Url, key: Option<&str>) -> Reply<Vec<u8>> {
    static CLIENT: LazyLock<Option<Client>> = LazyLock::new(|| {
        Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .user_agent(concat!("DASH/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(16))
            .build()
            .ok()
    });
    if cfg!(any(test, feature = "previews")) {
        return Err(NETWORK);
    }
    let runtime = crate::accounts::service().ok_or(NETWORK)?;
    runtime.block_on(async {
        let client = CLIENT.as_ref().ok_or(NETWORK)?;
        let (request, limit) = match key {
            Some(key) if url.as_str().starts_with(API) => {
                (client.get(url).bearer_auth(key), 512 * 1024)
            }
            Some(_) => return Err(INVALID),
            None => (client.get(url), 16 * 1024 * 1024),
        };
        let mut response = request.send().await.map_err(|_| NETWORK)?;
        match response.status() {
            StatusCode::OK => {}
            StatusCode::UNAUTHORIZED if key.is_some() => return Err(BAD_KEY),
            StatusCode::FORBIDDEN if key.is_some() => {
                return Err("SteamGridDB отказал в доступе. Проверьте права ключа API.")
            }
            StatusCode::NOT_FOUND if key.is_some() => return Err(NOT_FOUND),
            StatusCode::TOO_MANY_REQUESTS => {
                return Err("Слишком много запросов к SteamGridDB. Попробуйте позже.");
            }
            _ if key.is_none() => return Err(BAD_IMAGE),
            _ => return Err(NETWORK),
        }
        let mut body = Vec::new();
        while let Some(bytes) = response.chunk().await.map_err(|_| NETWORK)? {
            append(&mut body, &bytes, limit)?;
        }
        Ok(body)
    })
}

fn api(url: Url, key: &str) -> Reply<Value> {
    parse_response(&get(url, Some(key))?)
}

fn parse_response(bytes: &[u8]) -> Reply<Value> {
    let json: Value = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    if json["success"] != true {
        return Err(INVALID);
    }
    Ok(json)
}

fn label(value: &Value) -> String {
    value
        .as_str()
        .unwrap_or_default()
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(180)
        .collect()
}

fn game_match(row: &Value) -> Option<Match> {
    let id = row["id"].as_u64()?;
    let name = label(&row["name"]);
    (id != 0 && !name.is_empty()).then_some(Match { id, name })
}

pub(super) fn search(title: &str) -> Reply<Vec<Match>> {
    let data = api(search_url(title)?, &credentials::read()?)?;
    Ok(data["data"]
        .as_array()
        .ok_or(INVALID)?
        .iter()
        .filter_map(game_match)
        .take(30)
        .collect())
}

fn game_info(key: &str, steam: u32, game: Option<u64>) -> Reply<Match> {
    let data = api(game_url(steam, game)?, key)?;
    game_match(&data["data"])
        .filter(|found| game.is_none_or(|id| id == found.id))
        .ok_or(INVALID)
}

fn item(row: &Value) -> Option<Item> {
    let id = row["id"].as_u64()?;
    let tags = row["tags"].as_array();
    let blocked = ["nsfw", "humor", "epilepsy", "animated"]
        .into_iter()
        .any(|tag| row[tag] == true || tags.is_some_and(|values| values.iter().any(|t| t == tag)));
    if id == 0 || blocked {
        return None;
    }
    let url = cdn_url(row["url"].as_str()?).ok()?;
    let thumb = cdn_url(row["thumb"].as_str().unwrap_or(url.as_str())).ok()?;
    let dimension = |field: &str| u32::try_from(row[field].as_u64().unwrap_or(0)).unwrap_or(0);
    Some(Item {
        id,
        url: url.into(),
        thumb: thumb.into(),
        author: label(&row["author"]["name"]),
        width: dimension("width"),
        height: dimension("height"),
    })
}

fn parse_page(data: &Value, title: String, page: usize) -> Reply<Page> {
    let rows = data["data"].as_array().ok_or(INVALID)?;
    let end = page
        .checked_add(1)
        .and_then(|n| n.checked_mul(LIMIT))
        .ok_or(INVALID)?;
    if data["page"].as_u64().is_some_and(|p| p != page as u64) {
        return Err(INVALID);
    }
    let more = data["total"]
        .as_u64()
        .map_or(rows.len() >= LIMIT, |n| n > end as u64);
    let items = rows.iter().take(LIMIT).filter_map(item).collect();
    Ok(Page { items, more, title })
}

pub(super) fn list(slot: Slot, steam: u32, game: Option<u64>, page: usize) -> Reply<Page> {
    let key = credentials::read()?;
    let found = game_info(&key, steam, game)?;
    let data = api(images_url(slot, found.id, page)?, &key)?;
    parse_page(&data, found.name, page)
}

pub(super) fn download(url: &str) -> Reply<Vec<u8>> {
    let bytes = get(cdn_url(url)?, None)?;
    if !matches!(
        image::guess_format(&bytes),
        Ok(image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::WebP)
    ) {
        return Err(BAD_IMAGE);
    }
    Ok(bytes)
}
