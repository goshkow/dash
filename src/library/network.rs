use super::*;
use std::hash::{DefaultHasher, Hash, Hasher};
pub fn image_cache(u: &str) -> Option<PathBuf> {
    let uri = url::Url::parse(u).ok()?;
    if uri.scheme() != "https"
        || !matches!(
            uri.host_str()?,
            "cdn2.unrealengine.com"
                | "cdn1.epicgames.com"
                | "avatars.steamstatic.com"
                | "avatars.fastly.steamstatic.com"
                | "avatars.akamai.steamstatic.com"
                | "avatars.cloudflare.steamstatic.com"
                | "shared.fastly.steamstatic.com"
                | "shared.akamai.steamstatic.com"
                | "shared.cloudflare.steamstatic.com"
                | "cdn.akamai.steamstatic.com"
                | "clan.fastly.steamstatic.com"
        )
    {
        return None;
    }
    let mut hasher = DefaultHasher::new();
    u.hash(&mut hasher);
    let path = data_path()
        .join("art")
        .join(format!("{:x}.img", hasher.finish()));
    if !path.is_file() {
        // Hero, thumbnail, ambient and parallax may all request the same file.
        static SLOTS: [std::sync::Mutex<()>; 64] = [const { std::sync::Mutex::new(()) }; 64];
        let _fetch = SLOTS[hasher.finish() as usize % 64].lock().ok()?;
        if path.is_file() {
            return Some(path);
        }
        let buf = native::fetch(uri.host_str()?, uri.path(), false)?;
        if image::guess_format(&buf).is_err() {
            return None;
        }
        fs::create_dir_all(path.parent()?).ok()?;
        let tmp = path.with_extension(format!("{}.part", std::process::id()));
        fs::write(&tmp, buf).ok()?;
        if fs::rename(&tmp, &path).is_err() {
            let _ = fs::remove_file(tmp);
            if !path.is_file() {
                return None;
            }
        }
    }
    Some(path)
}
static STORE_SINCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub fn invalidate_store() {
    STORE_SINCE.store(now(), std::sync::atomic::Ordering::Relaxed);
}
// Cache only anonymous, regional storefront documents, never account or profile data.
fn storefront_get(host: &str, path: &str) -> Option<Value> {
    let mut hash = DefaultHasher::new();
    (host, path).hash(&mut hash);
    let dir = data_path().join("store-v2");
    let file = dir.join(format!("{:x}.json", hash.finish()));
    let stamp = file
        .metadata()
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    if now().saturating_sub(stamp) < 7200
        && stamp > STORE_SINCE.load(std::sync::atomic::Ordering::Relaxed)
    {
        if let Some(cached) = fs::read(&file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
        {
            return Some(cached);
        }
    }
    let bytes = native::fetch(host, path, false)?;
    let data: Value = serde_json::from_slice(&bytes).ok()?;
    if data.is_object() && data.get("errors").is_none() {
        let _ = fs::create_dir_all(dir);
        let _ = fs::write(file, bytes);
    }
    Some(data)
}
fn one_line(input: &str) -> String {
    let mut tag = false;
    let clean: String = input
        .chars()
        .filter_map(|ch| match ch {
            '<' => {
                tag = true;
                Some(' ')
            }
            '>' => {
                tag = false;
                Some(' ')
            }
            _ if tag => None,
            _ => Some(ch),
        })
        .collect();
    clean
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
fn hardware(title: &str) -> bool {
    let key = crate::model::normalize(title);
    [
        "steamdeck",
        "steamframe",
        "steammachine",
        "steamcontroller",
        "valveindex",
        "steamlinkhardware",
    ]
    .iter()
    .any(|p| key.starts_with(p))
}
fn get(host: &str, path: &str, auth: bool) -> Option<Value> {
    serde_json::from_slice(&native::fetch(host, path, auth)?).ok()
}
fn api(path: &str) -> Option<Value> {
    get("api.steampowered.com", path, true)
}
pub fn friends(user: u64) -> Option<Vec<Contact>> {
    if user == 0 {
        return None;
    }
    let result = api(&format!(
        "/ISteamUser/GetFriendList/v1/?steamid={user}&relationship=friend"
    ))?;
    let ids: Vec<String> = result["friendslist"]["friends"]
        .as_array()?
        .iter()
        .filter_map(|f| {
            text(&f["steamid"])
                .parse::<u64>()
                .ok()
                .map(|n| n.to_string())
        })
        .collect();
    let mut users = vec![];
    for group in ids.chunks(100) {
        let response = api(&format!(
            "/ISteamUser/GetPlayerSummaries/v2/?steamids={}",
            group.join(",")
        ))?;
        for p in response["response"]["players"].as_array()? {
            if let Some(person) = steam_player(p) {
                users.push(person);
            }
        }
    }
    users.sort_by_cached_key(|f| {
        (
            !f.playing(),
            !f.availability.online(),
            f.name.to_lowercase(),
        )
    });
    Some(users)
}
fn steam_player(p: &Value) -> Option<Contact> {
    use Availability::*;
    let id = text(&p["steamid"]).parse::<u64>().ok()?;
    let name = text(&p["personaname"]).trim();
    if id == 0 || name.is_empty() {
        return None;
    }
    let mut availability = match p["personastate"].as_u64() {
        Some(0) if matches!(p["communityvisibilitystate"].as_u64(), Some(1 | 2)) => Private,
        Some(0) => Offline,
        Some(1) => Online,
        Some(2) => Busy,
        Some(3) => Away,
        Some(4) => Snooze,
        Some(5) => LookingToTrade,
        Some(6) => LookingToPlay,
        _ => Unknown,
    };
    let game = text(&p["gameextrainfo"]).trim();
    let app = text(&p["gameid"]).parse().unwrap_or_default();
    if (!game.is_empty() || app != 0) && !availability.online() {
        availability = Online;
    }
    let mut detail = String::new();
    if availability == Offline {
        if let Some(last) = p["lastlogoff"].as_u64().filter(|&t| t > 0 && t <= now()) {
            detail = format!("Последний выход · {}", age(last));
        }
    }
    let photo_url = ["avatarmedium", "avatarfull", "avatar"]
        .into_iter()
        .map(|k| text(&p[k]))
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    Some(Contact {
        last_played: Default::default(),
        played: Default::default(),
        id,
        name: name.into(),
        game: game.into(),
        app,
        avatar: String::new(),
        availability,
        linked_steam: None,
        photo_url: photo_url.into(),
        detail,
        minutes: 0,
        store: Store::Steam,
    })
}

// Only the public profile of a locally known Steam contact. No cookies or account tokens.
fn read_public_profile(person: &mut Contact, data: &[u8]) -> Option<()> {
    let source = std::str::from_utf8(data).ok()?;
    let doc = roxmltree::Document::parse_with_options(
        source,
        roxmltree::ParsingOptions {
            nodes_limit: 24000,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    let field = |key: &str| {
        root.children()
            .find(|n| n.has_tag_name(key))
            .and_then(|n| n.text())
            .unwrap_or_default()
            .trim()
    };
    if !root.has_tag_name("profile") || field("steamID64").parse::<u64>().ok()? != person.id {
        return None;
    }
    if !field("avatarMedium").is_empty() {
        person.photo_url = field("avatarMedium").into();
    }
    if !field("steamID").is_empty() {
        person.name = field("steamID").into();
    }
    if matches!(
        field("privacyState"),
        "private" | "friendsonly" | "friendsOnly"
    ) {
        person.played.clear();
        person.last_played.clear();
        person.availability = Availability::Private;
        return Some(());
    }
    for game in root
        .descendants()
        .filter(|n| n.has_tag_name("mostPlayedGame"))
    {
        let value = |key: &str| {
            game.children()
                .find(|r| r.has_tag_name(key))
                .and_then(|r| r.text())
                .unwrap_or_default()
                .trim()
        };
        if let Some(app) = value("gameLink")
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .and_then(|id| id.parse::<u32>().ok())
            .filter(|id| *id != 0)
        {
            let minutes = value("hoursOnRecord")
                .replace(',', "")
                .parse::<f32>()
                .map(|h| (h * 60.).round() as u32)
                .unwrap_or_default();
            person.played.insert(format!("steam:{app}"), minutes);
            if value("hoursPlayed")
                .replace(',', ".")
                .parse::<f32>()
                .is_ok_and(|v| v > 0.)
            {
                person
                    .last_played
                    .entry(format!("steam:{app}"))
                    .or_insert(now().saturating_sub(14 * 86400));
            }
        }
    }
    let state = field("onlineState");
    let message = field("stateMessage");
    person.availability = match state {
        "offline" => Availability::Offline,
        "in-game" | "ingame" | "online" => match message {
            "Busy" | "Do Not Disturb" => Availability::Busy,
            "Away" => Availability::Away,
            "Snooze" => Availability::Snooze,
            _ => Availability::Online,
        },
        _ => Availability::Unknown,
    };
    if person.availability.online() {
        if let Some(info) = root.children().find(|n| n.has_tag_name("inGameInfo")) {
            for node in info.children().filter(|n| n.is_element()) {
                let value = node.text().unwrap_or_default().trim();
                match node.tag_name().name() {
                    "gameName" => person.game = value.into(),
                    "gameLink" => {
                        person.app = value
                            .split("/app/")
                            .nth(1)
                            .and_then(|p| p.split('/').next()?.parse().ok())
                            .unwrap_or_default()
                    }
                    _ => {}
                }
            }
        }
        if person.game.is_empty() && matches!(state, "in-game" | "ingame") {
            if let Some((_, name)) = message.split_once("<br") {
                if let Some((_, line)) = name.split_once('>') {
                    person.game = line.split('<').next().unwrap_or_default().trim().to_owned();
                }
            }
        }
    }
    Some(())
}

#[derive(Default)]
pub struct PublicProfile {
    pub member: String,
    pub top: Vec<(u32, String)>,
}
pub fn public_profile(id: u64) -> PublicProfile {
    let mut info = PublicProfile::default();
    let Some(data) = native::fetch(
        "steamcommunity.com",
        &format!("/profiles/{id}/?xml=1"),
        false,
    ) else {
        return info;
    };
    let Ok(xml) = std::str::from_utf8(&data) else {
        return info;
    };
    let Ok(doc) = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            nodes_limit: 24000,
            ..Default::default()
        },
    ) else {
        return info;
    };
    let profile = doc.root_element();
    let value = |key: &str| {
        profile
            .children()
            .find(|e| e.has_tag_name(key))
            .and_then(|e| e.text())
            .unwrap_or_default()
    };
    if value("steamID64").parse::<u64>().ok() != Some(id) || value("privacyState") != "public" {
        return info;
    }
    info.member = value("memberSince").to_owned();
    for row in profile
        .descendants()
        .filter(|n| n.has_tag_name("mostPlayedGame"))
        .take(3)
    {
        let field = |key: &str| {
            row.children()
                .find(|e| e.has_tag_name(key))
                .and_then(|e| e.text())
                .unwrap_or_default()
        };
        if let (Ok(app), name) = (
            field("gameLink")
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or("")
                .parse(),
            field("gameName"),
        ) {
            if !name.is_empty() {
                info.top.push((app, name.to_owned()));
            }
        }
    }
    info
}

fn refresh_presence(person: &mut Contact) {
    person.remember_game();
    person.clear_presence();
    if person.store == Store::Steam && person.id > 76561197960265728 {
        if let Some(data) = native::fetch(
            "steamcommunity.com",
            &format!("/profiles/{}/?xml=1", person.id),
            false,
        ) {
            let _ = read_public_profile(person, &data);
        }
    }
}
#[cfg(test)]
pub fn public_contact(mut person: Contact) -> Contact {
    let previous = person.photo_url.clone();
    refresh_presence(&mut person);
    cache_photo(&mut person, &previous);
    person
}

// A bounded stream avoids blocking GPUI's image/animation workers.
pub fn contact_updates(
    mut people: Vec<Contact>,
    public: bool,
    history: bool,
) -> async_channel::Receiver<Contact> {
    use std::{
        sync::{Arc, Mutex},
        thread,
        time::{Duration, Instant},
    };
    let (tx, rx) = async_channel::bounded(12);
    people.sort_by_key(|p| (p.playing(), p.availability.online(), p.avatar.is_empty()));
    let count = people.len().min(4);
    let queue = Arc::new(Mutex::new(people));
    for n in 0..count {
        let tx = tx.clone();
        let queue = queue.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(n as u64 * 90));
            while !tx.is_closed() {
                let Some(mut f) = queue.lock().unwrap().pop() else {
                    break;
                };
                let start = Instant::now();
                let before = f.avatar.clone();
                let old = if public {
                    f.photo_url.clone()
                } else {
                    String::new()
                };
                if public {
                    refresh_presence(&mut f);
                    if tx.send_blocking(f.clone()).is_err() {
                        break;
                    }
                }
                if public || before.is_empty() {
                    cache_photo(&mut f, &old);
                }
                if f.avatar != before && tx.send_blocking(f.clone()).is_err() {
                    break;
                }
                if history && !public && f.availability != Availability::Private && !tx.is_closed()
                {
                    if let Some(v)=api(&format!("/IPlayerService/GetOwnedGames/v1/?steamid={}&include_played_free_games=true",f.id)){
                        for row in v["response"]["games"].as_array().into_iter().flatten(){
                            if let (Some(id),Some(minutes))=(row["appid"].as_u64(),row["playtime_forever"].as_u64().filter(|&t|t>0)){
                                f.played.insert(format!("steam:{id}"),minutes.min(u32::MAX as u64) as u32);
if let Some(at)=row["rtime_last_played"].as_u64(){f.last_played.insert(format!("steam:{id}"),at);}
                            }
                        }
                        if tx.send_blocking(f).is_err(){break;}
                    }
                }
                if public || history {
                    thread::sleep(Duration::from_millis(400).saturating_sub(start.elapsed()));
                }
            }
        });
    }
    rx
}

pub fn cache_photo(person: &mut Contact, previous: &str) {
    if person.photo_url.is_empty() {
        return;
    }
    if !person.avatar.is_empty()
        && person.photo_url.rsplit('/').next() == previous.rsplit('/').next()
    {
        return;
    }
    if let Some(path) = image_cache(&person.photo_url) {
        person.avatar = path.to_string_lossy().into_owned();
    }
}

pub fn owned(r: &mut Report) {
    if r.user == 0 {
        return;
    }
    let Some(v)=api(&format!("/IPlayerService/GetOwnedGames/v1/?steamid={}&include_appinfo=true&include_played_free_games=true",r.user))else{return};
    for row in v["response"]["games"].as_array().into_iter().flatten() {
        let Some(id) = row["appid"].as_u64().map(|n| n as u32) else {
            continue;
        };
        let title = text(&row["name"]);
        if title.is_empty() || id == 228980 {
            continue;
        }
        let i = index(&mut r.games, id, title, Store::Steam, format!("steam:{id}"));
        let g = &mut r.games[i];
        attach(
            g,
            Launch {
                target: Target::Steam(id),
                dir: PathBuf::new(),
                bytes: 0,
            },
        );
        g.time = g
            .time
            .max(row["playtime_forever"].as_u64().unwrap_or(0) as u32);
        if let Some(mins) = row["playtime_2weeks"].as_u64() {
            g.recent = mins as u32
        }
        g.stamp = g
            .stamp
            .max(row["rtime_last_played"].as_u64().unwrap_or_default());
        if g.key == "custom" {
            super::steam::artwork(&native::steam_folder(), id, g);
        }
    }
}
#[derive(Clone)]
pub struct Story {
    pub timestamp: u64,
    pub title: String,
    pub link: String,
    pub date: String,
    pub image: Option<PathBuf>,
}
#[derive(Default)]
pub struct GameInfo {
    pub description: String,
    pub genres: String,
    pub studio: String,
    pub released: String,
}

pub fn game_info(id: u32, region: Region) -> GameInfo {
    let cc = region.steam();
    let url=format!("/api/appdetails?appids={id}&cc={cc}&l=russian&filters=basic,developers,genres,release_date");
    let Some(value) = storefront_get("store.steampowered.com", &url) else {
        return GameInfo::default();
    };
    let d = &value[id.to_string()]["data"];
    GameInfo {
        description: one_line(text(&d["short_description"])),
        genres: d["genres"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|g| g["description"].as_str())
            .take(3)
            .collect::<Vec<_>>()
            .join("  ·  "),
        studio: text(&d["developers"][0]).into(),
        released: text(&d["release_date"]["date"]).into(),
    }
}
pub fn epic_news() -> Vec<Story> {
    let Some(data) = storefront_get("store-content.ak.epicgames.com", "/api/ru/content/blog")
    else {
        return vec![];
    };
    data.as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let slug = text(&row["slug"]);
            if slug.is_empty() || !slug.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
                return None;
            }
            let timestamp = text(&row["date"])
                .parse::<jiff::Timestamp>()
                .ok()?
                .as_second()
                .max(0) as u64;
            if timestamp > now() {
                return None;
            }
            Some(Story {
                timestamp,
                link: format!("https://store.epicgames.com/ru/news/{slug}"),
                date: age(timestamp),
                title: one_line(text(&row["title"])),
                image: None,
            })
        })
        .collect()
}
pub fn news(id: u32) -> Vec<Story> {
    let mut items = vec![];
    let Some(result)=storefront_get("api.steampowered.com",&format!("/ISteamNews/GetNewsForApp/v2/?appid={id}&count=3&maxlength=440&feeds=steam_community_announcements&l=russian"))else{return items};
    for v in result["appnews"]["newsitems"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let link = text(&v["url"]).replacen("http://", "https://", 1);
        if ![
            "https://store.steampowered.com/",
            "https://steamstore-a.akamaihd.net/",
            "https://steamcommunity.com/",
        ]
        .iter()
        .any(|s| link.starts_with(s))
        {
            continue;
        }
        let contents = text(&v["contents"]);
        let image = contents
            .split_once("{STEAM_CLAN_IMAGE}/")
            .and_then(|(_, tail)| tail.split_once("[/img]"))
            .and_then(|(path, _)| {
                image_cache(&format!(
                    "https://clan.fastly.steamstatic.com/images/{path}"
                ))
            });
        items.push(Story {
            timestamp: v["date"].as_u64().unwrap_or_default(),
            title: text(&v["title"]).into(),
            link,
            date: age(v["date"].as_u64().unwrap_or(0)),
            image,
        });
    }
    items
}
#[derive(Clone)]
pub struct Offer {
    pub tags: Vec<u32>,
    pub intro: String,
    pub poster: Option<&'static str>,
    pub epic: bool,
    pub id: u32,
    pub name: String,
    pub cost: String,
    pub sale: u32,
    pub cover: &'static str,
}
#[derive(Clone)]
pub struct FreeGame {
    pub steam: u32,
    pub ends: u64,
    pub title: String,
    pub url: String,
    pub image: Option<PathBuf>,
}
// Steam supplies minor units and an ISO code or, for StoreBrowse,
// just a formatted price to identify the currency. Never convert a foreign offer.
pub(super) fn steam_amount(
    cc: &str,
    amount: &Value,
    currency: &str,
    label: &str,
) -> Option<String> {
    let label = label.trim();
    let cents = amount.as_u64().or_else(|| amount.as_str()?.parse().ok());
    // Coming-soon and temporarily unpriced titles also have a zero amount.
    // Only an explicit free flag should become a free label.
    if cents == Some(0) {
        return None;
    }
    if cc.eq_ignore_ascii_case("ua") {
        let uah_label = label.contains('₴') || label.contains("UAH") || label.contains("грн");
        let is_uah = if currency.is_empty() {
            uah_label
        } else {
            currency.eq_ignore_ascii_case("UAH") && (label.is_empty() || uah_label)
        };
        if !is_uah {
            return None;
        }
        let n = cents?;
        return Some(if n % 100 == 0 {
            format!("{} ₴", n / 100)
        } else {
            format!("{},{:02} ₴", n / 100, n % 100)
        });
    }
    if !label.is_empty() {
        return Some(label.to_owned());
    }
    let n = cents?;
    (!currency.is_empty()).then(|| format!("{}.{:02} {}", n / 100, n % 100, currency))
}

fn package_price(cc: &str, option: &Value) -> Option<String> {
    steam_amount(
        cc,
        &option["final_price_in_cents"],
        text(&option["currency_code"]),
        text(&option["formatted_final_price"]),
    )
}

#[test]
fn steam_prices_keep_minor_units_and_reject_another_market() {
    use serde_json::json;
    assert_eq!(
        steam_amount("ua", &json!(41900), "UAH", "").as_deref(),
        Some("419 ₴")
    );
    assert_eq!(
        steam_amount("ua", &json!(87960), "UAH", "879,60₴").as_deref(),
        Some("879,60 ₴")
    );
    assert_eq!(
        package_price(
            "ua",
            &json!({"final_price_in_cents":"41900","formatted_final_price":"419,00₴"})
        )
        .as_deref(),
        Some("419 ₴")
    );
    assert_eq!(steam_amount("ua", &json!(0), "UAH", ""), None);
    assert_eq!(steam_amount("ua", &json!(1999), "EUR", ""), None);
    assert_eq!(steam_amount("ua", &json!(1999), "", "19,99 €"), None);
    assert_eq!(steam_amount("ua", &json!(1999), "UAH", "19,99 €"), None);
    assert_eq!(
        steam_amount("nl", &json!(1999), "EUR", "19,99 €").as_deref(),
        Some("19,99 €")
    );
}

pub fn price(app: u32, region: Region) -> Option<String> {
    if app == 0 {
        return None;
    }
    let cc = region.steam();
    let result = get(
        "store.steampowered.com",
        &format!("/api/appdetails?appids={app}&cc={cc}&l=russian&filters=price_overview,is_free"),
        false,
    )?;
    let data = &result[app.to_string()]["data"];
    if data["is_free"] == true {
        return Some("Бесплатно".into());
    }
    let info = &data["price_overview"];
    let cost = steam_amount(
        cc,
        &info["final"],
        text(&info["currency"]),
        text(&info["final_formatted"]),
    )?;
    let sale = info["discount_percent"].as_u64().unwrap_or_default();
    Some(if sale > 0 {
        format!("-{sale}%   ·   {cost}")
    } else {
        cost
    })
}
#[derive(Default, Clone)]
pub struct Storefront {
    pub extra: Vec<Offer>,
    pub offers: Vec<Offer>,
    pub new: Vec<Offer>,
    pub popular: HashMap<u32, usize>,
    pub sale: Vec<Offer>,
    pub best: Vec<Offer>,
    pub coming: Vec<Offer>,
    pub affinity: HashMap<u32, i32>,
    pub chart: Vec<Ranked>,
    pub region: Region,
    pub epic: Vec<FreeGame>,
    pub gifts: Vec<Offer>,
    pub upcoming: Option<(u64, Option<PathBuf>)>,
    pub epic_sales: Vec<EpicSale>,
    pub epic_prices: HashMap<String, String>,
    pub events: Vec<(String, String)>,
    pub seasonal: bool,
    pub event_art: Option<&'static str>,
    pub complete: bool,
}
#[derive(Clone)]
pub struct EpicSale {
    pub offer: Offer,
    pub slug: String,
    pub steam: Option<u32>,
    pub rank: usize,
    pub score: i32,
}
fn modules(root: &Value) -> Vec<&Value> {
    let mut list = vec![];
    for m in root["data"]["Storefront"]["storefrontModulesPaginated"]["modules"]
        .as_array()
        .into_iter()
        .flatten()
    {
        list.push(m);
        list.extend(m["modules"].as_array().into_iter().flatten());
    }
    list
}
fn campaign_link(src: &str) -> Option<String> {
    if !src.starts_with("/browse?")
        && !src.starts_with("/sales-and-specials/")
        && !src.starts_with("/sale/")
    {
        return None;
    }
    let link = url::Url::parse(&format!("https://store.epicgames.com{src}")).ok()?;
    if link.host_str() != Some("store.epicgames.com") || link.path().contains("..") {
        return None;
    }
    Some(format!(
        "com.epicgames.launcher://store{}",
        &link[url::Position::BeforePath..]
    ))
}
impl Storefront {
    fn epic_promos(&mut self, data: &Value, interests: &HashMap<String, i32>) {
        let mut sections = modules(data);
        for m in &sections {
            let title = text(&m["title"]).trim();
            if (title.to_lowercase().contains("распродаж") || text(&m["id"]).contains("-sale"))
                && !matches!(
                    text(&m["id"]),
                    "games-on-sale" | "module-content/breaker-sales-and-specials"
                )
                && !title.is_empty()
                && title.len() <= 210
            {
                if let Some(uri) = campaign_link(text(&m["link"]["src"])) {
                    if !self.events.iter().any(|e| e.1 == uri) {
                        if self.events.is_empty() {
                            if let Some(pic) = m["image"]["src"].as_str().filter(|v| {
                                v.starts_with("https://cdn2.unrealengine.com/")
                                    || v.starts_with("https://cdn1.epicgames.com/")
                            }) {
                                self.event_art = Some(art::remote(
                                    format!("publisher-{pic}"),
                                    [String::new(), pic.into(), String::new()],
                                ));
                            }
                        }
                        self.events.push((title.to_owned(), uri));
                    }
                }
            }
        }
        // The bestseller lists have priority over editorial rows. Maintain Epic's order within each.
        sections.sort_by_key(|m| match text(&m["id"]) {
            "module-content/list-top-sellers" => 0,
            "module-content/most-played" | "most-popular" => 1,
            "games-on-sale" => 2,
            _ => 3,
        });
        let keys: HashMap<_, _> = self
            .listings()
            .map(|o| {
                (
                    crate::model::normalize(&o.name),
                    (o.id, o.cover, self.weight(o)),
                )
            })
            .collect();
        let mut seen = std::collections::HashSet::new();
        let mut tags = HashMap::<u32, i32>::new();
        let mut rows = vec![];
        let offers = sections
            .iter()
            .flat_map(|m| m["offers"].as_array().into_iter().flatten())
            .map(|r| &r["offer"]);
        // Cross-region editorial cards occasionally use another currency.
        let mut currencies = HashMap::<&str, usize>::new();
        for row in offers.clone() {
            let code = text(&row["price"]["totalPrice"]["currencyCode"]);
            if code.len() == 3 && code.bytes().all(|b| b.is_ascii_uppercase()) {
                *currencies.entry(code).or_default() += 1;
            }
        }
        let Some((currency, _)) = currencies.into_iter().max_by_key(|&(code, n)| (n, code)) else {
            return;
        };
        if self.region.epic.is_some_and(|c| c.code() == "us") && currency != "USD" {
            return;
        }
        for item in offers {
            let name = text(&item["title"]).trim();
            let key = crate::model::normalize(name);
            if name.is_empty()
                || item["offerType"] != "BASE_GAME"
                || item["status"] != "ACTIVE"
                || item["isCodeRedemptionOnly"] == true
                || !seen.insert(key.clone())
            {
                continue;
            }
            let steam = keys.get(&key);
            let topics: Vec<u32> = item["tags"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| text(&t["id"]).parse().ok())
                .collect();
            if let Some(value) = interests.get(&key) {
                for tag in &topics {
                    *tags.entry(*tag).or_default() += value;
                }
            }
            let p = &item["price"]["totalPrice"];
            let (Some(original), Some(price)) =
                (p["originalPrice"].as_u64(), p["discountPrice"].as_u64())
            else {
                continue;
            };
            let cost = text(&p["fmtPrice"]["discountPrice"]);
            if !cost.is_empty()
                && p["currencyCode"] == currency
                && (original > 0
                    || item["price"]["totalPrice"]["originalPrice"] == 0
                        && !item["prePurchase"].as_bool().unwrap_or(false))
            {
                self.epic_prices.insert(
                    key.clone(),
                    if price == 0 {
                        "Бесплатно".into()
                    } else {
                        cost.to_owned()
                    },
                );
            }
            if original <= price || price == 0 || cost.is_empty() || p["currencyCode"] != currency {
                continue;
            }
            let sale = (((original - price) as f64 / original as f64) * 100.)
                .round()
                .clamp(1., 99.) as u32;
            let slug = item["catalogNs"]["mappings"]
                .as_array()
                .into_iter()
                .flatten()
                .chain(item["offerMappings"].as_array().into_iter().flatten())
                .find(|m| m["pageType"] == "productHome")
                .map(|m| text(&m["pageSlug"]))
                .unwrap_or_else(|| text(&item["productSlug"]));
            let cover = if let Some(row) = steam {
                row.1
            } else {
                let Some(url) = item["keyImages"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|img| img["type"] == "OfferImageWide")
                    .map(|img| text(&img["url"]))
                else {
                    continue;
                };
                art::remote(
                    format!("epic-deal-{}", text(&item["id"])),
                    [String::new(), url.into(), String::new()],
                )
            };
            let index = rows.len();
            rows.push(EpicSale {
                offer: Offer {
                    tags: topics,
                    intro: String::new(),
                    poster: None,
                    epic: true,
                    id: index as u32,
                    name: name.into(),
                    cost: cost.into(),
                    sale,
                    cover,
                },
                slug: slug.into(),
                steam: steam.map(|s| s.0),
                rank: index,
                score: steam.map_or(0, |s| s.2),
            });
        }
        for r in &mut rows {
            r.score += r.offer.tags.iter().filter_map(|t| tags.get(t)).sum::<i32>();
        }
        let matches: std::collections::HashSet<_> = rows.iter().filter_map(|r| r.steam).collect();
        for r in self
            .offers
            .iter_mut()
            .chain(&mut self.new)
            .chain(&mut self.sale)
            .chain(&mut self.best)
            .chain(&mut self.coming)
        {
            r.epic |= matches.contains(&r.id)
                || self
                    .epic_prices
                    .contains_key(&crate::model::normalize(&r.name));
        }
        self.epic_sales = rows;
    }
}

fn giveaway_end(item: &Value, at: u64) -> Option<u64> {
    let price = &item["price"]["totalPrice"];
    if price["discountPrice"] != 0 {
        return None;
    }
    let stamp = |v: &Value| {
        v.as_str()?
            .parse::<jiff::Timestamp>()
            .ok()
            .map(|t| t.as_second() as u64)
    };
    item["promotions"]["promotionalOffers"]
        .as_array()?
        .iter()
        .flat_map(|group| group["promotionalOffers"].as_array().into_iter().flatten())
        .find_map(|sale| {
            let end = stamp(&sale["endDate"])?;
            (stamp(&sale["startDate"])? <= at
                && at < end
                && sale["discountSetting"]["discountPercentage"] == 0)
                .then_some(end)
        })
}
fn free_to_keep(option: &Value) -> bool {
    option["is_free_to_keep"] == true
        || (option["discount_pct"] == 100
            && option["original_price_in_cents"]
                .to_string()
                .trim_matches('"')
                .parse::<u64>()
                .unwrap_or_default()
                > 0
            && (option["final_price_in_cents"] == "0" || option["final_price_in_cents"] == 0))
}
#[test]
fn giveaway_requires_full_discount() {
    use serde_json::json;
    assert!(!free_to_keep(
        &json!({"is_free":true,"is_free_temporarily":true,"discount_pct":80})
    ));
    assert!(!free_to_keep(&json!({"is_free_license":true})));
    assert!(free_to_keep(
        &json!({"discount_pct":100,"original_price_in_cents":"599","final_price_in_cents":0})
    ));
}
fn steam_gifts(cc: &str) -> Vec<Offer> {
    let path=format!("/search/results/?query&start=0&count=30&category1=998&specials=1&maxprice=free&cc={cc}&l=english&json=1");
    let Some(data) = get("store.steampowered.com", &path, false) else {
        return vec![];
    };
    let ids: Vec<u32> = data["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            text(&row["logo"])
                .split_once("/apps/")?
                .1
                .split('/')
                .next()?
                .parse()
                .ok()
        })
        .collect();
    browse_items(&ids, cc)
        .iter()
        .filter_map(|v| {
            let id = v["appid"].as_u64()? as u32;
            if v["type"] != 0
                || v["is_demo"] == true
                || !(free_to_keep(&v["best_purchase_option"])
                    || v["purchase_options"]
                        .as_array()
                        .is_some_and(|p| p.iter().any(free_to_keep)))
            {
                return None;
            }
            let url = asset(v, &["main_capsule", "header"])?;
            Some(Offer {
                id,
                name: text(&v["name"]).into(),
                sale: 100,
                cost: "Бесплатно".into(),
                tags: vec![],
                intro: String::new(),
                epic: false,
                poster: None,
                cover: art::remote(format!("gift-{id}"), [String::new(), url, String::new()]),
            })
        })
        .collect()
}
pub(crate) fn free_games(region: Region) -> (Vec<FreeGame>, Option<(u64, Option<PathBuf>)>) {
    let mut upcoming = None;
    let cc = region.epic().to_ascii_uppercase();
    let path = format!("/freeGamesPromotions?locale=ru&country={cc}&allowCountries={cc}");
    let mut list = Vec::new();
    if let Some(v) = get("store-site-backend-static.ak.epicgames.com", &path, false) {
        for item in v["data"]["Catalog"]["searchStore"]["elements"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if text(&item["title"])
                .to_ascii_lowercase()
                .contains("mystery")
                || text(&item["title"]).contains("Тайная")
            {
                if let Ok(start) = text(
                    &item["promotions"]["upcomingPromotionalOffers"][0]["promotionalOffers"][0]
                        ["startDate"],
                )
                .parse::<jiff::Timestamp>()
                {
                    if start.as_second() > now() as i64 {
                        let pic = item["keyImages"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .find(|p| p["type"] == "OfferImageWide")
                            .and_then(|p| image_cache(text(&p["url"])));
                        upcoming = Some((start.as_second() as u64, pic));
                    }
                }
                continue;
            }
            let slug = item["productSlug"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| text(&item["offerMappings"][0]["pageSlug"]))
                .trim_end_matches("/home");
            if slug.is_empty()
                || !slug
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == '-' as u8 || b == b'_')
            {
                continue;
            }
            if item["price"]["totalPrice"]["discountPrice"] != 0
                || item["promotions"]["promotionalOffers"]
                    .as_array()
                    .is_none_or(|a| a.is_empty())
            {
                continue;
            }
            let Some(ends) = giveaway_end(item, now()) else {
                continue;
            };
            let image = item["keyImages"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|pic| pic["type"] == "OfferImageWide")
                .and_then(|pic| image_cache(text(&pic["url"])));
            let title = text(&item["title"]);
            let steam =
                search::steam_by_title(title, region.steam(), &crate::model::normalize(title))
                    .and_then(|r| r.steam)
                    .map_or(0, |p| p.0);
            if steam != 0 {
                art::register(format!("steam-{steam}"), Default::default());
            }
            list.push(FreeGame {
                steam,
                ends,
                title: text(&item["title"]).into(),
                url: format!("https://store.epicgames.com/ru/p/{slug}"),
                image,
            });
        }
    }
    (list, upcoming)
}
#[derive(Clone)]
pub struct Ranked {
    pub offer: Offer,
    pub released: u64,
    pub date: String,
}
// Calendar arithmetic in UTC, including end-of-month clamping (31 May -> 28/29 Feb).
pub(crate) fn release_window(at: u64) -> std::ops::RangeInclusive<u64> {
    use jiff::{Timestamp, ToSpan};
    let from = Timestamp::from_second(at as i64)
        .ok()
        .and_then(|v| {
            v.to_zoned(jiff::tz::TimeZone::UTC)
                .checked_sub(3.months())
                .ok()
        })
        .map_or(at, |v| v.timestamp().as_second().max(0) as u64);
    from..=at
}

pub(super) fn browse_items(ids: &[u32], cc: &str) -> Vec<Value> {
    if ids.is_empty() {
        return vec![];
    }
    let input = serde_json::json!({"ids":ids.iter().map(|id|serde_json::json!({"appid":id})).collect::<Vec<_>>(),
        "context":{"language":"russian","country_code":cc.to_ascii_uppercase()},
        "data_request":{"include_assets":true,"include_basic_info":true,"include_tag_count":8,"include_all_purchase_options":true}});
    let query =
        url::form_urlencoded::byte_serialize(input.to_string().as_bytes()).collect::<String>();
    let result = storefront_get(
        "api.steampowered.com",
        &format!("/IStoreBrowseService/GetItems/v1/?input_json={query}"),
    );
    result
        .map(|mut v| {
            v["response"]["store_items"]
                .as_array_mut()
                .map(std::mem::take)
                .unwrap_or_default()
        })
        .unwrap_or_default()
}
pub(super) fn asset(item: &Value, slots: &[&str]) -> Option<String> {
    let a = &item["assets"];
    let file = slots
        .iter()
        .find_map(|k| a[*k].as_str().filter(|v| !v.is_empty()))?;
    let path = a["asset_url_format"].as_str()?.replace("${FILENAME}", file);
    Some(format!(
        "https://shared.fastly.steamstatic.com/store_item_assets/{path}"
    ))
}

// StoreBrowse can omit logos even when Steam ships one in library_assets_full.
pub(crate) fn hashed_logo(id: u32) -> Option<PathBuf> {
    let v = storefront_get("api.steamcmd.net", &format!("/v1/info/{id}"))?;
    let logos =
        &v["data"][id.to_string()]["common"]["library_assets_full"]["library_logo"]["image"];
    ["russian", "english"]
        .iter()
        .filter_map(|&lang| logos[lang].as_str())
        .filter(|p| {
            p.len() < 150
                && !p.contains("..")
                && p.ends_with(".png")
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_./-".contains(&b))
        })
        .find_map(|file| {
            image_cache(&format!(
                "https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{id}/{file}"
            ))
        })
}

fn art_index(id: u32) -> PathBuf {
    data_path().join("art").join(format!("steam-{id}.json"))
}
pub(crate) fn cached_steam_art(id: u32) -> Option<[String; 3]> {
    let path = art_index(id);
    if path
        .metadata()
        .ok()?
        .modified()
        .ok()?
        .elapsed()
        .ok()?
        .as_secs()
        > 7 * 86400
    {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}
pub(crate) fn steam_art(id: u32) -> Option<[String; 3]> {
    let v = browse_items(&[id], "us")
        .into_iter()
        .find(|v| v["appid"].as_u64() == Some(id as u64))?;
    let urls = [
        asset(&v, &["library_capsule", "library_capsule_2x"]),
        asset(&v, &["library_hero", "main_capsule", "header"]),
        asset(&v, &["library_logo", "logo"]),
    ]
    .map(Option::unwrap_or_default);
    let path = art_index(id);
    if let (Some(dir), Ok(data)) = (path.parent(), serde_json::to_vec(&urls)) {
        if fs::create_dir_all(dir).is_ok() {
            let _ = fs::write(path, data);
        }
    }
    Some(urls)
}

impl Storefront {
    pub fn listings(&self) -> impl Iterator<Item = &Offer> {
        self.offers
            .iter()
            .chain(&self.new)
            .chain(&self.best)
            .chain(&self.coming)
            .chain(&self.sale)
            .chain(self.chart.iter().map(|rank| &rank.offer))
            .chain(&self.extra)
    }
    pub fn weight(&self, item: &Offer) -> i32 {
        item.tags
            .iter()
            .filter_map(|id| self.affinity.get(id))
            .sum()
    }
    fn enrich(&mut self, cc: &str, interests: &[(u32, i32)]) {
        let mut ids: Vec<_> = self.listings().map(|o| o.id).collect();
        let mut seen_ids = std::collections::HashSet::new();
        ids.retain(|id| seen_ids.insert(*id));
        for &(id, _) in interests {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        // Steam's regional best-selling discounted games, in the order supplied by Steam.
        let mut rank = HashMap::new();
        if let Some(v)=storefront_get("store.steampowered.com",&format!("/search/results/?query&start=0&count=168&filter=topsellers&category1=998&specials=1&cc={cc}&l=russian&json=1")){
            for (n,item) in v["items"].as_array().into_iter().flatten().enumerate(){
                if let Some(id)=text(&item["logo"]).split("/apps/").nth(1).and_then(|s|s.split('/').next()).and_then(|s|s.parse::<u32>().ok()){
                    rank.insert(id,n);
                    if !ids.contains(&id){ids.push(id);}
                }
            }
        }
        let mut assets = HashMap::new();
        for batch in ids.chunks(108) {
            std::thread::scope(|scope| {
                let jobs: Vec<_> = batch
                    .chunks(36)
                    .map(|chunk| scope.spawn(move || browse_items(chunk, cc)))
                    .collect();
                for job in jobs {
                    for v in job.join().unwrap_or_default() {
                        if let Some(id) = v["appid"].as_u64() {
                            assets.insert(id as u32, v);
                        }
                    }
                }
            });
        }
        let excluded = |id: u32| {
            assets.get(&id).is_some_and(|v| {
                hardware(text(&v["name"]))
                    || v["content_descriptorids"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|d| *d == 3 || *d == 4)
            })
        };
        for group in [
            &mut self.offers,
            &mut self.new,
            &mut self.best,
            &mut self.coming,
        ] {
            group.retain(|o| !excluded(o.id));
        }
        let mut known: std::collections::HashSet<_> = self.listings().map(|o| o.id).collect();
        for &id in &ids {
            if !rank.contains_key(&id) || !known.insert(id) || excluded(id) {
                continue;
            }
            let Some(v) = assets.get(&id) else {
                continue;
            };
            let price = &v["best_purchase_option"];
            let sale = price["discount_pct"].as_u64().unwrap_or_default() as u32;
            let name = text(&v["name"]);
            let Some(cost) = package_price(cc, price) else {
                continue;
            };
            let Some(url) = asset(v, &["main_capsule", "header"]) else {
                continue;
            };
            if sale == 0 || hardware(name) || name.is_empty() {
                continue;
            }
            self.sale.push(Offer {
                id,
                name: name.into(),
                sale,
                cost,
                intro: String::new(),
                tags: vec![],
                poster: None,
                epic: false,
                cover: art::remote(format!("deal-{id}"), [String::new(), url, String::new()]),
            });
        }
        self.popular = rank;
        let tags = |v: &Value| {
            v["tagids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|val| val.as_u64().map(|n| n as u32))
                .collect::<Vec<_>>()
        };
        for &(id, weight) in interests {
            if let Some(item) = assets.get(&id) {
                for tag in tags(item) {
                    *self.affinity.entry(tag).or_default() += weight;
                }
            }
        }
        let epic = search::catalog_keys();
        for o in self
            .offers
            .iter_mut()
            .chain(&mut self.new)
            .chain(&mut self.best)
            .chain(&mut self.coming)
            .chain(&mut self.sale)
        {
            o.epic = epic.contains(&crate::model::normalize(&o.name));
            let Some(v) = assets.get(&o.id) else { continue };
            if o.cost == "В Steam" {
                let package = &v["best_purchase_option"];
                if v["is_free"] == true
                    || package["is_free_license"] == true
                    || package["is_free_to_keep"] == true
                {
                    o.cost = "Бесплатно".into();
                } else if let Some(price) = package_price(cc, package) {
                    o.cost = price;
                }
            }
            o.tags = tags(v);
            o.intro = one_line(text(&v["basic_info"]["short_description"]));
            if let Some(poster) = asset(v, &["library_capsule", "library_capsule_2x"]) {
                let (hero, logo) = banner_art(v, o.id);
                o.poster = Some(art::remote(format!("pick-{}", o.id), [poster, hero, logo]));
            }
        }
    }
}

// Only an unlettered library hero gets an overlay. Store capsules contain
// their own typography and are the fallback when the publisher has no logo.
fn banner_art(v: &Value, id: u32) -> (String, String) {
    if let Some(hero) = asset(v, &["library_hero", "library_hero_2x"]) {
        let logo = asset(v, &["library_logo", "logo"]).unwrap_or_else(|| {
            format!(
                "https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{id}/logo.png"
            )
        });
        (hero, logo)
    } else {
        (
            asset(
                v,
                &["main_capsule_2x", "header_2x", "main_capsule", "header"],
            )
            .unwrap_or_default(),
            String::new(),
        )
    }
}
pub(crate) fn major_releases(cc: &str) -> Vec<Ranked> {
    let at = now();
    // Stable URLs let successive launches share the two-hour storefront cache.
    let bucket = at / 7200 * 7200;
    let input = serde_json::json!({
        "context": {"country_code": cc.to_ascii_uppercase(), "language": "russian"},
        "query": {"count": 100, "sort": 10, "filters": {
            "global_long_term_top_n_sellers": 100,
            "released_only": true, "type_filters": {"include_games": true},
            "content_descriptors_excluded": [3,4],
            "release_date_filter": {"release_date_type": 1,
                "start_date": *release_window(bucket).start(), "end_date": bucket+7200}
        }},
        "data_request": {"include_assets":true, "include_release":true,"include_reviews":true,
            "include_tag_count":8, "include_basic_info":true, "include_all_purchase_options":true}
    });
    let query =
        url::form_urlencoded::byte_serialize(input.to_string().as_bytes()).collect::<String>();
    let path = format!("/IStoreQueryService/Query/v1/?input_json={query}");
    let Some(data) = storefront_get("api.steampowered.com", &path) else {
        return Vec::new();
    };
    releases(&data["response"]["store_items"], at, cc)
}

// Require a priced standalone package in this market. Some free games offer
// paid bundles or upgrades, so a price string alone is not proof of purchase.
fn paid_base_game(row: &Value) -> bool {
    let option = &row["best_purchase_option"];
    let amount = &option["final_price_in_cents"];
    let cents = amount.as_u64().or_else(|| amount.as_str()?.parse().ok());
    if !matches!(cents, Some(1..))
        || option["packageid"].as_u64().unwrap_or_default() == 0
        || option["bundleid"].as_u64().unwrap_or_default() != 0
        || option["must_purchase_as_set"] == true
        || option["is_free_to_keep"] == true
        || option["is_free_license"] == true
        || option["discount_pct"].as_u64().unwrap_or_default() >= 100
        || text(&option["formatted_final_price"]).trim().is_empty()
        || [
            "is_free",
            "is_free_temporarily",
            "is_demo",
            "is_playtest",
            "is_dlc",
            "is_free_weekend",
        ]
        .iter()
        .any(|k| row[*k] == true)
    {
        return false;
    }
    // A standalone prologue can have the same item type as a retail game.
    [text(&row["name"]), text(&option["purchase_option_name"])]
        .iter()
        .all(|s| {
            let name = s.to_lowercase();
            !name.split(|c: char| !c.is_alphanumeric()).any(|part| {
                matches!(
                    part,
                    "demo"
                        | "playtest"
                        | "prologue"
                        | "trial"
                        | "dlc"
                        | "демо"
                        | "демоверсия"
                        | "пролог"
                        | "плейтест"
                )
            }) && ![
                "free to play",
                "free edition",
                "starter pack",
                "early access",
                "open beta",
                "closed beta",
                "пробная версия",
                "ранний доступ",
            ]
            .iter()
            .any(|token| name.contains(token))
        })
}

// Neither an update, nor a store relisting, nor graduation from early
// access may reset the original release date of the game.
fn first_launch(row: &Value) -> Option<u64> {
    let release = &row["release"];
    if row["type"] != 0
        || row["item_type"] != 0
        || row["visible"] != true
        || row["is_coming_soon"] == true
        || release["is_coming_soon"] == true
        || release["is_early_access"] == true
        || release["release_from_early_access_date"]
            .as_u64()
            .unwrap_or(0)
            > 0
        || row["parent_appid"].as_u64().unwrap_or(0) > 0
        || !paid_base_game(row)
        || row["reviews"]["summary_filtered"]["review_count"]
            .as_u64()
            .unwrap_or_default()
            < 1000
        || row["content_descriptorids"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|d| *d == 3 || *d == 4)
    {
        return None;
    }
    let mut launch = release["steam_release_date"].as_u64().filter(|v| *v > 0)?;
    for key in ["original_release_date", "original_steam_release_date"] {
        if let Some(date) = release[key].as_u64().filter(|v| *v > 0) {
            launch = launch.min(date);
        }
    }
    Some(launch)
}

fn releases(rows: &Value, at: u64, cc: &str) -> Vec<Ranked> {
    let mut ids = std::collections::HashSet::new();
    let mut names = std::collections::HashSet::new();
    let dates = release_window(at);
    rows.as_array().into_iter().flatten().filter_map(|row|{
        let id=u32::try_from(row["appid"].as_u64()?).ok()?;
        let name=text(&row["name"]).trim();
        let released=first_launch(row)?;
        if id==0 || name.is_empty() || hardware(name) || !dates.contains(&released)
            || row["release"]["steam_release_date"].as_u64()?>at
            || !ids.insert(id) || !names.insert(crate::model::normalize(name)){return None;}
        let poster=asset(row,&["library_capsule","library_capsule_2x"]).unwrap_or_else(||
            format!("https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{id}/library_600x900.jpg"));
        let (hero,logo)=banner_art(row,id);
        let cover=art::remote(format!("release-{id}"),[poster,hero,logo]);
        let price=&row["best_purchase_option"];
        let cost=package_price(cc, price)?;
        let offer=Offer{id,name:name.to_string(),cover,poster:Some(cover),
            epic:false,sale:price["discount_pct"].as_u64().unwrap_or_default() as u32,
            cost,intro:one_line(text(&row["basic_info"]["short_description"])),
            tags:row["tagids"].as_array().into_iter().flatten().filter_map(|v|v.as_u64().map(|t|t as u32)).collect()};
        Some(Ranked{offer,released,date:release_label(released)})
    }).collect()
}
fn release_label(stamp: u64) -> String {
    let date = jiff::Timestamp::from_second(stamp as i64)
        .unwrap()
        .to_zoned(jiff::tz::TimeZone::UTC)
        .date();
    let months = [
        "янв", "фев", "мар", "апр", "мая", "июн", "июл", "авг", "сен", "окт", "ноя", "дек",
    ];
    format!("{} {}", date.day(), months[date.month() as usize - 1])
}

#[test]
fn ranking_uses_original_launch_and_only_popular_full_games() {
    use serde_json::json;
    let at = 1717113600u64; // 31 May 2024
    let min = *release_window(at).start();
    assert_eq!(min, 1709164800);
    assert_eq!(release_label(min), "29 фев");
    let row = |id: u32, time: u64| {
        json!({"appid":id,"name":format!("Game {id}"),"type":0,"item_type":0,
        "visible":true,"best_purchase_option":{"packageid":55,"final_price_in_cents":"1999","formatted_final_price":"19,99 €"},"release":{"steam_release_date":time},"reviews":{"summary_filtered":{"review_count":1000}}})
    };
    let mut rows = vec![
        row(7, min),
        row(1, min - 1),
        row(2, at + 1),
        row(3, at),
        row(7, at),
        row(5, 0),
    ];
    for (index, (path, value)) in [
        ("/type", json!(4)),
        ("/type", json!(8)),
        ("/item_type", json!(2)),
        ("/release/is_coming_soon", json!(true)),
        ("/release/is_early_access", json!(true)),
        ("/release/release_from_early_access_date", json!(at)),
        ("/release/original_release_date", json!(min - 10)),
        ("/release/original_steam_release_date", json!(min - 10)),
        ("/reviews/summary_filtered/review_count", json!(999)),
        ("/parent_appid", json!(101)),
        ("/name", json!("A Game: Demo")),
        ("/name", json!("Пролог - игра")),
        ("/is_free", json!(true)),
        ("/is_demo", json!(true)),
        ("/is_free_weekend", json!(true)),
        ("/best_purchase_option", Value::Null),
        ("/best_purchase_option/final_price_in_cents", json!("0")),
        ("/best_purchase_option/final_price_in_cents", json!(0)),
        (
            "/best_purchase_option/final_price_in_cents",
            json!("unknown"),
        ),
        ("/best_purchase_option/bundleid", json!(1)),
        ("/best_purchase_option/is_free_license", json!(true)),
        ("/best_purchase_option/is_free_to_keep", json!(true)),
        (
            "/best_purchase_option/purchase_option_name",
            json!("Game Trial"),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let mut bad = row(40 + index as u32, at);
        let (prefix, k) = path.rsplit_once('/').unwrap();
        bad.pointer_mut(prefix).unwrap()[k] = value;
        rows.push(bad);
    }
    let list = releases(&json!(rows), at, "nl");
    assert_eq!(list.iter().map(|r| r.offer.id).collect::<Vec<_>>(), [7, 3]);
    assert!(!release_window(at + 1).contains(&min));
}

fn featured(region: Region) -> Storefront {
    let mut page = Storefront {
        region,
        ..Default::default()
    };
    let cc = region.steam();
    let path = format!("/api/featuredcategories/?cc={cc}&l=russian");
    if let Some(v) = storefront_get("store.steampowered.com", &path) {
        for (key, group) in [
            ("specials", &mut page.offers),
            ("new_releases", &mut page.new),
            ("top_sellers", &mut page.best),
            ("coming_soon", &mut page.coming),
        ] {
            let mut seen = std::collections::HashSet::new();
            let mut names = std::collections::HashSet::new();
            for item in v[key]["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|v| v["type"] == 0)
            {
                let Some(id) = item["id"].as_u64() else {
                    continue;
                };
                let name = text(&item["name"]).trim();
                if name.is_empty()
                    || hardware(name)
                    || !seen.insert(id)
                    || !names.insert(name.to_lowercase())
                {
                    continue;
                }
                let Some(url) = ["large_capsule_image", "header_image"]
                    .into_iter()
                    .filter_map(|f| item[f].as_str())
                    .find(|u| u.starts_with("https://"))
                else {
                    continue;
                };
                let cost = steam_amount(cc, &item["final_price"], text(&item["currency"]), "")
                    .unwrap_or_else(|| "В Steam".into());
                group.push(Offer {
                    tags: vec![],
                    intro: String::new(),
                    poster: None,
                    epic: false,
                    id: id as u32,
                    name: text(&item["name"]).into(),
                    cost,
                    sale: item["discount_percent"].as_u64().unwrap_or(0) as u32,
                    cover: crate::art::remote(
                        format!("deal-{id}"),
                        [String::new(), url.into(), String::new()],
                    ),
                });
                if group.len() == if key == "new_releases" { 20 } else { 10 } {
                    break;
                }
            }
        }
    }
    page
}
pub fn store_stream(
    region: Region,
    interests: &[(u32, i32)],
    local_tastes: &HashMap<String, i32>,
    publish: impl Fn(Storefront),
) {
    let cc = region.steam();
    std::thread::scope(|scope| {
        let ranks = scope.spawn(|| major_releases(cc));
        let layout = scope.spawn(|| {
            storefront_get(
                "store-site-backend-static.ak.epicgames.com",
                &format!(
                    "/storefrontLayout?locale=ru&country={}",
                    region.epic().to_ascii_uppercase()
                ),
            )
        });
        let season = scope.spawn(|| {
            native::store_header(&format!("/?l=russian&cc={cc}")).is_some_and(|html| {
                html.split_once("<body ")
                    .and_then(|(_, part)| part.split_once('>'))
                    .is_some_and(|(body, _)| body.contains("seasonal_sale"))
            })
        });
        let gifts = scope.spawn(|| steam_gifts(cc));
        let free = scope.spawn(|| free_games(region));
        let mut page = featured(region);
        publish(page.clone());
        page.enrich(cc, interests);
        page.chart = ranks.join().unwrap_or_default();
        let epic_titles = search::catalog_keys();
        for row in &mut page.chart {
            row.offer.epic = epic_titles.contains(&crate::model::normalize(&row.offer.name));
        }
        if !layout.is_finished() || !free.is_finished() {
            publish(page.clone());
        }
        if let Ok(Some(v)) = layout.join() {
            page.epic_promos(&v, local_tastes);
        }
        (page.epic, page.upcoming) = free.join().unwrap_or_default();
        page.gifts = gifts.join().unwrap_or_default();
        page.complete = true;
        if !season.is_finished() {
            publish(page.clone());
        }
        page.seasonal = season.join().unwrap_or_default();
        publish(page);
    })
}

#[test]
fn store_text_and_categories() {
    assert_eq!(one_line("A <br/> B\r\n&amp; C"), "A B & C");
    assert!(hardware("Steam Frame"));
    assert!(hardware("Steam Deck™ OLED"));
    assert!(!hardware("SteamWorld Dig 2"));
}
#[cfg(test)]
mod profile_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn epic_campaigns_filter_currency_duplicates_and_unsupported_links() {
        let offer = |title: &str, price: usize, currency: &str| {
            json!({"offer":{
                "title":title,"offerType":"BASE_GAME","status":"ACTIVE","id":title,
                "keyImages":[{"type":"OfferImageWide","url":"https://cdn1.epicgames.com/test.jpg"}],
                "tags":[{"id":"520"}],
                "catalogNs":{"mappings":[{"pageType":"productHome","pageSlug":"some-game"}]},
                "price":{"totalPrice":{"currencyCode":currency,"originalPrice":800,"discountPrice":price,"fmtPrice":{"discountPrice":"2 ₴"}}}
            }})
        };
        let data = json!({"data":{"Storefront":{"storefrontModulesPaginated":{"modules":[
            {"id":"games-on-sale","offers":[offer("Example",200,"UAH"),offer("Example",200,"UAH"),offer("No discount",800,"UAH"),offer("Other",100,"USD")]},
            {"modules":[{"id":"module-content/list-top-sellers","offers":[offer("Best",400,"UAH")]},
            {"title":"Распродажа издателя","link":{"src":"/browse?tag=Games"}},
            {"title":"Распродажа","link":{"src":"https://example.com"}}]}
        ]}}}});
        let mut page = Storefront::default();
        page.epic_promos(&data, &HashMap::from([("example".to_string(), 8)]));
        assert_eq!(page.epic_sales.len(), 2);
        assert_eq!(page.epic_sales[0].offer.name, "Best");
        assert_eq!(page.epic_sales[1].offer.sale, 75);
        assert_eq!(page.epic_sales[1].score, 8);
        assert_eq!(page.epic_sales[1].slug, "some-game");
        assert_eq!(page.events.len(), 1);
        assert_eq!(
            page.events[0].1,
            "com.epicgames.launcher://store/browse?tag=Games"
        );
    }

    #[test]
    fn public_and_private_presence_are_separate_from_missing_data() {
        let mut f = steam_player(&json!({"steamid":"1234","personaname":"Example","personastate":3,"avatarmedium":"https://avatars.steamstatic.com/a.jpg"})).unwrap();
        assert_eq!(f.availability, Availability::Away);
        assert!(f.photo_url.ends_with("a.jpg"));
        f.clear_presence();
        let data = br#"<profile><steamID64>1234</steamID64><steamID><![CDATA[Example]]></steamID><onlineState>in-game</onlineState><privacyState>public</privacyState><stateMessage><![CDATA[In-Game<br/>Deadlock]]></stateMessage><inGameInfo><gameName>Deadlock</gameName><gameLink>https://store.steampowered.com/app/1422450/</gameLink></inGameInfo></profile>"#;
        read_public_profile(&mut f, data).unwrap();
        assert!(f.playing());
        assert_eq!(f.app, 1422450);
        assert_eq!(f.game, "Deadlock");
        f.clear_presence();
        assert!(
            read_public_profile(&mut f, b"<profile><steamID64>99</steamID64></profile>").is_none()
        );
        assert_eq!(f.availability, Availability::Unknown);
        read_public_profile(&mut f,b"<profile><steamID64>1234</steamID64><privacyState>private</privacyState><onlineState>offline</onlineState></profile>").unwrap();
        assert_eq!(f.availability, Availability::Private);
        assert!(!f.playing() && f.game.is_empty());
    }
    #[test]
    fn api_maps_games_and_away_status_independently() {
        let f = steam_player(&json!({"steamid":"345","personaname":"Example","personastate":2,"gameid":"1422450","gameextrainfo":"Deadlock"})).unwrap();
        assert_eq!(f.availability, Availability::Busy);
        assert!(f.playing());
        assert_eq!(f.app, 1422450);
        assert!(steam_player(&json!({"steamid":"bad"})).is_none());
    }
}

pub fn more_games(region: Region, start: usize) -> Option<(Vec<Offer>, usize)> {
    let cc = region.steam();
    let data=storefront_get("store.steampowered.com",&format!("/search/results/?start={start}&count=36&filter=topsellers&category1=998&cc={cc}&l=russian&json=1"))?;
    let items = data["items"].as_array()?;
    let ids = items
        .iter()
        .filter_map(|row| {
            text(&row["logo"])
                .split("/apps/")
                .nth(1)?
                .split('/')
                .next()?
                .parse::<u32>()
                .ok()
        })
        .collect::<Vec<_>>();
    if ids.is_empty() {
        return Some((vec![], start));
    }
    let epic = search::catalog_keys();
    let assets = browse_items(&ids, cc);
    if assets.is_empty() {
        return None;
    }
    let mut rows = Vec::new();
    for v in assets {
        let name = text(&v["name"]).trim();
        if name.is_empty()
            || hardware(name)
            || v["type"] != 0
            || v["visible"] != true
            || v["content_descriptorids"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|d| *d == 3 || *d == 4)
        {
            continue;
        }
        let Some(id) = v["appid"].as_u64().and_then(|id| u32::try_from(id).ok()) else {
            continue;
        };
        let Some(url) = asset(&v, &["main_capsule", "header"]) else {
            continue;
        };
        let option = &v["best_purchase_option"];
        let cost = if v["is_free"] == true {
            "Бесплатно".into()
        } else {
            package_price(cc, option).unwrap_or_else(|| "В Steam".into())
        };
        rows.push(Offer {
            id,
            name: name.into(),
            sale: option["discount_pct"].as_u64().unwrap_or_default() as u32,
            cost,
            intro: one_line(text(&v["basic_info"]["short_description"])),
            tags: v["tagids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|n| n.as_u64().map(|t| t as u32))
                .collect(),
            poster: None,
            epic: epic.contains(&crate::model::normalize(name)),
            cover: art::remote(format!("deal-{id}"), [String::new(), url, String::new()]),
        });
    }
    Some((rows, start + items.len()))
}
#[test]
#[ignore = "Live Steam catalogue"]
fn more_pages_are_distinct() {
    let (a, next) = more_games(Region::default(), 0).unwrap();
    let (b, end) = more_games(Region::default(), next).unwrap();
    assert!(
        next > 0
            && end > next
            && !a.is_empty()
            && b.iter().any(|o| !a.iter().any(|p| o.id == p.id))
    );
}

#[cfg(test)]
#[test]
#[ignore = "live news endpoints"]
fn library_news_services() {
    let epic = epic_news();
    assert!(!epic.is_empty());
    println!("Epic {}", epic.len());
    for id in [730, 1422450, 252490] {
        let items = news(id);
        println!("Steam {id}: {}", items.len());
        assert!(items.iter().any(|s| s.timestamp > 0 && !s.title.is_empty()));
    }
}
