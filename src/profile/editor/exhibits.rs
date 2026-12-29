//! Steam moves a selected preview and its inputs into the form at runtime.
//! Each purchase of the same showcase owns a separate set of controls.
use super::Tab;
use crate::{
    accounts,
    article_data::decoded,
    discussions::{next_tag, Tag},
    profile::{
        community_edit::{Endpoint, Error, Session},
        showcases::{self, Showcase},
    },
    Cx, Launcher, D,
};
use std::collections::BTreeMap;
mod collection;
pub(crate) use collection::Step;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Read,
    Save,
    RestoreDraft,
}
pub(crate) mod favorite;
pub(crate) mod media;
mod text;

type Fields = Vec<(String, String)>;
type Previews = BTreeMap<Key, Showcase>;
const SELECT: &str = "profile_showcase[]";
const PURCHASE: &str = "profile_showcase_purchaseid[]";
const SHORT_PURCHASE: &str = "showcase_purchaseid[]";
pub(crate) const MAX_VALUE_BYTES: usize = 65_536;

// Only the ordered controls below can contribute to these parallel arrays.
// A scalar or an indexed alias in any other preview can also replace a row.
fn order_field(name: &str) -> bool {
    let root = name.split('[').next().unwrap_or_default();
    [SELECT, PURCHASE, SHORT_PURCHASE]
        .iter()
        .any(|field| field.strip_suffix("[]") == Some(root))
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Debug)]
pub(crate) struct Key(pub u32, pub u64);

#[derive(Clone, PartialEq, Eq, Default)]
struct Config {
    fields: Fields,
    style: Option<(usize, Fields)>,
    text: text::Controls,
    game: Option<usize>,
    collection: collection::Collector,
    media: media::Controls,
}

#[derive(Clone, PartialEq, Eq, Default)]
pub(crate) struct Form {
    pub order: Vec<Key>,
    choices: Vec<Vec<(Key, String)>>,
    purchase_name: String,
    common: Config,
    configs: BTreeMap<Key, Config>,
}

// Tag::attr handles attribute values. A bare boolean attribute (selected,
// disabled, checked) must also be recognised, but never inside a quoted value.
fn flag(t: &Tag<'_>, name: &str) -> bool {
    let mut attrs = t.opening().trim_end_matches('>').trim_end_matches('/');
    while !attrs.is_empty() {
        let end = attrs
            .find(|c: char| c.is_ascii_whitespace() || c == '=')
            .unwrap_or(attrs.len());
        if attrs[..end].eq_ignore_ascii_case(name) {
            return true;
        }
        attrs = attrs[end..].trim_start();
        if let Some(after) = attrs.strip_prefix('=') {
            let value = after.trim_start();
            attrs = match value.chars().next() {
                Some(quote @ ('\'' | '"')) => value[1..].split_once(quote),
                _ => value.split_once(char::is_whitespace),
            }
            .map_or("", |(_, tail)| tail.trim_start());
        }
    }
    false
}

fn tag_name<'a>(tag: &Tag<'a>) -> &'a str {
    tag.opening()[1..]
        .split([' ', '\n', '\r', '\t', '>'])
        .next()
        .unwrap_or_default()
}

fn contents<'a>(html: &mut &'a str, name: &str) -> Option<&'a str> {
    let start = *html;
    let mut depth = 1;
    while let Some(t) = next_tag(html) {
        let tag = tag_name(&t);
        if tag == name {
            depth += 1;
        } else if tag.strip_prefix('/') == Some(name) {
            depth -= 1;
            if depth == 0 {
                return Some(&start[..start.len() - html.len() - t.opening().len()]);
            }
        }
    }
    None
}

// Display text decoding is intentionally lossy in DASH. Never normalize
// punctuation or whitespace in Steam's submitted titles, notes or hidden data.
fn value(raw: &str) -> Option<String> {
    if raw.len() > MAX_VALUE_BYTES || raw.contains('\0') {
        return None;
    }
    for tail in raw.split('&').skip(1) {
        if let Some((entity, _)) = tail.split_once(';') {
            if entity.starts_with('#') {
                let part = format!("&{entity};");
                if decoded(&part) == part {
                    return None;
                }
            } else if !matches!(entity, "amp" | "lt" | "gt" | "quot" | "apos" | "nbsp") {
                return None;
            }
        }
    }
    Some(decoded(&raw.replace("&nbsp;", "&#160;")))
}

struct Choice {
    value: String,
    purchase: Option<String>,
    title: String,
}

fn options(html: &mut &str) -> Option<(Vec<Choice>, usize)> {
    let mut rows = vec![];
    let mut selected = None;
    let mut group_disabled = false;
    while let Some(t) = next_tag(html) {
        match tag_name(&t) {
            "/select" => return (!rows.is_empty()).then_some((rows, selected.unwrap_or(0))),
            "optgroup" => group_disabled = flag(&t, "disabled"),
            "/optgroup" => group_disabled = false,
            "option" => {
                let title = decoded(html.split_once('<')?.0.trim());
                let active = flag(&t, "selected");
                if group_disabled || flag(&t, "disabled") {
                    if active {
                        return None;
                    }
                    continue;
                }
                if rows.len() >= 128 || (active && selected.replace(rows.len()).is_some()) {
                    return None;
                }
                rows.push(Choice {
                    value: value(t.attr("value")?)?,
                    purchase: t.attr("data-purchaseid").map(str::to_owned),
                    title,
                });
            }
            "/option" => (),
            _ => return None,
        }
    }
    None
}

impl Config {
    fn control(&mut self, t: &Tag<'_>, html: &mut &str, owner: Option<Key>) -> Option<()> {
        let name = t.attr("name").unwrap_or_default();
        if name.is_empty() || flag(t, "disabled") {
            return Some(());
        }
        if self.fields.len() >= 1024
            || order_field(name)
            || t.attr("form").is_some()
            || !(name.starts_with("rgShowcase")
                || name.starts_with("showcase_")
                || name.starts_with("profile_showcase_"))
        {
            return None;
        }
        // Steam detaches style controls and looks them up by type + purchase.
        // Never submit an alias or a second style copied from a different panel.
        let id = t.attr("id").unwrap_or_default();
        let style = id.starts_with("showcase_style_") || name.starts_with("rgShowcaseStyle");
        if style {
            let Key(kind, purchase) = owner?;
            if kind == 0
                || self
                    .fields
                    .iter()
                    .any(|(n, _)| n.starts_with("rgShowcaseStyle"))
                || (name != format!("rgShowcaseStyle[{kind}_{purchase}]")
                    && !(purchase == 0 && name == format!("rgShowcaseStyle[{kind}]")))
                || !(id == format!("showcase_style_{kind}_{purchase}") && tag_name(t) == "select"
                    || id.is_empty() && tag_name(t) == "input" && t.attr("type") == Some("hidden"))
            {
                return None;
            }
        }
        let v = match tag_name(t) {
            "input" => match t.attr("type").unwrap_or("text") {
                "button" | "submit" | "reset" => return Some(()),
                "radio" | "checkbox" if !flag(t, "checked") => return Some(()),
                "radio" | "checkbox" => value(t.attr("value").unwrap_or("on"))?,
                "hidden" | "text" => value(t.attr("value").unwrap_or_default())?,
                _ => return None,
            },
            "textarea" => {
                let (raw, tail) = html.split_once("</textarea>")?;
                *html = tail;
                let raw = raw
                    .strip_prefix("\r\n")
                    .or_else(|| raw.strip_prefix('\n'))
                    .unwrap_or(raw);
                value(raw)?
            }
            "select" if !flag(t, "multiple") => {
                let (rows, pos) = options(html)?;
                let v = rows[pos].value.clone();
                if style {
                    self.style = Some((
                        self.fields.len(),
                        rows.into_iter().map(|r| (r.value, r.title)).collect(),
                    ));
                }
                v
            }
            _ => return None,
        };
        self.text.observe(t, name, self.fields.len())?;
        if tag_name(t) == "input"
            && t.attr("type") == Some("hidden")
            && name.ends_with("[appid]")
            && !flag(t, "readonly")
        {
            self.game = Some(self.fields.len());
        }
        self.fields.push((name.into(), v));
        Some(())
    }
}

impl Form {
    fn parse(html: &str) -> Option<(Self, Previews)> {
        Self::parse_bound(html, None)
    }

    fn parse_bound(mut html: &str, prior: Option<&Self>) -> Option<(Self, Previews)> {
        let mut form = Self::default();
        let mut previews = Previews::new();
        let mut purchases = Vec::new();
        while let Some(t) = next_tag(&mut html) {
            let id = t.attr("id").unwrap_or_default();
            match tag_name(&t) {
                "div" if t.attr("data-eshowcasetype").is_some() => {
                    let k = Key(
                        t.attr("data-eshowcasetype")?.parse().ok()?,
                        t.attr("data-purchaseid")?.parse().ok()?,
                    );
                    let mut body = contents(&mut html, "div")?;
                    // Some previews are the customization container itself.
                    // Others hold the public markup inside their outer div.
                    let section = format!("{}{body}</div>", t.opening());
                    if let Some(preview) = showcases::parse(&section).into_iter().next() {
                        previews.insert(k, preview);
                    }
                    let mut config = Config::default();
                    let slot_markup = body;
                    while let Some(tag) = next_tag(&mut body) {
                        match tag_name(&tag) {
                            "input" | "select" | "textarea" => {
                                config.control(&tag, &mut body, Some(k))?
                            }
                            "fieldset" if flag(&tag, "disabled") => return None,
                            _ => (),
                        }
                    }
                    config.text.validate(&config.fields, k)?;
                    config.media = media::Controls::parse(k, slot_markup, &config.fields)?;
                    if k.0 == 2 {
                        config.collection = collection::Collector::parse(
                            slot_markup,
                            k,
                            &config.fields,
                            prior.and_then(|f| f.configs.get(&k)).map(|c| &c.collection),
                        )
                        .unwrap_or_default();
                    }
                    if form.configs.len() >= 128 || form.configs.insert(k, config).is_some() {
                        return None;
                    }
                }
                "select" if t.attr("name") == Some(SELECT) => {
                    if form.order.len() >= 64
                        || id != format!("showcase_{}_select", form.order.len())
                        // Steam's change handler selects the purchase input
                        // by data-slot, independent of the select's own id.
                        || (flag(&t, "data-slot")
                            && t.attr("data-slot").is_none_or(|v| v != form.order.len().to_string()))
                        || flag(&t, "multiple")
                        || flag(&t, "disabled")
                        || flag(&t, "form")
                    {
                        return None;
                    }
                    let (rows, pos) = options(&mut html)?;
                    let mut choices = vec![];
                    for r in rows {
                        let k = Key(
                            r.value.parse().ok()?,
                            r.purchase.as_deref().unwrap_or("0").parse().ok()?,
                        );
                        if (k.0 == 0 && k.1 != 0) || choices.iter().any(|(key, _)| *key == k) {
                            return None;
                        }
                        choices.push((k, r.title));
                    }
                    form.order.push(choices[pos].0);
                    form.choices.push(choices);
                }
                "input" if id == format!("showcase_{}_purchaseid", purchases.len()) => {
                    let name = t.attr("name")?;
                    if purchases.len() >= 64
                        || t.attr("type") != Some("hidden")
                        || ["disabled", "readonly", "form"].iter().any(|a| flag(&t, a))
                        || !matches!(name, PURCHASE | SHORT_PURCHASE)
                        || (!purchases.is_empty() && name != form.purchase_name)
                    {
                        return None;
                    }
                    form.purchase_name = name.into();
                    purchases.push(t.attr("value").unwrap_or_default());
                }
                "input" | "select" | "textarea" => form.common.control(&t, &mut html, None)?,
                "fieldset" if flag(&t, "disabled") => return None,
                _ => (),
            }
        }
        // Steam can leave the hidden value blank for its script to fill in.
        // An explicit ID must agree with the selected purchase, even on reread.
        if purchases.len() != form.order.len()
            || purchases
                .iter()
                .zip(&form.order)
                .any(|(&id, k)| !id.is_empty() && id != k.1.to_string())
        {
            return None;
        }
        form.common.text.validate(&form.common.fields, Key(0, 0))?;
        media::Controls::parse(Key(0, 0), "", &form.common.fields)?;
        form.check_collectors();
        form.valid().then_some((form, previews))
    }

    fn valid(&self) -> bool {
        self.order.len() == self.choices.len()
            && self
                .order
                .iter()
                .enumerate()
                .all(|(i, k)| (k.0 == 0 || !self.order[..i].contains(k)) && self.available(i, *k))
    }

    pub fn available(&self, i: usize, k: Key) -> bool {
        self.choices
            .get(i)
            .is_some_and(|opts| opts.iter().any(|(id, _)| *id == k))
            && (k.0 == 0 || self.configs.contains_key(&k))
    }

    pub fn can_swap(&self, i: usize, j: usize) -> bool {
        self.order
            .get(i)
            .zip(self.order.get(j))
            .is_some_and(|(&a, &b)| a != b && self.available(i, b) && self.available(j, a))
    }

    pub fn choices(&self, i: usize) -> impl Iterator<Item = (Key, &str)> {
        self.choices[i]
            .iter()
            .filter(move |(k, _)| {
                self.available(i, *k)
                    && (k.0 == 0 || !self.order.contains(k) || self.order[i] == *k)
            })
            .map(|(k, name)| (*k, name.as_str()))
    }

    pub fn style(&self, k: Key) -> Option<(&str, &Fields)> {
        let c = self.configs.get(&k)?;
        let (index, options) = c.style.as_ref()?;
        Some((&c.fields[*index].1, options))
    }

    fn fields(&self) -> Fields {
        let mut fields = self.common.fields.clone();
        for &k in &self.order {
            fields.push((SELECT.into(), k.0.to_string()));
            fields.push((self.purchase_name.clone(), k.1.to_string()));
            if k.0 != 0 {
                fields.extend_from_slice(&self.configs[&k].fields);
            }
        }
        fields
    }

    fn demo() -> Self {
        let rows: Vec<_> = [
            (0, "Без витрины"),
            (6, "Любимая игра"),
            (7, "Скриншоты"),
            (8, "Своя информация"),
            (13, "Иллюстрации"),
            (22, "Избранная иллюстрация"),
            (2, "Коллекционер игр"),
            (10, "Обзор"),
        ]
        .into_iter()
        .map(|(id, name)| (Key(id, 0), name.to_string()))
        .collect();
        let mut f = Self {
            order: vec![Key(6, 0), Key(7, 0), Key(8, 0), Key(0, 0)],
            choices: vec![rows.clone(); 4],
            configs: rows.iter().map(|(k, _)| (*k, Config::default())).collect(),
            ..Default::default()
        };
        f.configs.insert(
            Key(7, 0),
            Config {
                fields: vec![("rgShowcaseStyle[7]".into(), "0".into())],
                style: Some((
                    0,
                    vec![
                        ("0".into(), "Обычный".into()),
                        ("1".into(), "Компактный".into()),
                    ],
                )),
                ..Default::default()
            },
        );
        f.configs.insert(Key(8, 0), text::sample());
        media::sample(&mut f);
        f.configs.insert(Key(6, 0), favorite::sample());
        f.configs.get_mut(&Key(2, 0)).unwrap().collection = collection::Collector::demo();
        f
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Phase {
    #[default]
    Offline,
    Loading,
    Ready,
    Review,
    Saving,
    Reconcile,
    ReadOnly,
}

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Open(usize),
    Select(usize, Key),
    Swap(usize, usize),
    Style(Key),
    Write(Key),
    Games(Key, usize),
    GamePage(bool),
    ChooseGame(u32),
    Exchange(usize),
    ClearSlot,
    Media(Key, usize),
    MediaPage(bool),
    ChooseMedia(u64),
    ClearMedia,
    RetryMedia,
    RestoreDraft,
    Reset,
    Review,
    Back,
    Submit,
    Reload,
}

#[derive(Default)]
pub(crate) struct State {
    session: Option<Session>,
    base: Form,
    pub draft: Form,
    pub previews: Previews,
    pub picker: Option<usize>,
    pub writing: Option<text::Writing>,
    pub games: Option<favorite::Picker>,
    pub media: Option<media::Picker>,
    media_choices: BTreeMap<(Key, usize), media::Selection>,
    choices: BTreeMap<(Key, usize), favorite::Entry>,
    pub phase: Phase,
    pub note: Option<&'static str>,
    pub demo: bool,
    pub token: u64,
    pub steps: Vec<Step>,
    confirmed: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl State {
    pub(crate) fn dirty(&self) -> bool {
        self.base.order != self.draft.order
            || self.draft.order.iter().any(|k| self.content_changed(*k))
    }

    pub(crate) fn saving(&self) -> bool {
        self.phase == Phase::Saving
    }

    pub fn original_position(&self, k: Key) -> Option<usize> {
        self.base
            .order
            .iter()
            .filter(|o| o.0 == k.0)
            .position(|o| *o == k)
    }

    pub fn changed(&self, i: usize) -> bool {
        let k = self.draft.order[i];
        self.base.order[i] != k || self.content_changed(k)
    }

    fn content_changed(&self, k: Key) -> bool {
        self.base.style(k) != self.draft.style(k)
            || self.base.text(k) != self.draft.text(k)
            || self.base.favorite(k) != self.draft.favorite(k)
            || self.base.collection(k) != self.draft.collection(k)
            || self.base.media(k) != self.draft.media(k)
    }

    fn edit(&mut self, action: Action) {
        use Action::*;
        if self.phase == Phase::Review && matches!(action, Back) {
            self.phase = Phase::Ready;
            self.steps.clear();
        } else if self.phase == Phase::Ready {
            let picker = self.picker.take();
            let writing = self.writing.take();
            let games = self.games.take();
            let media = self.media.take();
            match action {
                Media(..) | MediaPage(_) | ChooseMedia(_) | ClearMedia | RetryMedia => {
                    self.edit_media(action, media);
                }
                GamePage(forward) => {
                    if let Some(mut page) = games {
                        page.step(forward);
                        self.games = Some(page);
                    }
                }
                Exchange(to) => {
                    if let Some(page) = games {
                        if page.can_exchange(to) {
                            self.exchange(page.key, page.slot, to);
                        }
                    }
                }
                ClearSlot => {
                    if let Some(page) = games {
                        if page.can_clear() {
                            // Keep the previous title for the confirmation screen.
                            self.draft.assign(page.key, page.slot, 0);
                        }
                    }
                }
                ChooseGame(app) => {
                    if let Some(page) = games {
                        if let Some(game) = page.visible().find(|g| g.app == app) {
                            if self.draft.assign(page.key, page.slot, app) {
                                self.choices.insert((page.key, page.slot), game.clone());
                            }
                        };
                    }
                }
                Write(k)
                    if self.draft.order.contains(&k)
                        && !writing.as_ref().is_some_and(|t| t.key == k) =>
                {
                    self.writing = text::Writing::open(&self.draft, k);
                }
                Open(i) if i < self.draft.order.len() && picker != Some(i) => self.picker = Some(i),
                Select(i, k)
                    if picker == Some(i) && self.draft.choices(i).any(|(id, _)| id == k) =>
                {
                    self.draft.order[i] = k;
                }
                Swap(i, j) if self.draft.can_swap(i, j) => self.draft.order.swap(i, j),
                Style(k) if self.draft.order.contains(&k) => {
                    if let Some(c) = self.draft.configs.get_mut(&k) {
                        if let Some((field, styles)) = &c.style {
                            let v = &mut c.fields[*field].1;
                            if let Some(pos) = styles.iter().position(|(id, _)| id == v) {
                                *v = styles[(pos + 1) % styles.len()].0.clone();
                            }
                        }
                    }
                }
                Reset => {
                    self.draft = self.base.clone();
                    self.choices.clear();
                    self.media_choices.clear();
                }
                Review if self.dirty() && !self.demo => {
                    if !self.review_steps() {
                        self.note =
                            Some("Не удалось проверить все места витрины. Обновите данные Steam.");
                        self.token = token();
                        return;
                    }
                    self.phase = Phase::Review;
                }
                _ => (),
            }
        } else {
            return;
        }
        self.note = None;
        self.token = token();
    }
}

fn token() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl State {
    // A disconnected POST is never retried. Compare a fresh, session-bound
    // read with both endpoints while retaining the draft and its selections.
    // Return true only if the entire reviewed plan was confirmed.
    fn finish_recheck(&mut self, result: Result<(Form, Previews), Error>) -> bool {
        self.phase = Phase::Reconcile;
        let (actual, previews) = match result {
            Ok(data) => data,
            Err(error) => {
                self.note = Some(error.message());
                return false;
            }
        };
        let unchanged = actual == self.base;
        if unchanged {
            self.note = Some("В Steam остались прежние настройки. Черновик сохранён. Проверьте его перед повторной отправкой.");
        } else if self
            .reviewed_plan()
            .is_some_and(|plan| plan.completed(&self.base, &actual))
        {
            self.note = Some("Steam подтвердил изменения витрин.");
            self.draft = actual.clone();
            self.base = actual;
            self.media_choices.clear();
            self.choices.clear();
        } else {
            self.note = Some("Витрины в Steam отличаются от исходных настроек и от черновика. Черновик сохранён. Новые изменения не отправлялись.");
            return false;
        }
        self.previews = previews;
        self.steps.clear();
        self.confirmed = Default::default();
        self.phase = self.base.loaded_phase();
        !unchanged
    }
}

#[cfg(test)]
fn verified(form: &Form, fields: &Fields) -> Result<(), Error> {
    if form.fields() == *fields {
        Ok(())
    } else {
        Err(Error::Unconfirmed)
    }
}

async fn request(
    session: Session,
    base: Option<Form>,
    media: media::Sources,
    save: Option<(
        collection::Plan,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
    )>,
) -> Result<(Form, Previews), Error> {
    media::verify(session.owner(), media).await?;
    let web = session.connect().await?;
    let html = web.showcases().await?;
    let Some(base) = base else {
        return Form::parse(&html).ok_or(Error::Invalid);
    };
    let current = Form::parse_bound(&html, Some(&base)).ok_or(Error::Invalid)?;
    let Some((plan, confirmed)) = save else {
        return Ok(current);
    };
    // Include inactive showcases in this comparison. Selecting one must never
    // write stale slot data over a more recent edit from the Steam client.
    if current.0 != base {
        return Err(Error::Stale);
    }
    plan.save(&web, base, current, &confirmed).await
}

impl Launcher {
    pub(crate) fn load_editor_exhibits(&mut self, cx: &mut Cx) {
        if !self.editor_open() || self.rt.decorations.editor.tab != Tab::Exhibits {
            return;
        }
        let s = &mut self.rt.decorations.editor.exhibits;
        if s.saving() || s.dirty() || s.phase == Phase::Loading {
            return;
        }
        *s = State::default();
        if self.demo || cfg!(any(test, feature = "previews")) {
            s.token = token();
            s.demo = true;
            s.phase = Phase::Ready;
            s.base = Form::demo();
            s.draft = s.base.clone();
            #[cfg(feature = "previews")]
            if s.preview_media() {
                cx.notify();
                return;
            }
            #[cfg(feature = "previews")]
            if std::env::var("DASH_PREVIEW_EDIT").as_deref() == Ok("info") {
                s.base.order.swap(0, 2);
                let key = Key(8, 0);
                if let Some(c) = s.base.configs.get_mut(&key) {
                    c.fields[1].1="[b]На этой неделе[/b]\n[list][*]Hollow Knight — найти двух личинок.\n[*]Cyberpunk 2077 — собрать альбом Найт-Сити.[/list]".into();
                }
                s.draft = s.base.clone();
                s.edit(Action::Write(key));
            } else {
                self.preview_exhibit_picker(cx);
            }
        } else {
            self.request_exhibits(Operation::Read, cx);
        }
        cx.notify();
    }

    pub(crate) fn exhibit_action(&mut self, stamp: u64, action: Action, cx: &mut Cx) {
        let e = &self.rt.decorations.editor;
        if self.popup != D::None
            || !self.editor_open()
            || self.wardrobe_open()
            || e.discard.is_some()
            || e.tab != Tab::Exhibits
            || e.exhibits.token != stamp
        {
            return;
        }
        let s = &e.exhibits;
        if s.session
            .as_ref()
            .is_some_and(|session| !session.matches(self))
        {
            self.rt.decorations.editor.exhibits = State {
                note: Some(Error::Stale.message()),
                token: token(),
                ..Default::default()
            };
            cx.notify();
            return;
        }
        if ((s.phase == Phase::Review && matches!(action, Action::Submit))
            || (s.phase == Phase::Ready
                && matches!(
                    action,
                    Action::Review
                        | Action::ChooseGame(_)
                        | Action::ClearSlot
                        | Action::Exchange(_)
                )))
            && !self.exhibit_games_current(action)
        {
            let s = &mut self.rt.decorations.editor.exhibits;
            s.note = Some("Проверьте доступ к выбранной игре в библиотеке Steam.");
            s.phase = Phase::Ready;
            s.games = None;
            s.token = token();
            cx.notify();
            return;
        }
        if matches!(
            action,
            Action::Review | Action::Submit | Action::ChooseMedia(_)
        ) && !self.exhibit_media_current(action)
        {
            let state = &mut self.rt.decorations.editor.exhibits;
            state.note = Some("Проверьте доступность выбранных публикаций Steam.");
            if state.phase == Phase::Review {
                state.phase = Phase::Ready;
                state.token = token();
            }
            cx.notify();
            return;
        }
        match action {
            Action::Media(..) | Action::MediaPage(_) | Action::RetryMedia
                if s.phase == Phase::Ready =>
            {
                self.rt.decorations.editor.exhibits.edit(action);
                self.load_exhibit_media(cx);
            }
            Action::Games(k, slot)
                if s.phase == Phase::Ready
                    && s.draft.order.contains(&k)
                    && s.draft.selected_app(k, slot).is_some() =>
            {
                let mut games = (!s
                    .games
                    .as_ref()
                    .is_some_and(|p| p.key == k && p.slot == slot))
                .then(|| self.exhibit_games(k, slot));
                let s = &mut self.rt.decorations.editor.exhibits;
                s.edit(action);
                if let Some(page) = &mut games {
                    for (i, name) in page.used.drain(..) {
                        s.choices.insert((k, i), name);
                    }
                }
                s.games = games;
            }
            Action::RestoreDraft
                if s.phase == Phase::Reconcile && !s.steps.is_empty() && !s.demo =>
            {
                self.request_exhibits(Operation::RestoreDraft, cx);
            }
            Action::Reload if s.phase == Phase::Reconcile => {
                self.request_exhibits(Operation::Read, cx);
            }
            Action::Reload if !s.dirty() => self.load_editor_exhibits(cx),
            Action::Submit
                if !s.demo && s.phase == Phase::Review && s.dirty() && s.draft.valid() =>
            {
                self.request_exhibits(Operation::Save, cx);
            }
            _ => self.rt.decorations.editor.exhibits.edit(action),
        }
        cx.notify();
    }

    fn request_exhibits(&mut self, operation: Operation, cx: &mut Cx) {
        let saving = operation == Operation::Save;
        let restoring = operation == Operation::RestoreDraft;
        if self.demo || cfg!(any(test, feature = "previews")) {
            return;
        }
        let revision = self.editor_revision();
        let rechecking = operation == Operation::Read
            && self.rt.decorations.editor.exhibits.phase == Phase::Reconcile;
        let bound = saving || restoring || rechecking;
        let session = if bound {
            self.rt.decorations.editor.exhibits.session.clone()
        } else {
            Session::capture(self)
        };
        let s = &mut self.rt.decorations.editor.exhibits;
        let stamp = token();
        s.token = stamp;
        let Some((session, service)) = session.zip(accounts::service()) else {
            s.phase = if restoring || rechecking {
                Phase::Reconcile
            } else if saving {
                Phase::Ready
            } else {
                Phase::Offline
            };
            s.note = Some(Error::Unavailable.message());
            return;
        };
        s.note = None;
        s.phase = if saving {
            Phase::Saving
        } else {
            Phase::Loading
        };
        let payload = if saving {
            let Some(plan) = s.reviewed_plan() else {
                s.phase = Phase::Ready;
                s.note = Some("Изменения витрин нужно проверить заново.");
                return;
            };
            s.confirmed = Default::default();
            Some((plan, s.confirmed.clone()))
        } else {
            None
        };
        let base = bound.then(|| s.base.clone());
        let media = if saving {
            let Some(sources) = s.media_sources(&|_, _| true) else {
                s.phase = Phase::Ready;
                s.note = Some("Выберите публикации Steam заново.");
                return;
            };
            sources
        } else {
            Default::default()
        };
        let job = service.spawn(request(session.clone(), base, media, payload));
        cx.spawn(async move |weak, cx| {
            let result = job.await.unwrap_or(Err(if saving {
                Error::Unconfirmed
            } else {
                Error::Unavailable
            }));
            let _ = weak.update(cx, |app, cx| {
                if !app.editor_open() || revision != app.editor_revision() {
                    return;
                }
                let active = session.matches(app);
                let s = &mut app.rt.decorations.editor.exhibits;
                if s.token != stamp {
                    return;
                }
                if !active {
                    *s = State {
                        note: Some(Error::Stale.message()),
                        token: token(),
                        ..Default::default()
                    };
                    cx.notify();
                    return;
                }
                s.token = token();
                if rechecking {
                    if s.finish_recheck(result) {
                        app.editor_saved(cx);
                    }
                    cx.notify();
                    return;
                }
                match result {
                    Ok((form, previews)) => {
                        let draft = if restoring {
                            let Some(previous) = s.restore_draft(&form) else {
                                s.phase = Phase::Reconcile;
                                s.note = Some("Порядок в Steam отличается от ожидаемого или уже совпадает с исходным. Ничего не отправлено. Сверьте места ниже.");
                                cx.notify();
                                return;
                            };
                            s.note = Some("Исходные места восстановлены в черновике. Проверьте порядок и подтвердите сохранение.");
                            previous
                        } else {form.clone()};
                        s.session = Some(session);
                        s.steps.clear();
                        s.confirmed = Default::default();
                        if !restoring {
                            s.choices.clear();
                            s.media_choices.clear();
                        }
                        s.draft = draft;
                        s.base = form;
                        s.previews = previews;
                        s.phase = s.base.loaded_phase();
                        if saving {
                            s.note = Some("Steam подтвердил изменения витрин.");
                            app.editor_saved(cx);
                        }
                    }
                    Err(error) if restoring => {
                        s.phase = Phase::Reconcile;
                        s.note = Some(error.message());
                    }
                    Err(error) => {
                        s.phase = match (saving, error) {
                            (true, Error::Unconfirmed) => Phase::Reconcile,
                            (true, _) => Phase::Ready,
                            _ => Phase::Offline,
                        };
                        s.note = Some(match (saving, error) {
                            (false, Error::Invalid) => "Не удалось прочитать все настройки витрин. Доступен только просмотр.",
                            (true, Error::Stale) => "Данные Steam изменились. Сбросьте черновик и обновите список витрин.",
                            _ => error.message(),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn example() -> String {
        let mut html = "<div id='showcases'>".to_string();
        for i in 0..3 {
            let selected = |n| if i == n { "selected" } else { "" };
            html += &format!(
                r#"
                <select id='showcase_{i}_select' name='profile_showcase[]'>
                  <option value='0' {}>Нет</option>
                  <option data-purchaseid='0' value='6' {}>Любимая игра</option>
                  <option value='6' data-purchaseid='94' {}>Игра &amp; ещё</option>
                  <option value='8' data-purchaseid='0'>Текст</option>
                  <option disabled value='9'>Группа</option>
                </select>
                <input type='hidden' id='showcase_{i}_purchaseid' name='profile_showcase_purchaseid[]'>"#,
                selected(2),
                selected(0),
                selected(1)
            );
        }
        html += r#"</div><div id='showcase_previews'>
          <div data-eshowcasetype='6' data-purchaseid='0'>
            <input type='hidden' name='rgShowcaseConfig[6][0][appid]' value='42'>
          </div>
          <div data-eshowcasetype='6' data-purchaseid='94'>
            <div class='showcase_style_select_ctn'>
              <select id='showcase_style_6_94' name='rgShowcaseStyle[6_94]'>
                <option value='1'>Обычный</option><option selected='selected' value='2'>Краткий</option>
              </select>
            </div>
            <input type='hidden' name='rgShowcaseConfig[6_94][0][appid]' value='11'>
          </div>
          <div data-eshowcasetype='8' data-purchaseid='0' class='profile_customization'>
            <div class='profile_customization_header'>Текст</div>
            <div class='profile_customization_block'>
              <div class='customtext_showcase'><div class='showcase_notes'>Предпросмотр</div></div>
            </div>
            <textarea name='rgShowcaseConfig[8][0][notes]'>  a &amp; &#x2014;&nbsp;б  </textarea>
            <input type='hidden' name='rgShowcaseConfig[8][0][next]' value='keep disabled &quot;words&quot;'>
            <input type='text' name='rgShowcaseConfig[8][0][title]' value='Текст' maxlength='40'>
          </div>
        </div>"#;
        html
    }

    #[test]
    fn styles_belong_to_one_specific_purchase_even_on_an_unrelated_save() {
        let html = example();
        let first = "<input type='hidden' name='rgShowcaseConfig[6]";
        let style = "<input type='hidden' name='rgShowcaseStyle[6]' value='0'>";
        let paired = html.replace(first, &format!("{style}{first}"));
        let (form, _) = Form::parse(&paired).unwrap();
        assert_eq!(form.style(Key(6, 94)).unwrap().0, "2");
        assert!(form
            .fields()
            .contains(&("rgShowcaseStyle[6]".into(), "0".into())));
        assert!(
            Form::parse(&paired.replace("rgShowcaseStyle[6]", "rgShowcaseStyle[6_0]")).is_some()
        );
        for bad in [
            html.replace("showcase_style_6_94", "showcase_style_6_0"),
            html.replace("rgShowcaseStyle[6_94]", "rgShowcaseStyle[6]"),
            html.replace("rgShowcaseStyle[6_94]", "rgShowcaseStyle[6_94][]"),
            html.replace("rgShowcaseStyle[6_94]", "rgShowcaseConfig[6_94][0][title]"),
            paired.replace("rgShowcaseStyle[6]", "rgShowcaseStyle[6_94]"),
            paired.replace(style, &format!("{style}{style}")),
            format!("{html}{style}"),
        ] {
            assert!(Form::parse(&bad).is_none());
        }
    }

    pub(super) fn ready() -> State {
        let (base, previews) = Form::parse(&example()).unwrap();
        State {
            phase: Phase::Ready,
            draft: base.clone(),
            base,
            previews,
            ..Default::default()
        }
    }

    #[test]
    fn purchases_move_with_their_own_configuration_and_style() {
        let mut s = ready();
        assert_eq!(s.draft.order, [Key(6, 0), Key(6, 94), Key(0, 0)]);
        assert!(!s.draft.choices(2).any(|(k, _)| k.0 == 6 || k.0 == 9));
        assert!(!s.draft.fields().iter().any(|(n, _)| n.contains("[8]")));
        s.edit(Action::Swap(1, 0));
        s.edit(Action::Style(Key(6, 94)));
        let fields = s.draft.fields();
        assert_eq!(fields[1].1, "94");
        assert_eq!(fields[2].1, "1");
        assert_eq!(fields[3].1, "11");
        assert_eq!(fields[6].1, "42");
        assert_eq!(verified(&s.base, &fields), Err(Error::Unconfirmed));
        assert_eq!(verified(&s.draft, &fields), Ok(()));
        s.edit(Action::Review);
        assert!(s.phase == Phase::Review);
        s.edit(Action::Swap(1, 0));
        assert_eq!(s.draft.fields(), fields);
        s.edit(Action::Back);
        s.edit(Action::Reset);
        assert!(!s.dirty());
    }

    #[test]
    fn empty_slot_accepts_only_offered_unused_choices_and_keeps_raw_text() {
        let mut s = ready();
        assert_eq!(s.previews[&Key(8, 0)].description, "Предпросмотр");
        s.edit(Action::Open(2));
        s.edit(Action::Select(2, Key(6, 94)));
        assert!(!s.dirty());
        s.edit(Action::Open(2));
        s.edit(Action::Select(2, Key(8, 0)));
        let fields = s.draft.fields();
        assert_eq!(fields[9].1, "  a & —\u{a0}б  ");
        assert_eq!(fields[10].1, "keep disabled \"words\"");
        s.edit(Action::Open(2));
        s.edit(Action::Select(2, Key(0, 0)));
        assert!(!s.dirty());
    }

    #[test]
    fn purchase_arrays_cannot_be_extended_or_replaced_by_other_controls() {
        let valid = example();
        for name in [
            "profile_showcase",
            "profile_showcase[1]",
            "profile_showcase_purchaseid",
            PURCHASE,
            "profile_showcase_purchaseid[0]",
            "profile_showcase_purchaseid[][]",
            SHORT_PURCHASE,
            "showcase_purchaseid[1]",
        ] {
            let extra = format!("<input type='hidden' name='{name}' value='94'>");
            for anchor in [
                "<div id='showcases'>",
                "<div data-eshowcasetype='6' data-purchaseid='94'>",
                "<div class='customtext_showcase'>",
            ] {
                let bad = valid.replace(anchor, &format!("{anchor}{extra}"));
                assert!(Form::parse(&bad).is_none(), "{name} in {anchor}");
            }
        }
    }

    #[test]
    fn explicit_purchase_controls_must_match_the_selected_row_on_every_read() {
        let input = "type='hidden' id='showcase_1_purchaseid'";
        let page = example();
        let valid = page.replace(input, &format!("{input} value='94'"));
        let (f, _) = Form::parse(&valid).unwrap();
        assert!(Form::parse_bound(&page, Some(&f)).unwrap().0 == f);
        for invalid in [
            page.replace(input, &format!("{input} value='0'")),
            page.replace(input, &format!("{input} value='094'")),
            page.replace(input, &format!("{input} value='invalid'")),
            page.replace(input, &format!("{input} readonly")),
            page.replace(input, &format!("{input} form='other'")),
            page.replace(input, "type='text' id='showcase_1_purchaseid'"),
            page.replace(
                "id='showcase_0_select'",
                "id='showcase_0_select' form='other'",
            ),
            page.replace(PURCHASE, "profile_showcase[other_purchase][]"),
            page.replacen(PURCHASE, SHORT_PURCHASE, 1),
            page.replace("value='0' ", "value='0' data-purchaseid='94' "),
        ] {
            assert!(Form::parse_bound(&invalid, Some(&f)).is_none());
        }
        for name in [PURCHASE, SHORT_PURCHASE] {
            let (mut form, _) = Form::parse(&valid.replace(PURCHASE, name)).unwrap();
            form.order.swap(0, 1);
            let fields = form.submission_fields().unwrap();
            let values = |field: &str| {
                fields
                    .iter()
                    .filter(|(n, _)| n == field)
                    .map(|(_, v)| v.as_str())
                    .collect::<Vec<_>>()
            };
            assert_eq!(values(SELECT), ["6", "6", "0"]);
            assert_eq!(values(name), ["94", "0", "0"]);
        }
    }

    #[test]
    fn incomplete_or_ambiguous_controls_cannot_be_submitted() {
        for invalid in [
            example().replace("data-purchaseid='94'", "data-purchaseid='0'"),
            example().replace("showcase_2_purchaseid", "other"),
            example().replace("data-eshowcasetype='6'", "data-eshowcasetype='7'"),
            example().replace("rgShowcaseConfig", "unrelated"),
            example().replace("value='0' ", "value='0' selected "),
            example().replace("&#x2014;", "&copy;"),
        ] {
            assert!(Form::parse(&invalid).is_none());
        }
        let mut s = ready();
        s.demo = true;
        s.edit(Action::Swap(0, 1));
        s.edit(Action::Review);
        assert!(s.dirty() && s.phase == Phase::Ready);
    }
}
