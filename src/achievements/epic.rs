//! Epic's per-sandbox definitions and the selected player's matching records.
//! Session data and unlocks stay in memory. Only public icon paths leave here.
use crate::model::Award;
use egs_api::EpicGames;
use reqwest::{header::CONTENT_TYPE, redirect::Policy, Client, StatusCode};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

const ENDPOINT: &str = "https://launcher.store.epicgames.com/graphql";
const MAX_REPLY: usize = 4 * 1024 * 1024;
const MAX_ROWS: usize = 4096;

// Read both fields with the same sandbox and login. The result is only useful
// if both reads succeed, so a partial GraphQL response is not a success.
const QUERY: &str = r#"
query DashAchievements($epicAccountId: String!, $sandboxId: String!, $locale: String!) {
  Achievement {
    productAchievementsRecordBySandbox(sandboxId: $sandboxId, locale: $locale) {
      sandboxId totalAchievements
      achievements {
        achievement {
          name hidden isBase XP rarity { percent }
          lockedDisplayName unlockedDisplayName
          lockedDescription unlockedDescription
          lockedIconLink unlockedIconLink
        }
      }
    }
  }
  PlayerAchievement {
    playerAchievementGameRecordsBySandbox(epicAccountId: $epicAccountId, sandboxId: $sandboxId) {
      records {
        totalUnlocked
        playerAchievements {
          playerAchievement { epicAccountId sandboxId achievementName unlocked unlockDate isBase }
        }
      }
    }
  }
}"#;

#[derive(Clone)]
pub(crate) struct Row {
    pub award: Award,
    pub unlocked: u32,
    pub xp: Option<u32>,
    pub secret: bool,
}

fn epic_id(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn sandbox(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn icon_parts(url: &str) -> Option<(&str, &str)> {
    let path = url.strip_prefix("https://shared-static-prod.epicgames.com")?;
    let suffix = path.strip_prefix("/epic-achievements/")?;
    let (product, rest) = suffix.split_once('/')?;
    let (game, icon) = rest.split_once("/icons/")?;
    (epic_id(product) && sandbox(game) && epic_id(icon)).then_some((game, path))
}

pub(crate) fn badge_source(url: &str) -> Option<(&'static str, &str)> {
    let (_, path) = icon_parts(url)?;
    Some(("shared-static-prod.epicgames.com", path))
}

fn same_owner(owner: &str, identity: &str) -> bool {
    epic_id(owner) && identity.eq_ignore_ascii_case(owner)
}

/// The caller resolves the namespace from a current license for this owner.
/// A successful empty list means no Epic achievements for that game. A game
/// with no unlocks still has its full list. Unconfirmed data returns None.
pub(crate) async fn fetch(api: &EpicGames, owner: &str, namespace: &str) -> Option<Vec<Row>> {
    let request = {
        let user = api.user_details();
        let account = user.account_id.as_deref()?;
        if !same_owner(owner, account) || !sandbox(namespace) {
            return None;
        }
        let token = user.access_token().filter(|s| !s.is_empty())?;
        let body = json!({
            "operationName": "DashAchievements",
            "query": QUERY,
            "variables": {"epicAccountId":account, "sandboxId":namespace, "locale":"ru"}
        });
        Client::builder()
            .user_agent(concat!("DASH/", env!("CARGO_PKG_VERSION")))
            .https_only(true)
            .no_proxy()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .build()
            .ok()?
            .post(ENDPOINT)
            .header(CONTENT_TYPE, "application/json")
            .bearer_auth(token)
            .body(body.to_string())
    };
    let mut reply = request.send().await.ok()?;
    if reply.status() != StatusCode::OK
        || reply
            .content_length()
            .is_some_and(|size| size > MAX_REPLY as u64)
    {
        return None;
    }
    let kind = reply
        .headers()
        .get(CONTENT_TYPE)?
        .to_str()
        .ok()?
        .split(';')
        .next()?
        .trim();
    if !kind.eq_ignore_ascii_case("application/json")
        && !kind.eq_ignore_ascii_case("application/graphql-response+json")
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(part) = reply.chunk().await.ok()? {
        if part.len() > MAX_REPLY - bytes.len() {
            return None;
        }
        bytes.extend_from_slice(&part);
    }
    parse(&serde_json::from_slice(&bytes).ok()?, owner, namespace)
}

fn key(value: &Value) -> Option<&str> {
    let key = value.as_str()?;
    (!key.trim().is_empty() && key.len() <= 512 && !key.chars().any(char::is_control))
        .then_some(key)
}

fn progress<'a>(
    records: &'a Value,
    owner: &str,
    game: &str,
) -> Option<HashMap<&'a str, &'a Value>> {
    let mut entries = HashMap::new();
    // Epic returns an explicit null for games the player has never played.
    let record = match records {
        Value::Null => return Some(entries),
        Value::Array(rows) => match rows.as_slice() {
            [] => return Some(entries),
            [only] => only,
            _ => return None,
        },
        _ => return None,
    };
    let total = record["totalUnlocked"].as_u64()?;
    let rows = record.get("playerAchievements")?;
    if total == 0 && rows.is_null() {
        return Some(entries);
    }
    let rows = rows.as_array()?;
    if rows.len() > MAX_ROWS || total > rows.len() as u64 {
        return None;
    }
    let mut unlocked = 0;
    for row in rows {
        let player = &row["playerAchievement"];
        if !same_owner(owner, player["epicAccountId"].as_str()?) || player["sandboxId"] != game {
            return None;
        }
        let id = key(&player["achievementName"])?;
        if entries.insert(id, player).is_some() {
            return None;
        }
        if player["unlocked"].as_bool()? {
            unlocked += 1;
        }
    }
    (total == unlocked).then_some(entries)
}

fn display(value: &Value) -> Option<String> {
    let s = value.as_str()?.trim();
    if s.is_empty() || s.len() > 4096 {
        return None;
    }
    Some(s.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn row(def: &Value, player: Option<&Value>, game: &str) -> Option<Row> {
    let secret = def["hidden"].as_bool()?;
    let base = def["isBase"].as_bool()?;
    if let Some(record) = player {
        if record["isBase"].as_bool()? != base {
            return None;
        }
    }
    let earned = player.is_some_and(|p| p["unlocked"] == true);
    let unlocked = player
        .filter(|_| earned)
        .and_then(|p| p["unlockDate"].as_str())
        .and_then(|s| s.parse::<jiff::Timestamp>().ok())
        .and_then(|t| u32::try_from(t.as_second()).ok())
        .unwrap_or_default();
    let (name, description, remote) = if secret && !earned {
        ("Скрытое достижение".into(), String::new(), None)
    } else {
        let (name, alternative, description, icon) = if earned {
            (
                "unlockedDisplayName",
                "lockedDisplayName",
                "unlockedDescription",
                "unlockedIconLink",
            )
        } else {
            (
                "lockedDisplayName",
                "unlockedDisplayName",
                "lockedDescription",
                "lockedIconLink",
            )
        };
        let remote = def[icon]
            .as_str()
            .filter(|url| icon_parts(url).is_some_and(|(namespace, _)| namespace == game))
            .map(str::to_owned);
        (
            display(&def[name]).or_else(|| display(&def[alternative]))?,
            display(&def[description]).unwrap_or_default(),
            remote,
        )
    };
    Some(Row {
        award: Award {
            name,
            description,
            remote,
            earned,
            image: None,
            percent: def["rarity"]["percent"]
                .as_f64()
                .filter(|v| (0.0..=100.0).contains(v)),
        },
        unlocked,
        xp: def["XP"].as_u64().and_then(|n| u32::try_from(n).ok()),
        secret,
    })
}

fn parse(body: &Value, owner: &str, game: &str) -> Option<Vec<Row>> {
    if !epic_id(owner)
        || !sandbox(game)
        || body
            .get("errors")
            .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
    {
        return None;
    }
    let data = &body["data"];
    let result = &data["Achievement"]["productAchievementsRecordBySandbox"];
    let records =
        data["PlayerAchievement"]["playerAchievementGameRecordsBySandbox"].get("records")?;
    let mut players = progress(records, owner, game)?;
    let count = result.get("totalAchievements")?;
    let definitions = result.get("achievements")?;
    let namespace = result.get("sandboxId")?;
    // The CMS returns null fields for a sandbox with no achievement schema.
    // Missing keys and a null parent object are not this response.
    if namespace.is_null() && count.is_null() && definitions.is_null() && players.is_empty() {
        return Some(Vec::new());
    }
    if namespace != game {
        return None;
    }
    let rows = definitions.as_array()?;
    if rows.len() > MAX_ROWS || count.as_u64()? != rows.len() as u64 {
        return None;
    }
    let mut seen = HashSet::new();
    let mut awards = Vec::with_capacity(rows.len());
    for record in rows {
        let def = &record["achievement"];
        let name = key(&def["name"])?;
        if !seen.insert(name) {
            return None;
        }
        awards.push(row(def, players.remove(name), game)?);
    }
    players.is_empty().then_some(awards)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: &str = "0123456789abcdef0123456789abcdef";
    const GAME: &str = "test_game";
    const RECORDS: &str = "/data/PlayerAchievement/playerAchievementGameRecordsBySandbox/records";
    const SCHEMA: &str = "/data/Achievement/productAchievementsRecordBySandbox";
    const ICON: &str = "https://shared-static-prod.epicgames.com/epic-achievements/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/test_game/icons/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn response() -> Value {
        let player = json!({
            "epicAccountId": OWNER, "sandboxId": GAME, "achievementName": "second",
            "unlocked": true, "isBase": true, "unlockDate": "2024-01-01T00:00:00.325Z"
        });
        let schema = json!({"sandboxId":GAME, "totalAchievements":2, "achievements":[
            {"achievement":{"name":"first", "isBase":true, "hidden":false,
                "lockedDisplayName":"Первая цель", "lockedDescription":"Начните игру",
                "lockedIconLink": ICON, "XP":5, "rarity":{"percent":88.25}}},
            {"achievement":{"name":"second", "isBase":true, "hidden":true,
                "lockedDisplayName":"Подсказка", "lockedDescription":"Спойлер",
                "lockedIconLink": ICON, "XP":25, "rarity":{"percent":3.5},
                "unlockedDisplayName":"Тайна", "unlockedDescription":"Найден секрет",
                "unlockedIconLink": ICON}}
        ]});
        json!({"data":{
            "Achievement":{"productAchievementsRecordBySandbox":schema},
            "PlayerAchievement":{"playerAchievementGameRecordsBySandbox":{"records":[
                {"totalUnlocked":1,"playerAchievements":[{"playerAchievement":player}]}
            ]}}
        }})
    }

    #[test]
    fn ambiguous_base_flags_do_not_match() {
        for malformed in [json!(null), json!("yes"), json!(1)] {
            let mut reply = response();
            reply.pointer_mut(SCHEMA).unwrap()["achievements"][1]["achievement"]["isBase"] =
                malformed.clone();
            reply.pointer_mut(RECORDS).unwrap()[0]["playerAchievements"][0]["playerAchievement"]
                ["isBase"] = malformed;
            assert!(parse(&reply, OWNER, GAME).is_none());
        }
    }

    #[test]
    fn joins_unlocked_ids_with_their_own_definition() {
        let rows = parse(&response(), OWNER, GAME).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(!rows[0].award.earned);
        assert_eq!(rows[0].award.name, "Первая цель");
        assert_eq!(rows[0].award.percent, Some(88.25));
        let earned = &rows[1];
        assert!(earned.award.earned && earned.secret);
        assert_eq!(earned.unlocked, 1704067200);
        assert_eq!(earned.xp, Some(25));
        assert_eq!(earned.award.name, "Тайна");
        assert_eq!(earned.award.remote.as_deref(), Some(ICON));
    }

    #[test]
    fn missing_localized_name_does_not_hide_the_whole_game() {
        let mut reply = response();
        let defs = &mut reply.pointer_mut(SCHEMA).unwrap()["achievements"];
        defs[0]["achievement"]["lockedDisplayName"] = Value::Null;
        defs[0]["achievement"]["unlockedDisplayName"] = json!("Score > 100");
        defs[1]["achievement"]["unlockedDisplayName"] = json!(" ");
        let rows = parse(&reply, OWNER, GAME).unwrap();
        assert_eq!(rows[0].award.name, "Score > 100");
        assert_eq!(rows[1].award.name, "Подсказка");
    }

    #[test]
    fn unplayed_games_and_locked_secret_progress_do_not_reveal_hints() {
        for records in [
            Value::Null,
            json!([]),
            json!([{
                "totalUnlocked":0, "playerAchievements":[{"playerAchievement":{
                    "epicAccountId":OWNER, "sandboxId":GAME, "achievementName":"second",
                    "unlocked":false, "isBase":true, "unlockDate":"N/A"
                }}]
            }]),
        ] {
            let mut reply = response();
            *reply.pointer_mut(RECORDS).unwrap() = records;
            let rows = parse(&reply, OWNER, GAME).unwrap();
            assert_eq!(rows.len(), 2);
            assert!(rows.iter().all(|r| !r.award.earned && r.unlocked == 0));
            let secret = &rows[1].award;
            assert_eq!(secret.name, "Скрытое достижение");
            assert!(secret.description.is_empty() && secret.remote.is_none());
        }
    }

    #[test]
    fn empty_game_is_distinct_from_missing_access_or_partial_graphql() {
        let mut reply = response();
        *reply.pointer_mut(RECORDS).unwrap() = Value::Null;
        for empty in [
            json!({"sandboxId":null,"totalAchievements":null,"achievements":null}),
            json!({"sandboxId":GAME,"totalAchievements":0,"achievements":[]}),
        ] {
            *reply.pointer_mut(SCHEMA).unwrap() = empty;
            assert!(parse(&reply, OWNER, GAME).unwrap().is_empty());
        }
        let mut denied = reply.clone();
        denied["errors"] = json!([{"message":"Forbidden"}]);
        assert!(parse(&denied, OWNER, GAME).is_none());
        reply["data"]["PlayerAchievement"] = Value::Null;
        assert!(parse(&reply, OWNER, GAME).is_none());
        assert!(parse(&json!({"data":null}), OWNER, GAME).is_none());
    }

    #[test]
    fn rejects_different_logins_multiple_records_and_incomplete_unlocks() {
        let reply = response();
        assert!(parse(&reply, "ffffffffffffffffffffffffffffffff", GAME).is_none());
        assert!(parse(&reply, OWNER, "other").is_none());
        for (field, invalid) in [
            ("epicAccountId", Value::Null),
            ("sandboxId", json!("other")),
            ("achievementName", json!("unknown")),
            ("unlocked", json!(false)),
            ("isBase", json!(false)),
        ] {
            let mut mixed = reply.clone();
            mixed.pointer_mut(RECORDS).unwrap()[0]["playerAchievements"][0]["playerAchievement"]
                [field] = invalid;
            assert!(parse(&mixed, OWNER, GAME).is_none());
        }
        let mut mixed = reply.clone();
        let records = mixed.pointer_mut(RECORDS).unwrap().as_array_mut().unwrap();
        records.push(records[0].clone());
        assert!(parse(&mixed, OWNER, GAME).is_none());
        let mut incomplete = reply;
        incomplete.pointer_mut(SCHEMA).unwrap()["totalAchievements"] = json!(3);
        assert!(parse(&incomplete, OWNER, GAME).is_none());
    }

    #[test]
    fn badge_urls_are_public_epic_icon_paths_for_the_requested_game_only() {
        let (host, path) = badge_source(ICON).unwrap();
        assert_eq!(host, "shared-static-prod.epicgames.com");
        assert_eq!(format!("https://{host}{path}"), ICON);
        for url in [
            ICON.replace("https:", "http:"),
            ICON.replace(".com", ".com.evil.invalid"),
            ICON.replace(".com", ".com@evil.invalid"),
            ICON.replace(GAME, "../secret"),
            ICON.replace(GAME, "%2F"),
            format!("{ICON}?private=yes"),
            format!("{ICON}#fragment"),
        ] {
            assert!(badge_source(&url).is_none());
        }
        let mut reply = response();
        let def = &mut reply.pointer_mut(SCHEMA).unwrap()["achievements"][1]["achievement"];
        def["unlockedIconLink"] = json!(ICON.replace(GAME, "other"));
        def["rarity"]["percent"] = json!(101);
        let rows = parse(&reply, OWNER, GAME).unwrap();
        assert!(rows[1].award.remote.is_none() && rows[1].award.percent.is_none());
    }
}
