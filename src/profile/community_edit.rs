//! Native editor for the owner's Steam Community profile. The CM layer handles
//! authentication and fixed destinations. Only parsed editor data reaches UI.
use super::{
    community::{attr, tags},
    Launcher,
};
use crate::{article_data::decoded, discussions::next_tag};
use dash_cm::{community_edit as transport, Social};
use serde_json::Value;
use std::{
    io::Cursor,
    sync::{Arc, Weak},
};
pub(crate) use transport::{Endpoint, Page};

pub(crate) const REAL_NAME_LIMIT: usize = 128;
pub(crate) const SUMMARY_LIMIT: usize = 8000;
pub(crate) const CUSTOM_URL_LIMIT: usize = 64;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct General {
    pub real_name: String,
    pub summary: String,
    pub custom_url: String,
    pub hide_awards: bool,
}

impl General {
    pub fn valid(&self) -> bool {
        self.real_name.chars().count() <= REAL_NAME_LIMIT
            && !self
                .real_name
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
            && self.summary.chars().count() <= SUMMARY_LIMIT
            && !self
                .summary
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
            && self.custom_url.len() <= CUSTOM_URL_LIMIT
            && self
                .custom_url
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    }

    fn parse(config: &Value) -> Result<Self, Error> {
        let text = |key| match config.get(key) {
            Some(Value::String(s)) => Ok(s.clone()),
            Some(Value::Null) => Ok(String::new()),
            _ => Err(Error::Unavailable),
        };
        let preferences = config["ProfilePreferences"]
            .as_object()
            .ok_or(Error::Unavailable)?;
        Ok(Self {
            real_name: text("strRealName")?,
            summary: text("strSummary")?.replace("\r\n", "\n"),
            custom_url: text("strCustomURL")?,
            hide_awards: match preferences.get("hide_profile_awards") {
                Some(Value::Bool(v)) => *v,
                Some(v) if v == 0 => false,
                Some(v) if v == 1 => true,
                None if preferences.is_empty() => false,
                _ => return Err(Error::Unavailable),
            },
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Error {
    Unavailable,
    Stale,
    Invalid,
    Rejected,
    Unconfirmed,
}

impl Error {
    pub fn message(self) -> &'static str {
        match self {
            Self::Unavailable => "Не удалось получить данные из сообщества Steam.",
            Self::Stale => "Профиль или сеанс изменился. Откройте раздел заново.",
            Self::Invalid => "Проверьте данные перед сохранением.",
            Self::Rejected => "Steam отклонил запрос. Проверьте данные и ограничения профиля.",
            Self::Unconfirmed => "Steam не подтвердил результат. Обновите профиль перед повтором.",
        }
    }
}

impl From<transport::Error> for Error {
    fn from(error: transport::Error) -> Self {
        match error {
            transport::Error::Unavailable => Self::Unavailable,
            transport::Error::Stale => Self::Stale,
            transport::Error::Invalid => Self::Invalid,
            transport::Error::Rejected => Self::Rejected,
            transport::Error::Unconfirmed => Self::Unconfirmed,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Session {
    owner: u64,
    generation: u64,
    social: Social,
    login: Weak<String>,
    lifetime: Weak<()>,
}

impl Session {
    pub fn capture(app: &Launcher) -> Option<Self> {
        let steam = &app.rt.steam;
        if app.demo || !app.editor_open() {
            return None;
        }
        Some(Self {
            owner: steam.id.filter(|id| dash_cm::is_person(*id))?,
            generation: steam.generation,
            social: steam.social.clone()?,
            login: Arc::downgrade(steam.session.as_ref()?),
            lifetime: Arc::downgrade(&app.rt.decorations.editor.lifetime),
        })
    }

    pub fn owner(&self) -> u64 {
        self.owner
    }

    pub fn matches(&self, app: &Launcher) -> bool {
        Self::capture(app).is_some_and(|s| {
            self.owner() == s.owner
                && self.generation == s.generation
                && self.lifetime.ptr_eq(&s.lifetime)
                && self.social.same_session(&s.social)
                && self.login.ptr_eq(&s.login)
        })
    }

    pub async fn connect(&self) -> Result<Web, Error> {
        if cfg!(any(test, feature = "previews")) {
            return Err(Error::Unavailable);
        }
        let editor = self
            .social
            .profile_editor(self.owner, self.login.clone(), self.lifetime.clone())
            .await?;
        Ok(Web {
            owner: self.owner,
            editor,
        })
    }

    pub async fn load(&self) -> Result<General, Error> {
        General::parse(&self.connect().await?.config(Page::Info).await?)
    }

    pub async fn save(&self, before: &General, after: &General) -> Result<General, Error> {
        if !after.valid() || before == after {
            return Err(Error::Invalid);
        }
        let web = self.connect().await?;
        let config = web.config(Page::Info).await?;
        let fields = general_edit(&config, before, after)?;
        web.submit(Endpoint::General, fields).await?;
        let saved = web
            .config(Page::Info)
            .await
            .and_then(|c| General::parse(&c))
            .map_err(|_| Error::Unconfirmed)?;
        (saved == *after).then_some(saved).ok_or(Error::Unconfirmed)
    }

    pub async fn upload(&self, jpeg: &[u8]) -> Result<String, Error> {
        if jpeg.len() > 1024 * 1024
            || image::ImageReader::with_format(Cursor::new(jpeg), image::ImageFormat::Jpeg)
                .into_dimensions()
                .ok()
                != Some((512, 512))
        {
            return Err(Error::Invalid);
        }
        let web = self.connect().await?;
        let config = web.config(Page::Info).await?;
        if !matches!(
            config.get("strAvatarHash"),
            Some(Value::String(_) | Value::Null)
        ) {
            return Err(Error::Unavailable);
        }
        let reply = receipt(&web.editor.upload(jpeg).await?)?;
        let hash = avatar_hash(&reply["hash"]).ok_or(Error::Unconfirmed)?;
        let saved = web
            .config(Page::Info)
            .await
            .map_err(|_| Error::Unconfirmed)?;
        if avatar_hash(&saved["strAvatarHash"]).as_deref() != Some(hash.as_str()) {
            return Err(Error::Unconfirmed);
        }
        Ok(hash)
    }
}

fn avatar_hash(value: &Value) -> Option<String> {
    let s = value.as_str()?;
    (s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()) && s.bytes().any(|b| b != b'0'))
        .then(|| s.to_ascii_lowercase())
}

pub(crate) struct Web {
    owner: u64,
    editor: transport::Editor,
}

impl Web {
    pub async fn config(&self, page: Page) -> Result<Value, Error> {
        let html = self.editor.page(page).await?;
        data(&html, self.owner, "data-profile-edit")
    }

    pub async fn badges(&self) -> Result<Value, Error> {
        let html = self.editor.page(Page::Info).await?;
        data(&html, self.owner, "data-profile-badges")
    }

    pub async fn showcases(&self) -> Result<String, Error> {
        let html = self.editor.page(Page::Showcase).await?;
        data(&html, self.owner, "data-profile-edit")?;
        showcase_forms(&html)
    }

    pub async fn groups(&self) -> Result<Value, Error> {
        serde_json::from_str(&self.editor.groups().await?).map_err(|_| Error::Unavailable)
    }

    pub async fn locations(&self, country: &str, state: &str) -> Result<Value, Error> {
        serde_json::from_str(&self.editor.locations(country, state).await?)
            .map_err(|_| Error::Unavailable)
    }

    pub async fn submit(
        &self,
        endpoint: Endpoint,
        fields: Vec<(String, String)>,
    ) -> Result<Value, Error> {
        receipt(&self.editor.submit(endpoint, fields).await?)
    }

    /// Steam saves location and general fields together. Rebuild the form
    /// from this operation's fresh preflight, without sending unrelated keys.
    pub async fn save_extra(
        &self,
        config: &Value,
        extra: Vec<(String, String)>,
    ) -> Result<(), Error> {
        let general = General::parse(config)?;
        let fields = profile_form(config, &general, extra)?;
        self.submit(Endpoint::General, fields).await?;
        Ok(())
    }
}

fn receipt(raw: &str) -> Result<Value, Error> {
    let value: Value = serde_json::from_str(raw).map_err(|_| Error::Unconfirmed)?;
    match &value["success"] {
        ok if ok == true || ok == 1 || ok == "1" => Ok(value),
        Value::Bool(false) | Value::Number(_) | Value::String(_) => Err(Error::Rejected),
        _ => Err(Error::Unconfirmed),
    }
}

fn general_edit(
    config: &Value,
    before: &General,
    after: &General,
) -> Result<Vec<(String, String)>, Error> {
    if General::parse(config)? != *before {
        return Err(Error::Stale);
    }
    let fields = ["country", "state", "city"]
        .into_iter()
        .zip(location_codes(config)?)
        .map(|(key, code)| (key.to_owned(), code))
        .collect();
    profile_form(config, after, fields)
}

fn valid_location([country, state, city]: [&str; 3]) -> bool {
    (country.is_empty() || (country.len() == 2 && country.bytes().all(|c| c.is_ascii_alphabetic())))
        && (state.is_empty()
            || (!country.is_empty()
                && state.len() <= 8
                && state.bytes().all(|c| c.is_ascii_alphanumeric())))
        && (city.is_empty()
            || (!state.is_empty()
                && city.bytes().all(|c| c.is_ascii_digit())
                && city.parse::<u32>().is_ok_and(|id| id > 0)))
}

// Steam omits unused descendants. A location label without its code cannot
// round-trip, so never replace such a location with empty form fields.
pub(crate) fn location_codes(config: &Value) -> Result<[String; 3], Error> {
    let loc = config["LocationData"]
        .as_object()
        .ok_or(Error::Unavailable)?;
    let mut codes: [String; 3] = Default::default();
    for (i, (key, label)) in [
        ("locCountryCode", "locCountry"),
        ("locStateCode", "locState"),
        ("locCityCode", "locCity"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut code = match loc.get(key) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) if n.is_u64() => n.to_string(),
            Some(Value::Null) => String::new(),
            None if i > 0 => String::new(),
            _ => return Err(Error::Unavailable),
        };
        if i == 2 && code == "0" {
            code.clear();
        }
        if code.is_empty() && loc.get(label).is_some_and(|v| !v.is_null() && v != "") {
            return Err(Error::Unavailable);
        }
        codes[i] = code;
    }
    valid_location(codes.each_ref().map(String::as_str))
        .then_some(codes)
        .ok_or(Error::Unavailable)
}

fn profile_form(
    config: &Value,
    data: &General,
    mut fields: Vec<(String, String)>,
) -> Result<Vec<(String, String)>, Error> {
    let persona = config["strPersonaName"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Error::Unavailable)?;
    let code = |name: &str| {
        fields
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
            .ok_or(Error::Invalid)
    };
    if fields.len() != 3 || !valid_location([code("country")?, code("state")?, code("city")?]) {
        return Err(Error::Invalid);
    }
    fields.extend([
        ("personaName".into(), persona.to_owned()),
        ("real_name".into(), data.real_name.clone()),
        ("summary".into(), data.summary.clone()),
        ("customURL".into(), data.custom_url.clone()),
        (
            "hide_profile_awards".into(),
            u8::from(data.hide_awards).to_string(),
        ),
    ]);
    Ok(fields)
}

// Verify the authenticated account independently of profile text, which
// may itself contain quoted markup or lookalike IDs in the user's summary.
fn data(html: &str, owner: u64, attribute: &str) -> Result<Value, Error> {
    let mut config = None;
    let mut authenticated = false;
    for tag in tags(html) {
        match attr(tag, "id") {
            "application_config" => {
                let info: Value = serde_json::from_str(&decoded(attr(tag, "data-userinfo")))
                    .map_err(|_| Error::Unavailable)?;
                let id = |v: &Value| v.as_u64().or_else(|| v.as_str()?.parse().ok());
                if authenticated
                    || info
                        .get("logged_in")
                        .is_some_and(|v| v != true && v != 1 && v != "1")
                    || (info.get("steamid").is_none() && info.get("accountid").is_none())
                    || info.get("steamid").is_some_and(|v| id(v) != Some(owner))
                    || info
                        .get("accountid")
                        .is_some_and(|v| id(v) != Some(owner as u32 as u64))
                {
                    return Err(Error::Stale);
                }
                authenticated = true;
            }
            "profile_edit_config" => {
                if config.is_some() {
                    return Err(Error::Unavailable);
                }
                config = Some(attr(tag, attribute));
            }
            _ => {}
        }
    }
    if !authenticated {
        return Err(Error::Unavailable);
    }
    serde_json::from_str(&decoded(config.ok_or(Error::Unavailable)?))
        .map_err(|_| Error::Unavailable)
}

// The two trees are siblings on current Steam pages. Also accept nesting
// without duplicating any controls. Keep the rest of the private page local.
fn showcase_forms(html: &str) -> Result<String, Error> {
    let mut remaining = html;
    let mut forms = String::new();
    let mut found = false;
    while let Some(tag) = next_tag(&mut remaining) {
        let Some(id @ ("showcases" | "showcase_previews")) = tag.attr("id") else {
            continue;
        };
        if !tag.opening().starts_with("<div ") {
            return Err(Error::Unavailable);
        }
        found |= id == "showcases";
        forms.push_str(tag.opening());
        let start = remaining;
        let mut depth = 1;
        while depth != 0 {
            let next = next_tag(&mut remaining).ok_or(Error::Unavailable)?;
            let name = next
                .opening()
                .trim_end_matches('>')
                .split_ascii_whitespace()
                .next();
            match name {
                Some("<div") => depth += 1,
                Some("</div") => depth -= 1,
                _ => {}
            }
        }
        forms.push_str(&start[..start.len() - remaining.len()]);
    }
    if !found || forms.to_ascii_lowercase().contains("sessionid") {
        return Err(Error::Unavailable);
    }
    Ok(forms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const OWNER: u64 = 76561198000000000;

    fn config() -> Value {
        json!({
            "strPersonaName": "Ник",
            "strSummary": "[b]текст[/b]\r\n& привет",
            "strRealName": "Имя",
            "strCustomURL": "dash_native",
            "ProfilePreferences": { "hide_profile_awards": true },
            "LocationData": {"locCountryCode": "RU", "locStateCode":"01", "locCityCode": 12},
            "Privacy": {"PrivacyProfile": 3},
            "PrimaryGroup": {"steamid":"103582791429521412"}
        })
    }

    #[test]
    fn editor_data_requires_unique_owner_and_preserves_raw_user_text() {
        let header = format!(
            r#"<div id="application_config" data-userinfo='{{"steamid":"{OWNER}","logged_in":true}}'></div>"#
        );
        let form = format!(
            r#"<div id="profile_edit_config" data-profile-edit="{}" data-profile-badges='{{"rgBadges":[]}}'></div>"#,
            config()
                .to_string()
                .replace('&', "&amp;")
                .replace('"', "&quot;")
        );
        let html = format!("{header}<script>{form}</script>{form}");
        let fields = data(&html, OWNER, "data-profile-edit").unwrap();
        assert_eq!(fields, config());
        assert_eq!(
            General::parse(&fields).unwrap().summary,
            "[b]текст[/b]\n& привет"
        );
        assert_eq!(
            data(&html, OWNER, "data-profile-badges").unwrap(),
            json!({"rgBadges":[]})
        );
        assert_eq!(
            data(&html, OWNER + 1, "data-profile-edit"),
            Err(Error::Stale)
        );
        assert!(data(&form, OWNER, "data-profile-edit").is_err());
        assert!(data(&format!("{html}{form}"), OWNER, "data-profile-edit").is_err());
    }

    #[test]
    fn signed_out_flags_override_an_otherwise_matching_steam_id() {
        let parse = |flag: Value| {
            let info = json!({"steamid": OWNER.to_string(), "logged_in": flag});
            let html = format!(
                r#"<div id="application_config" data-userinfo='{info}'></div>
                   <div id="profile_edit_config" data-profile-edit='{{}}'></div>"#
            );
            data(&html, OWNER, "data-profile-edit")
        };
        for flag in [
            json!(false),
            json!(0),
            json!("0"),
            json!("false"),
            Value::Null,
            json!(2),
        ] {
            assert_eq!(parse(flag), Err(Error::Stale));
        }
        for flag in [json!(true), json!(1), json!("1")] {
            assert_eq!(parse(flag), Ok(json!({})));
        }
    }

    #[test]
    fn only_general_fields_are_submitted_and_stale_edits_are_rejected() {
        let mut current = config();
        let before = General::parse(&current).unwrap();
        let mut after = before.clone();
        after.real_name.clear();
        after.summary = "[url=https://example.com]ссылка[/url]".into();
        let form: std::collections::BTreeMap<_, _> = general_edit(&current, &before, &after)
            .unwrap()
            .into_iter()
            .collect();
        assert_eq!(form["personaName"], "Ник");
        assert_eq!(form["real_name"], "");
        assert_eq!(form["country"], "RU");
        assert_eq!(form["state"], "01");
        assert_eq!(form["city"], "12");
        assert_eq!(form["hide_profile_awards"], "1");
        assert_eq!(form["summary"], after.summary);
        assert_eq!(form.len(), 8);
        current["strRealName"] = json!("Новое имя");
        assert_eq!(general_edit(&current, &before, &after), Err(Error::Stale));
        current["ProfilePreferences"] = Value::Null;
        assert!(General::parse(&current).is_err());
    }

    #[test]
    fn failed_or_incomplete_write_receipts_never_confirm_an_avatar() {
        assert_eq!(receipt(r#"{"success":15}"#), Err(Error::Rejected));
        assert_eq!(receipt("<html>login</html>"), Err(Error::Unconfirmed));
        assert_eq!(receipt(r#"{}"#), Err(Error::Unconfirmed));
        let reply =
            receipt(r#"{"success":true,"hash":"0123456789ABCDEF0123456789ABCDEF01234567"}"#)
                .unwrap();
        assert_eq!(
            avatar_hash(&reply["hash"]),
            Some("0123456789abcdef0123456789abcdef01234567".into())
        );
        for value in [
            json!("0".repeat(40)),
            json!("not a hash"),
            json!("f".repeat(41)),
        ] {
            assert!(avatar_hash(&value).is_none());
        }
    }

    #[test]
    fn unset_optional_location_is_empty_but_an_unresolved_location_stops_the_write() {
        let mut current = config();
        current["LocationData"] = json!({"locCountryCode":"RU"});
        current["ProfilePreferences"] = json!({});
        let before = General::parse(&current).unwrap();
        let mut after = before.clone();
        after.summary.clear();
        let form = general_edit(&current, &before, &after).unwrap();
        assert!(form.iter().any(|(k, v)| k == "country" && v == "RU"));
        assert!(form.iter().any(|(k, v)| k == "state" && v.is_empty()));
        assert!(form.iter().any(|(k, v)| k == "city" && v.is_empty()));
        assert!(!before.hide_awards);
        current["LocationData"]["locCity"] = json!("Город");
        assert_eq!(
            general_edit(&current, &before, &after),
            Err(Error::Unavailable)
        );
    }

    #[test]
    fn partial_locations_keep_leading_zeroes_and_accept_steam_city_sentinel() {
        let mut current = config();
        for (location, expected) in [
            (json!({"locCountryCode":null}), ["", "", ""]),
            (
                json!({"locCountryCode":"RU","locCityCode":0}),
                ["RU", "", ""],
            ),
            (
                json!({"locCountryCode":"RU","locStateCode":"01","locCityCode":"0"}),
                ["RU", "01", ""],
            ),
            (
                json!({"locCountryCode":"RU","locStateCode":"01","locCityCode":"12"}),
                ["RU", "01", "12"],
            ),
        ] {
            current["LocationData"] = location;
            assert_eq!(
                location_codes(&current).unwrap(),
                expected.map(String::from)
            );
        }
    }

    #[test]
    fn incomplete_or_unresolved_locations_block_an_unrelated_profile_edit() {
        let mut current = config();
        let before = General::parse(&current).unwrap();
        let mut after = before.clone();
        after.summary.clear();
        for location in [
            json!({}),
            json!({"locCountryCode":"RU","locCityCode":123}),
            json!({"locCountryCode":"RU","locStateCode":"","locCityCode":"123"}),
            json!({"locCountryCode":null,"locStateCode":"01"}),
            json!({"locCountryCode":"","locCountry":"Россия"}),
            json!({"locCountryCode":"RU","locState":"Регион"}),
            json!({"locCountryCode":"RU","locStateCode":"01","locCity":"Город","locCityCode":0}),
            json!({"locCountryCode":"RU","locStateCode":"01","locCityCode":"bad"}),
        ] {
            current["LocationData"] = location;
            assert_eq!(
                general_edit(&current, &before, &after),
                Err(Error::Unavailable)
            );
        }
        for codes in [["", "01", ""], ["RU", "", "123"]] {
            let fields = ["country", "state", "city"]
                .into_iter()
                .zip(codes)
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
                .collect();
            assert_eq!(profile_form(&current, &after, fields), Err(Error::Invalid));
        }
    }

    #[test]
    fn rejected_input_cannot_replace_the_profile_path_or_other_form_fields() {
        let mut state = General::parse(&config()).unwrap();
        assert!(state.valid());
        for path in ["../other", "x/y", "a?b", "foo\n"] {
            state.custom_url = path.into();
            assert!(!state.valid());
        }
        state.custom_url.clear();
        state.real_name = "Я".repeat(REAL_NAME_LIMIT);
        assert!(state.valid());
        state.real_name.push('!');
        assert!(!state.valid());
        assert!(profile_form(
            &config(),
            &state,
            vec![
                ("country".into(), "RU".into()),
                ("city".into(), String::new()),
                ("personaName".into(), "OOPS".into()),
            ]
        )
        .is_err());
    }

    #[test]
    fn showcases_are_isolated_from_unrelated_forms_and_private_page_config() {
        let main = r#"<div id="showcases"><div><input name="profile_showcase[]"></div></div>"#;
        let previews = r#"<div id="showcase_previews"><div>Фрагмент</div></div>"#;
        let html = format!(
            "<input name='sessionid' value='secret'>{main}<script>secret</script>{previews}"
        );
        assert_eq!(showcase_forms(&html).unwrap(), format!("{main}{previews}"));
        assert!(showcase_forms(&main.replace("</div>", "")).is_err());
        assert!(showcase_forms(&main.replace("profile_showcase[]", "sessionID")).is_err());
    }
}
