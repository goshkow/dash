//! Steam's primary group and cascading country, state and city pickers.
use super::Tab;
use crate::{
    accounts,
    messenger::Editor,
    profile::community_edit::{location_codes, Endpoint, Error, Page, Session},
    Cx, Launcher, D,
};
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) const PER_PAGE: usize = 6;

#[derive(Clone, Default, Debug)]
pub(crate) struct Item {
    pub code: String,
    pub name: String,
    pub image: String,
    children: bool,
}

// In the group tab only the first slot is used.
type Selection = [Item; 3];

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    #[default]
    Loading,
    Ready,
    Review,
    Saving,
    Failed,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Action {
    Field(usize),
    Page(usize),
    Pick(usize),
    Hide,
    Reset,
    ClearSearch,
    Review,
    Back,
    Save,
    Retry,
}

#[derive(Default)]
pub(crate) struct State {
    session: Option<Session>,
    editor: u64,
    pub token: u64,
    pub location: bool,
    pub demo: bool,
    pub phase: Phase,
    pub notice: Option<&'static str>,
    pub saved: bool,
    pub field: usize,
    pub page: usize,
    pub original: Selection,
    pub draft: Selection,
    lists: [Option<Vec<Item>>; 3],
    pub search: Editor,
    pub focused: bool,
    pub results: Vec<usize>,
}

fn token() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn same(a: &Selection, b: &Selection) -> bool {
    a.iter().zip(b).all(|(a, b)| a.code == b.code)
}

impl State {
    pub(crate) fn dirty(&self) -> bool {
        !same(&self.original, &self.draft)
    }

    pub(crate) fn saving(&self) -> bool {
        self.phase == Phase::Saving
    }

    pub fn choices(&self) -> &[Item] {
        self.lists[self.field].as_deref().unwrap_or_default()
    }

    pub fn missing(&self) -> bool {
        self.lists[self.field].is_none()
    }

    pub fn enabled(&self, field: usize) -> bool {
        field == 0 || (self.location && field < 3 && self.draft[field - 1].children)
    }

    fn filter(&mut self) {
        self.page = 0;
        let query = self.search.text.trim().to_lowercase();
        self.results = self
            .choices()
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                query.is_empty()
                    || row.name.to_lowercase().contains(&query)
                    || row.code.eq_ignore_ascii_case(&query)
            })
            .map(|(i, _)| i)
            .collect();
    }

    fn switch(&mut self, field: usize) {
        self.field = field;
        self.focused = false;
        self.search = Editor::default();
        self.filter();
    }

    fn choose(&mut self, item: Item) {
        if self.draft[self.field].code != item.code {
            self.draft[self.field] = item;
            self.draft[self.field + 1..].fill(Item::default());
            self.lists[self.field + 1..].fill(None);
            self.saved = false;
            self.notice = None;
        }
    }

    fn edit(&mut self, action: Action) {
        if self.phase == Phase::Review && matches!(action, Action::Back) {
            self.phase = Phase::Ready;
        } else if self.phase == Phase::Ready {
            self.focused = false;
            match action {
                Action::Field(i) if self.enabled(i) => self.switch(i),
                Action::Page(n) if n < self.results.len().div_ceil(PER_PAGE) => self.page = n,
                Action::Pick(i) if self.results.contains(&i) => {
                    if let Some(item) = self.choices().get(i).cloned() {
                        self.choose(item);
                    }
                }
                Action::Hide if self.location => self.choose(Item::default()),
                Action::ClearSearch => self.switch(self.field),
                Action::Reset => {
                    self.draft = self.original.clone();
                    self.lists[1..].fill(None);
                    self.switch(0);
                    self.notice = None;
                }
                Action::Review if self.dirty() => self.phase = Phase::Review,
                _ => return,
            }
        } else {
            return;
        }
        self.token = token();
    }
}

fn code(value: &Value) -> Result<String, Error> {
    let s = match value {
        Value::Number(n) if n.is_u64() => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        _ => return Err(Error::Invalid),
    };
    if s.len() > 20 || !s.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return Err(Error::Invalid);
    }
    Ok(s)
}

fn group(value: &Value) -> Result<Item, Error> {
    let code = code(&value["steamid"])?;
    let id = code.parse::<u64>().map_err(|_| Error::Invalid)?;
    if id >> 32 != 0x0170_0000 || id as u32 == 0 {
        return Err(Error::Invalid);
    }
    let image = value["avatarHash"]
        .as_str()
        .filter(|v| v.len() == 40 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|hash| format!("https://avatars.fastly.steamstatic.com/{hash}_medium.jpg"))
        .unwrap_or_default();
    let name = title(&value["name"]).ok_or(Error::Invalid)?;
    Ok(Item {
        code,
        name,
        image,
        children: false,
    })
}

fn title(value: &Value) -> Option<String> {
    let s = value.as_str()?.trim();
    (!s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control)).then(|| s.to_owned())
}

fn place(field: usize, code: String, name: String, children: bool) -> Result<Item, Error> {
    if (field == 0 && (code.len() != 2 || !code.bytes().all(|c| c.is_ascii_alphabetic())))
        || (field == 1 && (code.is_empty() || code.len() > 8))
        || (field == 2 && !code.parse::<u32>().is_ok_and(|id| id > 0))
    {
        return Err(Error::Invalid);
    }
    let image = if field == 0 {
        format!(
            "https://community.fastly.steamstatic.com/public/images/countryflags/{}.gif",
            code.to_ascii_lowercase()
        )
    } else {
        String::new()
    };
    Ok(Item {
        code,
        name,
        image,
        children,
    })
}

fn current(config: &Value, location: bool) -> Result<Selection, Error> {
    let mut selected = Selection::default();
    if !location {
        let primary = config.get("PrimaryGroup").ok_or(Error::Invalid)?;
        if !primary.is_null() && primary != false {
            selected[0] = group(primary)?;
        }
        return Ok(selected);
    }
    let codes = location_codes(config).map_err(|_| Error::Invalid)?;
    for (i, (prop, code)) in ["locCountry", "locState", "locCity"]
        .into_iter()
        .zip(codes)
        .enumerate()
    {
        if code.is_empty() {
            continue;
        }
        let name = title(&config["LocationData"][prop]).unwrap_or_else(|| code.clone());
        selected[i] = place(i, code, name, i < 2)?;
    }
    Ok(selected)
}

fn options(
    value: &Value,
    location: bool,
    field: usize,
    draft: &Selection,
) -> Result<Vec<Item>, Error> {
    let rows = value.as_array().ok_or(Error::Invalid)?;
    let mut items = Vec::new();
    for row in rows {
        if !location {
            items.push(group(row)?);
            continue;
        }
        if (field > 0 && code(&row["countrycode"])? != draft[0].code)
            || (field == 2 && code(&row["statecode"])? != draft[1].code)
        {
            return Err(Error::Invalid);
        }
        let (key, name, children) = match field {
            0 => (
                "countrycode",
                "countryname",
                row["hasstates"] == 1 || row["hasstates"] == true,
            ),
            1 => ("statecode", "statename", true),
            _ => ("cityid", "cityname", false),
        };
        items.push(place(
            field,
            code(&row[key])?,
            title(&row[name]).ok_or(Error::Invalid)?,
            children,
        )?);
    }
    items.sort_by_cached_key(|row| row.name.to_lowercase());
    Ok(items)
}

enum Request {
    Open,
    List(usize),
    Save(Selection),
}

enum Reply {
    List(Option<Selection>, Vec<Item>),
    Saved(Selection),
}

fn verified(config: &Value, location: bool, expected: &Selection) -> Result<Selection, Error> {
    let reread = current(config, location).map_err(|_| Error::Unconfirmed)?;
    same(&reread, expected)
        .then_some(reread)
        .ok_or(Error::Unconfirmed)
}

async fn run(
    session: Session,
    location: bool,
    draft: Selection,
    request: Request,
) -> Result<Reply, Error> {
    let web = session.connect().await?;
    let (field, original) = match request {
        Request::Open => (0, Some(current(&web.config(Page::Info).await?, location)?)),
        Request::List(i) => (i, None),
        Request::Save(original) => {
            // Re-read just before posting: preserve edits to unrelated profile fields,
            // and stop if somebody changed this very setting since the preview.
            let config = web.config(Page::Info).await?;
            if !same(&current(&config, location)?, &original) {
                return Err(Error::Stale);
            }
            if location {
                let fields = ["country", "state", "city"]
                    .into_iter()
                    .zip(&draft)
                    .map(|(key, item)| (key.to_owned(), item.code.clone()))
                    .collect();
                web.save_extra(&config, fields).await?;
            } else {
                let groups = options(&web.groups().await?, false, 0, &draft)?;
                if !groups.iter().any(|g| g.code == draft[0].code) {
                    return Err(Error::Stale);
                }
                web.submit(
                    Endpoint::Group,
                    vec![("primary_group_steamid".into(), draft[0].code.clone())],
                )
                .await?;
            }
            let config = web
                .config(Page::Info)
                .await
                .map_err(|_| Error::Unconfirmed)?;
            return verified(&config, location, &draft).map(Reply::Saved);
        }
    };
    let rows = if location {
        web.locations(
            if field > 0 { &draft[0].code } else { "" },
            if field == 2 { &draft[1].code } else { "" },
        )
        .await?
    } else {
        web.groups().await?
    };
    Ok(Reply::List(
        original,
        options(&rows, location, field, &draft)?,
    ))
}

impl State {
    fn receive(&mut self, result: Result<Reply, Error>) {
        let saving = self.saving();
        self.phase = Phase::Ready;
        self.notice = None;
        self.token = token();
        match result {
            Ok(Reply::Saved(original)) => {
                self.draft = original.clone();
                self.original = original;
                self.saved = true;
                self.notice = Some("Изменения сохранены в Steam");
            }
            Ok(Reply::List(original, rows)) => {
                if let Some(selected) = original {
                    self.draft = selected.clone();
                    self.original = selected;
                }
                self.lists[self.field] = Some(rows);
                self.filter();
            }
            Err(error) => {
                if self.lists[0].is_none()
                    || error == Error::Stale
                    || (saving && error == Error::Unconfirmed)
                {
                    self.phase = Phase::Failed;
                }
                self.notice = Some(error.message());
            }
        }
        if self.location {
            if let Some(country) = self.lists[0]
                .iter()
                .flatten()
                .find(|row| row.code == self.draft[0].code)
            {
                self.draft[0].children = country.children || !self.draft[1].code.is_empty();
                if self.original[0].code == self.draft[0].code {
                    self.original[0].children = self.draft[0].children;
                }
            }
        }
    }

    fn sample(&mut self) {
        let sample = |code: &str, name: &str, children| Item {
            code: code.into(),
            name: name.into(),
            children,
            image: String::new(),
        };
        let rows = if !self.location {
            vec![
                sample("1", "Co-op Club", false),
                sample("2", "Steam Deck", false),
                sample("3", "Indie Games", false),
                sample("4", "Ночная смена", false),
            ]
        } else if self.field == 0 {
            vec![
                sample("JP", "Япония", true),
                sample("RU", "Россия", true),
                sample("FI", "Финляндия", true),
            ]
        } else {
            let (region, city) = match self.draft[0].code.as_str() {
                "RU" => ("Карелия", "Петрозаводск"),
                "FI" => ("Уусимаа", "Хельсинки"),
                _ => ("Хоккайдо", "Саппоро"),
            };
            if self.field == 1 {
                vec![sample("01", region, true)]
            } else {
                vec![sample("1", city, false)]
            }
        };
        let original =
            (self.field == 0).then(|| [rows[0].clone(), Item::default(), Item::default()]);
        self.receive(Ok(Reply::List(original, rows)));
    }
}

impl Launcher {
    pub(crate) fn load_editor_group(&mut self, location: bool, cx: &mut Cx) {
        if !self.editor_open()
            || self.rt.decorations.editor.tab != if location { Tab::Location } else { Tab::Group }
        {
            return;
        }
        let demo = self.demo || cfg!(any(test, feature = "previews"));
        self.rt.decorations.editor.group = State {
            editor: self.editor_revision(),
            location,
            demo,
            session: if demo { None } else { Session::capture(self) },
            ..State::default()
        };
        self.request_group(Request::Open, cx);
    }

    pub(crate) fn group_matches(&self, stamp: u64) -> bool {
        let editor = &self.rt.decorations.editor;
        let s = &editor.group;
        self.editor_open()
            && s.token == stamp
            && s.editor == self.editor_revision()
            && editor.tab
                == if s.location {
                    Tab::Location
                } else {
                    Tab::Group
                }
    }

    fn request_group(&mut self, request: Request, cx: &mut Cx) {
        let s = &mut self.rt.decorations.editor.group;
        if s.demo {
            if !matches!(request, Request::Save(_)) {
                s.sample();
            }
            return;
        }
        let (Some(session), Some(service)) = (s.session.clone(), accounts::service()) else {
            s.receive(Err(Error::Unavailable));
            return;
        };
        s.phase = if matches!(request, Request::Save(_)) {
            Phase::Saving
        } else {
            Phase::Loading
        };
        s.token = token();
        s.notice = None;
        let stamp = s.token;
        let task = service.spawn(run(session.clone(), s.location, s.draft.clone(), request));
        cx.spawn(async move |weak, cx| {
            let result = task.await.unwrap_or(Err(Error::Unavailable));
            let _ = weak.update(cx, |app, cx| {
                if !app.group_matches(stamp) {
                    return;
                }
                let result = if session.matches(app) {
                    result
                } else {
                    Err(Error::Stale)
                };
                let saved = matches!(result, Ok(Reply::Saved(_)));
                app.rt.decorations.editor.group.receive(result);
                if saved {
                    app.editor_saved(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn group_action(&mut self, stamp: u64, action: Action, cx: &mut Cx) {
        if self.popup != D::None
            || self.wardrobe_open()
            || self.rt.decorations.editor.discard.is_some()
            || !self.group_matches(stamp)
        {
            return;
        }
        let s = &self.rt.decorations.editor.group;
        match action {
            Action::Retry if s.phase == Phase::Failed => self.load_editor_group(s.location, cx),
            Action::Save if s.phase == Phase::Review && s.dirty() && !s.demo => {
                if s.session
                    .as_ref()
                    .is_some_and(|session| session.matches(self))
                {
                    self.request_group(Request::Save(s.original.clone()), cx);
                } else {
                    self.rt.decorations.editor.group.receive(Err(Error::Stale));
                }
            }
            _ => {
                let s = &mut self.rt.decorations.editor.group;
                s.edit(action);
                if matches!(action, Action::Review) && s.phase == Phase::Review {
                    self.scroll = 0.;
                    self.target = 0.;
                }
                if s.phase == Phase::Ready
                    && s.missing()
                    && matches!(action, Action::Field(_) | Action::Retry)
                {
                    let field = s.field;
                    self.request_group(Request::List(field), cx);
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn group_editor_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Cx) -> bool {
        let s = &mut self.rt.decorations.editor.group;
        let key = &event.keystroke;
        if key.key == "escape" && s.phase == Phase::Review {
            s.edit(Action::Back);
        } else if s.phase == Phase::Ready && s.focused {
            match key.key.as_str() {
                "escape" | "enter" => s.focused = false,
                _ => {
                    s.search.edit(key, 96, cx);
                    s.filter();
                    s.token = token();
                }
            }
        } else {
            return false;
        }
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn moscow() -> Value {
        json!({"LocationData": {
            "locCountry":"Russian Federation","locCountryCode":"RU",
            "locState":"Moscow City","locStateCode":"48",
            "locCity":"Moscow","locCityCode":41460
        }})
    }

    #[test]
    fn location_lists_use_parent_codes_and_numeric_city_ids() {
        let draft = current(&moscow(), true).unwrap();
        let countries = json!([
            {"countrycode":"RU","hasstates":1,"countryname":"Russian Federation"},
            {"countrycode":"AQ","hasstates":0,"countryname":"Antarctica"}
        ]);
        let list = options(&countries, true, 0, &draft).unwrap();
        assert_eq!(list[0].code, "AQ");
        assert!(!list[0].children && list[1].children);
        let states = json!([{"countrycode":"RU","statecode":"01","statename":"Adygeya"}]);
        assert_eq!(options(&states, true, 1, &draft).unwrap()[0].code, "01");
        let mut cities =
            json!([{"countrycode":"RU","statecode":"48","cityid":41460,"cityname":"Moscow"}]);
        assert_eq!(
            options(&cities, true, 2, &draft).unwrap()[0].code,
            draft[2].code
        );
        cities[0]["statecode"] = json!("01");
        assert!(options(&cities, true, 2, &draft).is_err());
        assert!(current(&json!({"LocationData":{}}), true).is_err());
        assert!(verified(&moscow(), true, &draft).is_ok());
        let mut wrong = moscow();
        wrong["LocationData"]["locCityCode"] = json!(1);
        assert_eq!(
            verified(&wrong, true, &draft).unwrap_err(),
            Error::Unconfirmed
        );
    }

    #[test]
    fn location_omits_only_unset_descendants() {
        let country = json!({"LocationData":{"locCountryCode":"RU"}});
        let mut draft = current(&country, true).unwrap();
        assert_eq!(draft[0].code, "RU");
        assert!(draft[1].code.is_empty() && draft[2].code.is_empty());
        assert!(verified(&country, true, &draft).is_ok());
        let region =
            json!({"LocationData":{"locCountryCode":"RU","locStateCode":"01","locCity":""}});
        draft = current(&region, true).unwrap();
        assert_eq!(draft[1].code, "01");
        assert!(draft[2].code.is_empty());
        assert!(verified(&region, true, &draft).is_ok());
        assert_eq!(
            verified(&country, true, &draft).unwrap_err(),
            Error::Unconfirmed
        );
        for data in [
            json!({}),
            json!({"locCountryCode":"RU","locState":"Регион"}),
            json!({"locCountryCode":"RU","locCity":"Город"}),
            json!({"locCountryCode":"RU","locStateCode":"01","locCity":"Город"}),
            json!({"locCountryCode":"RU","locCityCode":12}),
            json!({"locCountryCode":"","locStateCode":"01"}),
        ] {
            let config = json!({"LocationData": data});
            assert_eq!(current(&config, true).unwrap_err(), Error::Invalid);
            assert_eq!(
                verified(&config, true, &Selection::default()).unwrap_err(),
                Error::Unconfirmed
            );
        }
    }

    #[test]
    fn changing_or_clearing_a_parent_invalidates_only_its_descendants() {
        let mut s = State {
            location: true,
            ..Default::default()
        };
        let draft = current(&moscow(), true).unwrap();
        let rows = vec![
            draft[0].clone(),
            place(0, "AQ".into(), "Антарктида".into(), false).unwrap(),
        ];
        s.receive(Ok(Reply::List(Some(draft), rows)));
        s.edit(Action::Pick(0));
        assert!(!s.dirty());
        s.edit(Action::Field(1));
        s.lists[2] = Some(vec![s.draft[2].clone()]);
        s.edit(Action::Hide);
        assert_eq!(s.draft[0].code, "RU");
        assert!(!s.enabled(2) && s.lists[2].is_none() && s.draft[2].code.is_empty());
        s.edit(Action::Reset);
        assert!(!s.dirty() && s.enabled(2));
        s.search.replace("АНТАР", 96);
        s.filter();
        assert_eq!(s.results, [1]);
        s.edit(Action::Pick(1));
        assert!(!s.enabled(1) && !s.enabled(2) && s.dirty());
        s.edit(Action::Hide);
        assert!(s.draft.iter().all(|i| i.code.is_empty()));
        s.phase = Phase::Saving;
        s.receive(Err(Error::Unconfirmed));
        assert!(s.dirty() && !s.saved && s.phase == Phase::Failed);
    }

    #[test]
    fn only_explicit_absence_confirms_an_empty_group() {
        let empty = Selection::default();
        for config in [json!({"PrimaryGroup":null}), json!({"PrimaryGroup":false})] {
            assert!(verified(&config, false, &empty).is_ok());
        }
        let partial = json!({"LocationData":{"locCountryCode":"RU"}});
        assert_eq!(current(&partial, false).unwrap_err(), Error::Invalid);
        assert_eq!(
            verified(&partial, false, &empty).unwrap_err(),
            Error::Unconfirmed
        );
    }

    #[test]
    fn primary_group_identifies_clans_and_uses_only_valid_steam_art() {
        let mut row =
            json!({"steamid": "103582791429521412", "name":"Игроки", "avatarHash":"a".repeat(40)});
        let item = group(&row).unwrap();
        assert!(item.image.ends_with("_medium.jpg"));
        let draft = current(&json!({"PrimaryGroup":row}), false).unwrap();
        assert!(verified(&json!({"PrimaryGroup":null}), false, &draft).is_err());
        row["avatarHash"] = json!("../../invalid");
        assert!(group(&row).unwrap().image.is_empty());
        row["steamid"] = json!(76561197960265730u64);
        assert!(group(&row).is_err());
    }

    #[gpui::test]
    fn only_a_current_review_can_request_a_save(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        entity.update(cx, |app, cx| {
            app.rt = crate::runtime::Runtime::preview();
            app.rt.steam.id = Some(0x0110_0001_ffff_fffe);
            app.goto(crate::P::Showcase);
            app.begin_steam_editor(false, Tab::Group, cx);
            let initial = app.rt.decorations.editor.group.token;
            app.group_action(initial, Action::Pick(1), cx);
            let next = app.rt.decorations.editor.group.token;
            app.group_action(initial, Action::Review, cx);
            assert!(app.rt.decorations.editor.group.phase == Phase::Ready);
            app.group_action(next, Action::Review, cx);
            let review = app.rt.decorations.editor.group.token;
            app.group_action(review, Action::Save, cx);
            let group = &app.rt.decorations.editor.group;
            assert!(group.demo && group.dirty() && group.phase == Phase::Review);
            app.group_action(review, Action::Back, cx);
            assert!(!app.group_matches(review));
            app.begin_steam_editor(false, Tab::Location, cx);
            app.group_action(review, Action::Save, cx);
            let group = &app.rt.decorations.editor.group;
            assert!(group.location && !group.saving() && !group.dirty());
        });
    }
}
