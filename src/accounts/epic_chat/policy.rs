//! Only effective Epic account settings apply. Never substitute the preferred
//! setting or try to change a parental restriction in DASH.
use super::*;
use futures_util::{stream, StreamExt, TryStreamExt};

const SETTINGS: &str = "https://api.kws.ol.epicgames.com/v1/epic-settings/public/users";
const SCREEN: &str = "https://moderation-ingest-service-prod-external.ecbc.live.use1a.on.epicgames.com/v4/moderate/screen";
const MISSING: &str = "Не удалось проверить настройки общения Epic Games";
pub(super) const DISABLED: &str = "Настройки Epic Games запрещают личные сообщения";
const FAILED: &str = "Epic Games не удалось проверить текст сообщения";

pub(super) struct Policy {
    pub filter: Option<Filter>,
    pub report: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Filter {
    Mature,
    Personal,
    Both,
}

pub(super) async fn current(client: &Client, token: &str, owner: &str) -> Result<Policy> {
    let req = social(client.get(format!(
        "{SETTINGS}/{owner}/values?namespace=chat&settingName=text,filter-out-mature-language,filter-out-pii,enhanced-text-reporting"
    )));
    parse(&get(req, token).await?)
}

fn parse(data: &Value) -> Result<Policy> {
    let settings = data["response"]["settings"].as_array().ok_or(MISSING)?;
    let value = |name: &str| {
        let mut matches = settings
            .iter()
            .filter(|s| s["namespace"] == "chat" && s["settingName"] == name);
        let setting = matches.next().ok_or(MISSING)?;
        if matches.next().is_some() {
            return Err(MISSING);
        }
        if setting.get("allowed").is_some_and(|v| v != true) || !setting["denyReason"].is_null() {
            return Err(DISABLED);
        }
        setting.get("effectiveValue").ok_or(MISSING)
    };
    match value("text")?.as_str() {
        Some("friends" | "friends-and-teammates" | "friends-team-connections" | "everybody") => {}
        Some("nobody") => return Err(DISABLED),
        _ => return Err(MISSING),
    }
    let flag = |name: &str| match value(name)? {
        item if item == true || item == "true" => Ok(true),
        item if item == false || item == "false" => Ok(false),
        _ => Err(MISSING),
    };
    let filter = match (flag("filter-out-mature-language")?, flag("filter-out-pii")?) {
        (true, true) => Some(Filter::Both),
        (true, false) => Some(Filter::Mature),
        (false, true) => Some(Filter::Personal),
        _ => None,
    };
    let report = match value("enhanced-text-reporting")?.as_str() {
        Some("recording") => true,
        Some("prefer-not-recording") => false,
        _ => return Err(MISSING),
    };
    Ok(Policy { filter, report })
}

impl Filter {
    pub async fn check(self, client: &Client, token: &str, text: &str) -> Result<String> {
        let workload = match self {
            Self::Mature => "toxicity",
            Self::Personal => "personal_information",
            Self::Both => "toxicity_and_personal_information",
        };
        let req = client
            .post(format!("{SCREEN}/social_overlay_text_chat_{workload}"))
            .header("Content-Type", "application/json")
            .body(serde_json::json!({"text": text}).to_string());
        let data = get(req, token).await.map_err(|_| FAILED)?;
        screened(&data)
    }

    pub async fn history(self, client: &Client, token: &str, rows: Vec<Row>) -> Result<Vec<Row>> {
        // A failed check rejects the full page. Only verified text is passed
        // to Epic, without sender, timestamp, conversation, or message ids.
        stream::iter(rows)
            .map(|mut row| async move {
                row.text = self.check(client, token, &row.text).await?;
                Ok(row)
            })
            .buffered(3)
            .try_collect()
            .await
    }
}

fn screened(data: &Value) -> Result<String> {
    let text = data["text_response"]["filtered_text"]
        .as_str()
        .ok_or(FAILED)?;
    if text.trim().is_empty() || text.len() > 8192 || text.contains('\0') {
        return Err(FAILED);
    }
    Ok(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Value {
        json!({"response":{"settings":[
            {"namespace":"chat","settingName":"text","effectiveValue":"friends"},
            {"namespace":"chat","settingName":"filter-out-pii","effectiveValue":true},
            {"namespace":"chat","settingName":"filter-out-mature-language","effectiveValue":true},
            {"namespace":"chat","settingName":"enhanced-text-reporting","effectiveValue":"recording"}
        ]}})
    }

    #[test]
    fn missing_deny_or_age_restriction_do_not_fall_back_to_preference() {
        for value in [json!("nobody"), json!(null), json!("unknown")] {
            let mut data = fixture();
            let setting = &mut data["response"]["settings"][0];
            setting["effectiveValue"] = value;
            setting["preferredValue"] = json!("everybody");
            assert!(parse(&data).is_err());
        }
        let mut data = fixture();
        data["response"]["settings"][0]["allowed"] = json!(false);
        assert!(matches!(parse(&data), Err(DISABLED)));
        let mut data = fixture();
        data["response"]["settings"][0]["denyReason"] = json!("verificationRequired");
        assert!(matches!(parse(&data), Err(DISABLED)));
        let mut data = fixture();
        data["response"]["settings"][1]["effectiveValue"] = Value::Null;
        assert!(matches!(parse(&data), Err(MISSING)));
    }

    #[test]
    fn moderation_requires_the_filtered_result_and_effective_preferences() {
        let mut data = fixture();
        let active = parse(&data).unwrap();
        assert!(active.report && active.filter == Some(Filter::Both));
        data["response"]["settings"][1]["effectiveValue"] = json!(false);
        assert!(parse(&data).unwrap().filter == Some(Filter::Mature));
        data["response"]["settings"][2]["effectiveValue"] = json!(false);
        assert!(parse(&data).unwrap().filter.is_none());
        data["response"]["settings"][1]["effectiveValue"] = json!(true);
        assert!(parse(&data).unwrap().filter == Some(Filter::Personal));
        assert!(screened(&json!({"text_response":{"text":"raw"}})).is_err());
        assert_eq!(
            screened(&json!({"text_response":{"filtered_text":"***"}})).unwrap(),
            "***"
        );
    }
}
