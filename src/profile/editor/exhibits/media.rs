//! Steam's ShowcasePublishedFilePicker changes just publishedfileid and
//! refreshes the form preview. Never invent a field from a thumbnail, JSON
//! position, or a guessed showcase level. Only the reviewed form can write.
use super::*;
use crate::profile::gallery::{self, Item, Kind, Page};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

fn kind(k: Key) -> Option<Kind> {
    match k.0 {
        7 => Some(Kind::Screenshots),
        13 | 22 => Some(Kind::Artwork),
        _ => None,
    }
}

fn number(s: &str) -> Option<u64> {
    let n: u64 = s.parse().ok()?;
    (s == n.to_string()).then_some(n)
}

fn identifier<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    v.as_u64()
        .or_else(|| number(v.as_str()?))
        .map(Some)
        .ok_or_else(|| serde::de::Error::custom("invalid Steam identifier"))
}

#[derive(Deserialize)]
struct Metadata {
    #[serde(deserialize_with = "identifier")]
    slot: Option<u64>,
    #[serde(default, deserialize_with = "identifier")]
    publishedfileid: Option<u64>,
    #[serde(default, deserialize_with = "identifier")]
    purchaseid: Option<u64>,
    #[serde(default, deserialize_with = "identifier")]
    customization_type: Option<u64>,
}

#[derive(Clone, PartialEq, Eq, Default)]
pub(super) struct Controls {
    ids: Vec<u64>,
    fields: Vec<usize>,
}

impl Controls {
    pub(super) fn parse(key: Key, mut body: &str, fields: &Fields) -> Option<Self> {
        let mut slots = BTreeMap::new();
        let mut prefix = None;
        let mut hidden = HashSet::new();
        for (index, (name, value)) in fields.iter().enumerate() {
            let Some(path) = name.strip_prefix("rgShowcaseConfig[") else {
                continue;
            };
            let Some((head, tail)) = path.split_once(']') else {
                return None;
            };
            if !matches!(head.split('_').next(), Some("7" | "13" | "22")) {
                continue;
            }
            // A common field or an inactive purchase must not overwrite
            // another purchase, including via an array or a scalar alias.
            if kind(key).is_none()
                || !(head == format!("{}_{}", key.0, key.1)
                    || (key.1 == 0 && head == key.0.to_string()))
                || prefix.replace(head).is_some_and(|s| s != head)
            {
                return None;
            }
            let (slot, leaf) = tail
                .strip_prefix('[')?
                .strip_suffix(']')?
                .split_once("][")?;
            let slot = usize::try_from(number(slot)?).ok()?;
            if leaf.is_empty() || leaf.contains(['[', ']']) {
                return None;
            }
            if leaf != "publishedfileid" {
                continue;
            }
            let id = if value.is_empty() { 0 } else { number(value)? };
            if slot >= if key.0 == 22 { 1 } else { 12 }
                || slots.insert(slot, (index, id)).is_some()
                || !hidden.insert(name.as_str())
            {
                return None;
            }
        }
        let mut result = Self::default();
        if slots.is_empty() {
            return Some(result);
        }
        for (slot, (index, id)) in slots {
            if slot != result.ids.len() || (id != 0 && result.ids.contains(&id)) {
                return None;
            }
            result.ids.push(id);
            result.fields.push(index);
        }
        let mut seen = HashSet::new();
        while let Some(t) = next_tag(&mut body) {
            if t.attr("data-eshowcasetype").is_some() {
                return None;
            }
            if let Some(name) = t.attr("name").filter(|s| s.ends_with("[publishedfileid]")) {
                if !hidden.remove(name)
                    || tag_name(&t) != "input"
                    || t.attr("type") != Some("hidden")
                    || ["readonly", "disabled", "form"].iter().any(|a| flag(&t, a))
                {
                    return None;
                }
            }
            if let Some(raw) = t.attr("data-slotjson").filter(|s| !s.is_empty()) {
                if raw.len() > 4096 {
                    return None;
                }
                let m: Metadata = serde_json::from_str(&value(raw)?).ok()?;
                let slot = usize::try_from(m.slot?).ok()?;
                if !seen.insert(slot)
                    || result.ids.get(slot) != Some(&m.publishedfileid.unwrap_or_default())
                    || m.purchaseid.is_some_and(|id| id != key.1)
                    || m.customization_type
                        .is_some_and(|id| id != u64::from(key.0))
                {
                    return None;
                }
            }
        }
        hidden.is_empty().then_some(result)
    }

    // Called only on a comparison copy after matching the same purchase.
    // Before sending, the editor still requires an exact match to the base.
    pub(super) fn normalize_empty_fields(&self, fields: &mut Fields, actual: &Config) {
        if self != &actual.media {
            return;
        }
        for (&id, &index) in self.ids.iter().zip(&self.fields) {
            if id != 0 {
                continue;
            }
            if let (Some((name, value)), Some((received, spelling))) =
                (fields.get_mut(index), actual.fields.get(index))
            {
                if name.as_str() == received.as_str()
                    && matches!(value.as_str(), "" | "0")
                    && matches!(spelling.as_str(), "" | "0")
                {
                    value.clone_from(spelling);
                }
            }
        }
    }
}

impl Form {
    pub fn media(&self, key: Key) -> Option<&[u64]> {
        let ids = &self.configs.get(&key)?.media.ids;
        (!ids.is_empty()).then_some(ids)
    }

    pub fn media_available(&self, key: Key, slot: usize, id: u64) -> bool {
        self.order.contains(&key)
            && self.media(key).is_some_and(|ids| {
                slot < ids.len() && (id == 0 || ids[slot] == id || !ids.contains(&id))
            })
    }
}

const PART: usize = 8;

pub struct Picker {
    pub key: Key,
    pub slot: usize,
    pub page: u32,
    pub loading: bool,
    pub error: Option<&'static str>,
    pub items: Vec<Item>,
    pub more: bool,
    current: u64,
    part: usize,
}

impl Picker {
    fn open(form: &Form, key: Key, slot: usize) -> Option<Self> {
        if !form.order.contains(&key) {
            return None;
        }
        Some(Self {
            key,
            slot,
            current: *form.media(key)?.get(slot)?,
            page: 1,
            part: 0,
            loading: true,
            error: None,
            items: Vec::new(),
            more: false,
        })
    }

    pub fn can_clear(&self) -> bool {
        self.current != 0
    }

    pub fn visible(&self) -> &[Item] {
        let start = (self.part * PART).min(self.items.len());
        &self.items[start..(start + PART).min(self.items.len())]
    }

    pub fn number(&self) -> usize {
        self.part + 1
    }

    pub fn parts(&self) -> usize {
        self.items.len().div_ceil(PART).max(1)
    }

    pub fn can_step(&self, next: bool) -> bool {
        !self.loading
            && if next {
                self.number() < self.parts() || (self.more && self.page < gallery::MAX_PAGE)
            } else {
                self.part > 0 || self.page > 1
            }
    }

    fn step(&mut self, next: bool) {
        if !self.can_step(next) {
            return;
        }
        if next && self.number() < self.parts() {
            self.part += 1;
        } else if !next && self.part > 0 {
            self.part -= 1;
        } else {
            self.page = if next { self.page + 1 } else { self.page - 1 };
            // Returning from another Steam page opens its last visible part.
            self.part = if next { 0 } else { gallery::PAGE_SIZE / PART };
            self.items.clear();
            self.loading = true;
            self.error = None;
            self.more = false;
        }
    }
}

pub(super) struct Selection {
    item: Item,
    page: u32,
}

#[derive(Clone)]
pub(super) struct Source {
    id: u64,
    app: Option<u32>,
    game: String,
    path: String,
}

fn ugc_path(item: &Item) -> Option<&str> {
    let (host, path) = showcases::media_source(&item.thumbnail)?;
    if host != "images.steamusercontent.com" || !path.starts_with("/ugc/") {
        return None;
    }
    Some(path.split_once('?').map_or(path, |(p, _)| p))
}

pub(super) type Sources = HashMap<(Kind, u32), Vec<Source>>;

impl State {
    pub fn media_changed(&self, k: Key, slot: usize) -> bool {
        self.base.media(k).and_then(|v| v.get(slot))
            != self.draft.media(k).and_then(|v| v.get(slot))
    }

    pub fn media_selection(&self, k: Key, slot: usize) -> Option<&Item> {
        let selected = self.media_choices.get(&(k, slot))?;
        (selected.item.id == *self.draft.media(k)?.get(slot)?).then_some(&selected.item)
    }

    pub(super) fn edit_media(&mut self, action: Action, old: Option<Picker>) {
        if let Action::Media(key, slot) = action {
            if !old.is_some_and(|p| p.key == key && p.slot == slot) {
                self.media = Picker::open(&self.draft, key, slot);
            }
            return;
        }
        let Some(mut page) = old else { return };
        let (key, slot) = (page.key, page.slot);
        match action {
            Action::MediaPage(next) => page.step(next),
            Action::RetryMedia if page.error.take().is_some() => page.loading = true,
            Action::ClearMedia if page.can_clear() => {
                self.assign_media(key, slot, 0);
                return;
            }
            Action::ChooseMedia(id) if !page.loading && page.error.is_none() && id != 0 => {
                if let Some(item) = page.visible().iter().find(|p| p.id == id) {
                    if self.assign_media(key, slot, id) {
                        self.media_choices.insert(
                            (key, slot),
                            Selection {
                                item: item.clone(),
                                page: page.page,
                            },
                        );
                        return;
                    }
                }
            }
            _ => {}
        }
        self.media = Some(page);
    }

    fn assign_media(&mut self, key: Key, slot: usize, id: u64) -> bool {
        if !self.draft.media_available(key, slot, id) {
            return false;
        }
        let Some(config) = self.draft.configs.get_mut(&key) else {
            return false;
        };
        let field = config.media.fields[slot];
        let original = &self.base.configs[&key];
        let spelling = if original.media.ids[slot] == id {
            original.fields[field].1.clone()
        } else if id != 0 {
            id.to_string()
        } else {
            // Preserve a server-provided empty spelling when available.
            original
                .media
                .ids
                .iter()
                .position(|&n| n == 0)
                .map(|pos| original.fields[original.media.fields[pos]].1.clone())
                .unwrap_or_default()
        };
        config.fields[field].1 = spelling;
        config.media.ids[slot] = id;
        true
    }

    fn finish_media(&mut self, stamp: u64, result: Result<Page, &'static str>) -> bool {
        if self.token != stamp || self.phase != Phase::Ready {
            return false;
        }
        let Some(p) = self.media.as_mut().filter(|p| p.loading) else {
            return false;
        };
        p.loading = false;
        match result {
            Ok(page) => {
                p.items = page.items;
                p.more = page.more;
                if let Some(slots) = self.draft.media(p.key) {
                    for (slot, id) in slots.iter().enumerate() {
                        // A refresh must not silently change a selection the
                        // owner already made, even when the file ID matches.
                        if self
                            .media_choices
                            .get(&(p.key, slot))
                            .is_some_and(|s| s.item.id == *id)
                        {
                            continue;
                        }
                        if let Some(item) = p.items.iter().find(|i| i.id == *id) {
                            self.media_choices.insert(
                                (p.key, slot),
                                Selection {
                                    item: item.clone(),
                                    page: p.page,
                                },
                            );
                        }
                    }
                }
            }
            Err(error) => p.error = Some(error),
        }
        p.part = p.part.min(p.parts() - 1);
        self.token = token();
        true
    }

    pub(super) fn media_sources(&self, allowed: &dyn Fn(u32, &str) -> bool) -> Option<Sources> {
        let mut sources = Sources::new();
        for &k in &self.draft.order {
            let Some(ids) = self.draft.media(k) else {
                continue;
            };
            for (slot, &id) in ids.iter().enumerate() {
                if id == 0 || !self.media_changed(k, slot) {
                    continue;
                }
                let selected = self.media_choices.get(&(k, slot))?;
                if selected.item.id != id
                    || !allowed(selected.item.app.unwrap_or_default(), &selected.item.game)
                {
                    return None;
                }
                #[cfg(any(test, feature = "previews"))]
                if self.demo && selected.item.thumbnail.is_empty() {
                    // Demo thumbnails come from embedded assets, never Steam.
                    continue;
                }
                sources
                    .entry((kind(k)?, selected.page))
                    .or_default()
                    .push(Source {
                        id,
                        app: selected.item.app,
                        game: selected.item.game.clone(),
                        path: ugc_path(&selected.item)?.to_owned(),
                    });
            }
        }
        Some(sources)
    }
}

// Recheck only newly selected publications, once per public Steam page.
// The signed-in form is then reread and compared before the existing save.
fn verify_pages(
    sources: Sources,
    load: impl Fn(Kind, u32) -> Result<Page, &'static str>,
) -> Result<(), Error> {
    for ((album, page), expected) in sources {
        let visible = load(album, page).map_err(|_| Error::Unavailable)?;
        if !expected.iter().all(|source| {
            visible.items.iter().any(|item| {
                item.id == source.id
                    && item.app == source.app
                    && item.game == source.game
                    && ugc_path(item) == Some(source.path.as_str())
            })
        }) {
            return Err(Error::Stale);
        }
    }
    Ok(())
}

pub(super) async fn verify(owner: u64, sources: Sources) -> Result<(), Error> {
    if sources.is_empty() {
        return Ok(());
    }
    tokio::task::spawn_blocking(move || {
        verify_pages(sources, |album, page| gallery::load(owner, album, page))
    })
    .await
    .map_err(|_| Error::Unavailable)?
}

impl Launcher {
    pub(super) fn exhibit_media_current(&self, action: Action) -> bool {
        let s = &self.rt.decorations.editor.exhibits;
        let allowed = self.profile_game_filter();
        if let Action::ChooseMedia(id) = action {
            return s.media.as_ref().is_some_and(|p| {
                id != 0
                    && !p.loading
                    && p.error.is_none()
                    && s.draft.media_available(p.key, p.slot, id)
                    && p.visible()
                        .iter()
                        .any(|v| v.id == id && allowed(v.app.unwrap_or_default(), &v.game))
            });
        }
        s.media_sources(&allowed).is_some()
    }

    pub(super) fn load_exhibit_media(&mut self, cx: &mut Cx) {
        let s = &mut self.rt.decorations.editor.exhibits;
        let Some(p) = s.media.as_ref().filter(|p| p.loading) else {
            return;
        };
        let Some(album) = kind(p.key) else { return };
        let (page, stamp) = (p.page, s.token);
        if s.demo || cfg!(any(test, feature = "previews")) {
            s.finish_media(stamp, Ok(sample_page(album)));
            return;
        }
        let Some(session) = s.session.clone() else {
            s.finish_media(stamp, Err(Error::Unavailable.message()));
            return;
        };
        let owner = session.owner();
        let job = cx
            .background_executor()
            .spawn(async move { gallery::load(owner, album, page) });
        cx.spawn(async move |weak, cx| {
            let mut result = job.await;
            let _ = weak.update(cx, |app, cx| {
                if app.rt.decorations.editor.exhibits.token != stamp {
                    return;
                }
                if !session.matches(app) {
                    app.rt.decorations.editor.exhibits = State {
                        note: Some(Error::Stale.message()),
                        token: token(),
                        ..Default::default()
                    };
                    cx.notify();
                    return;
                }
                if let Ok(page) = &mut result {
                    let allowed = app.profile_game_filter();
                    page.items
                        .retain(|i| allowed(i.app.unwrap_or_default(), &i.game));
                }
                if app
                    .rt
                    .decorations
                    .editor
                    .exhibits
                    .finish_media(stamp, result)
                {
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

// Local fixtures never flow into request_exhibits.
pub(super) fn sample(form: &mut Form) {
    for key in [Key(7, 0), Key(13, 0), Key(22, 0)] {
        let config = form.configs.get_mut(&key).unwrap();
        let count = if key.0 == 22 { 1 } else { 4 };
        for (slot, &id) in [101, 102, 0, 0].iter().take(count).enumerate() {
            config.media.fields.push(config.fields.len());
            config.media.ids.push(id);
            config.fields.push((
                format!("rgShowcaseConfig[{}_0][{slot}][publishedfileid]", key.0),
                if id == 0 {
                    String::new()
                } else {
                    id.to_string()
                },
            ));
        }
    }
}

fn sample_page(album: Kind) -> Page {
    let category = match album {
        Kind::Screenshots => "Скриншот",
        Kind::Artwork => "Иллюстрация",
    };
    let games = [
        (1091500, "Cyberpunk 2077"),
        (2073850, "THE FINALS"),
        (1174180, "Red Dead Redemption 2"),
        (1145360, "Hades"),
    ];
    let items = games
        .into_iter()
        .cycle()
        .take(10)
        .enumerate()
        .map(|(i, (app, game))| Item {
            id: 101 + i as u64,
            title: format!("{category} {}", i + 1),
            game: game.to_owned(),
            app: Some(app),
            ..Default::default()
        })
        .collect();
    Page { items, more: false }
}

#[cfg(feature = "previews")]
impl State {
    pub(super) fn preview_media(&mut self) -> bool {
        let Ok(mode) = std::env::var("DASH_PREVIEW_MEDIA") else {
            return false;
        };
        if !matches!(mode.as_str(), "picker" | "selected" | "review") {
            return false;
        }
        self.base.order.swap(0, 1);
        self.draft = self.base.clone();
        self.edit(Action::Media(Key(7, 0), 2));
        self.finish_media(self.token, Ok(sample_page(Kind::Screenshots)));
        if mode != "picker" {
            self.edit(Action::ChooseMedia(104));
            if mode == "review" && self.review_steps() {
                self.phase = Phase::Review;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example(ty: u32) -> String {
        let mut html = String::new();
        for (i, purchase) in [0, 94].into_iter().enumerate() {
            let selected = |id| if purchase == id { "selected" } else { "" };
            html += &format!(
                "<select id='showcase_{i}_select' name='profile_showcase[]'>
                  <option value='{ty}' data-purchaseid='0' {}>Первая</option>
                  <option value='{ty}' data-purchaseid='94' {}>Вторая</option>
                 </select><input id='showcase_{i}_purchaseid' name='profile_showcase_purchaseid[]'
                    type='hidden' value='{purchase}'>",
                selected(0),
                selected(94)
            );
        }
        for (purchase, id) in [(0, "101"), (94, "9007199254740993")] {
            let name = format!("rgShowcaseConfig[{ty}_{purchase}]");
            html += &format!(
                r#"<div data-eshowcasetype='{ty}' data-purchaseid='{purchase}'>
                 <div data-slotjson='{{"slot":0,"purchaseid":"{purchase}","customization_type":{ty},"publishedfileid":"{id}"}}'></div>
                 <input type='hidden' name='{name}[0][next]' value='keep &amp; keep'>"#
            );
            if ty != 22 {
                html +=
                    &format!("<input type='hidden' name='{name}[1][publishedfileid]' value=''>");
            }
            html += &format!(
                "<input type='hidden' name='{name}[0][publishedfileid]' value='{id}'></div>"
            );
        }
        html
    }

    fn ready(ty: u32) -> State {
        let (base, previews) = Form::parse(&example(ty)).unwrap();
        State {
            phase: Phase::Ready,
            draft: base.clone(),
            base,
            previews,
            ..Default::default()
        }
    }

    fn public_page(album: Kind) -> Page {
        let mut page = sample_page(album);
        for item in &mut page.items {
            item.thumbnail = format!(
                "https://images.steamusercontent.com/ugc/{}/0123456789ABCDEF0123456789ABCDEF01234567/?imw=160",
                item.id
            );
        }
        page
    }

    #[test]
    fn explicit_select_slot_cannot_redirect_a_purchase() {
        let html = example(7);
        let tagged = |first: &str, second: &str| {
            html.replace(
                "id='showcase_0_select'",
                &format!("id='showcase_0_select' data-slot='{first}'"),
            )
            .replace(
                "id='showcase_1_select'",
                &format!("id='showcase_1_select' data-slot='{second}'"),
            )
        };
        let initial = Form::parse(&tagged("0", "1")).unwrap().0;
        assert_eq!(initial.order, [Key(7, 0), Key(7, 94)]);
        for invalid in [
            tagged("1", "0"),
            tagged("0", ""),
            tagged("00", "1"),
            tagged("0", "1").replace("data-slot='1'", "data-slot"),
        ] {
            assert!(Form::parse(&invalid).is_none());
            assert!(Form::parse_bound(&invalid, Some(&initial)).is_none());
        }
    }

    #[test]
    fn post_save_recognizes_only_the_same_bound_empty_media_control() {
        let mut s = ready(7);
        let key = Key(7, 94);
        s.edit(Action::Media(key, 0));
        s.edit(Action::ClearMedia);
        let changed = example(7).replace("9007199254740993", "0");
        let actual = Form::parse_bound(&changed, Some(&s.draft)).unwrap().0;
        assert!(actual != s.draft); // preflight comparison stays strict
        assert!(actual.corresponds(&s.draft) && s.draft.corresponds(&actual));
        assert!(!actual.corresponds(&s.base));
        for different in [
            changed.replace("keep &amp; keep", "0"),
            changed
                .replace("value='101'", "value='111'")
                .replace("\"101\"", "\"111\""),
            changed.replace("rgShowcaseConfig[7_0]", "rgShowcaseConfig[7]"),
        ] {
            let other = Form::parse(&different).unwrap().0;
            assert!(!other.corresponds(&s.draft));
        }
        let mut inactive = actual.clone();
        inactive.order[1] = Key(0, 0);
        let mut expected = s.draft.clone();
        expected.order[1] = Key(0, 0);
        assert!(!inactive.corresponds(&expected));
    }

    #[test]
    fn file_id_alone_cannot_confirm_a_different_game_or_ugc_image() {
        let mut s = ready(13);
        let key = Key(13, 94);
        s.edit(Action::Media(key, 0));
        let mut page = public_page(Kind::Artwork);
        assert!(s.finish_media(s.token, Ok(page.clone())));
        s.edit(Action::ChooseMedia(104));
        let sources = s.media_sources(&|_, _| true).unwrap();
        let check = |page: &Page| verify_pages(sources.clone(), |_, _| Ok(page.clone()));
        page.items[3].thumbnail = page.items[3]
            .thumbnail
            .replace("imw=160", "imw=300&imh=220");
        assert_eq!(check(&page), Ok(()));
        let mut wrong_game = page.clone();
        wrong_game.items[3].app = None;
        assert_eq!(check(&wrong_game), Err(Error::Stale));
        wrong_game.items[3].app = Some(42);
        assert_eq!(check(&wrong_game), Err(Error::Stale));
        let mut renamed = page.clone();
        renamed.items[3].game = "Скрытая игра".into();
        assert_eq!(check(&renamed), Err(Error::Stale));
        page.items[3].thumbnail = page.items[3].thumbnail.replace("/104/", "/666/");
        assert_eq!(check(&page), Err(Error::Stale));
        s.edit(Action::Media(key, 0));
        assert!(s.finish_media(s.token, Ok(page.clone())));
        let refreshed = s.media_sources(&|_, _| true).unwrap();
        assert_eq!(
            verify_pages(refreshed, |_, _| Ok(page.clone())),
            Err(Error::Stale)
        );
    }

    #[test]
    fn media_purchase_keeps_hidden_names_order_and_opaque_fields_through_review() {
        for ty in [7, 13, 22] {
            let mut s = ready(ty);
            let key = Key(ty, 94);
            let other = Key(ty, 0);
            let album = kind(key).unwrap();
            assert_eq!(s.draft.media(key).unwrap()[0], 9_007_199_254_740_993);
            let mut expected = s.base.fields();
            s.edit(Action::Media(key, 0));
            assert!(s.finish_media(s.token, Ok(public_page(album))));
            s.edit(Action::ChooseMedia(104));
            assert!(s.media_changed(key, 0));
            assert_eq!(s.media_selection(key, 0).unwrap().id, 104);
            assert_eq!(s.draft.media(other).unwrap()[0], 101);
            let field = format!("rgShowcaseConfig[{ty}_94][0][publishedfileid]");
            expected.iter_mut().find(|r| r.0 == field).unwrap().1 = "104".into();
            assert_eq!(s.draft.submission_fields().unwrap(), expected);
            assert!(s.media_sources(&|_, _| false).is_none());
            let sources = s.media_sources(&|_, _| true).unwrap();
            assert_eq!(sources[&(album, 1)][0].id, 104);
            assert_eq!(
                verify_pages(sources.clone(), |_, _| Ok(Page::default())),
                Err(Error::Stale)
            );
            assert!(verify_pages(sources, |a, _| Ok(public_page(a))).is_ok());
            s.edit(Action::Review);
            assert!(s.phase == Phase::Review && s.steps == [Step::Form]);
            assert!(s.reviewed_plan().is_some());
            let reread = example(ty).replace("9007199254740993", "104");
            let current = Form::parse_bound(&reread, Some(&s.draft)).unwrap().0;
            assert!(current == s.draft);
            s.edit(Action::Back);
            s.edit(Action::Swap(0, 1));
            assert_eq!(s.draft.order[0], key);
            assert_eq!(s.draft.media(key).unwrap()[0], 104);
            s.edit(Action::Media(key, 0));
            s.edit(Action::ClearMedia);
            assert_eq!(s.draft.media(key).unwrap()[0], 0);
            assert!(s.media_selection(key, 0).is_none());
            assert!(s.review_steps());
            s.edit(Action::Reset);
            assert!(!s.dirty() && s.media_choices.is_empty());
        }
    }

    #[test]
    fn recheck_keeps_an_unconfirmed_media_draft_on_failure_conflict_and_unchanged_steam() {
        let mut s = ready(7);
        let key = Key(7, 94);
        s.edit(Action::Media(key, 0));
        assert!(s.finish_media(s.token, Ok(public_page(Kind::Screenshots))));
        s.edit(Action::ChooseMedia(104));
        s.edit(Action::Review);
        assert_eq!(s.steps, [Step::Form]);
        let draft = s.draft.clone();
        let base = s.base.clone();
        let mut conflict = draft.clone();
        conflict.configs.get_mut(&key).unwrap().fields[0].1 = "another edit".into();
        for result in [
            Err(Error::Unavailable),
            Err(Error::Invalid),
            Ok((conflict, Previews::new())),
        ] {
            s.phase = Phase::Loading;
            assert!(!s.finish_recheck(result));
            assert!(s.phase == Phase::Reconcile && s.note.is_some());
            assert!(s.draft == draft && s.base == base && s.dirty());
            assert_eq!(s.steps, [Step::Form]);
            assert_eq!(s.media_selection(key, 0).unwrap().id, 104);
        }
        s.phase = Phase::Loading;
        assert!(!s.finish_recheck(Ok((base.clone(), Previews::new()))));
        assert!(s.phase == Phase::Ready && s.steps.is_empty());
        assert!(s.base == base && s.draft == draft && s.dirty());
        assert_eq!(s.media_selection(key, 0).unwrap().id, 104);
        assert!(s.media_sources(&|_, _| true).is_some());
        // A later review may be confirmed by an exact reread after a lost reply.
        s.edit(Action::Review);
        assert!(s.phase == Phase::Review);
        s.phase = Phase::Loading;
        assert!(s.finish_recheck(Ok((draft.clone(), Previews::new()))));
        assert!(s.phase == Phase::Ready && !s.dirty() && s.steps.is_empty());
        assert!(s.base == draft && s.draft == draft);
    }

    #[test]
    fn malformed_or_aliased_media_controls_never_become_writable() {
        let page = example(7);
        let name = "rgShowcaseConfig[7_94][0][publishedfileid]";
        for bad in [
            page.replace(name, "rgShowcaseConfig[7_0][0][publishedfileid]"),
            page.replace(name, "rgShowcaseConfig[7_94][0][publishedfileid][]"),
            page.replace(name, "rgShowcaseConfig[7_94][12][publishedfileid]"),
            page.replace(name, "rgShowcaseConfig[7_94][1][publishedfileid]"),
            page.replace(name, "rgShowcaseConfig[7][0][publishedfileid]"),
            page.replace("9007199254740993", "18446744073709551616"),
            page.replace("value='9007199254740993'", "value='222'"),
            page.replace("\"purchaseid\":\"94\"", "\"purchaseid\":null"),
            page.replace("\"customization_type\":7", "\"customization_type\":13"),
            page.replace(
                &format!("name='{name}'"),
                &format!("readonly name='{name}'"),
            ),
            format!("<input type='hidden' name='{name}' value='1'>{page}"),
        ] {
            assert!(Form::parse(&bad).is_none());
        }
        let json_only = page.replace("publishedfileid]'", "nextfile]'");
        assert!(Form::parse(&json_only)
            .unwrap()
            .0
            .media(Key(7, 0))
            .is_none());
    }

    #[test]
    fn picker_rejects_late_pages_duplicates_and_offscreen_choices() {
        let mut s = ready(7);
        let key = Key(7, 0);
        s.edit(Action::Media(key, 1));
        let stale = s.token;
        s.edit(Action::Media(key, 1));
        s.edit(Action::Media(key, 1));
        assert!(!s.finish_media(stale, Ok(sample_page(Kind::Screenshots))));
        let mut page = sample_page(Kind::Screenshots);
        page.more = true;
        assert!(s.finish_media(s.token, Ok(page.clone())));
        assert!(!s.draft.media_available(key, 1, 101));
        for id in [0, 101, 110, 999] {
            s.edit(Action::ChooseMedia(id));
            assert!(!s.dirty());
        }
        s.edit(Action::MediaPage(true));
        assert_eq!(s.media.as_ref().unwrap().visible().len(), 2);
        s.edit(Action::MediaPage(true));
        assert_eq!(s.media.as_ref().unwrap().page, 2);
        assert!(s.finish_media(s.token, Err("offline")));
        s.edit(Action::RetryMedia);
        assert!(s.finish_media(s.token, Ok(Page::default())));
        s.edit(Action::MediaPage(false));
        assert!(s.finish_media(s.token, Ok(page)));
        assert_eq!(s.media.as_ref().unwrap().number(), 2);
        s.edit(Action::ChooseMedia(110));
        assert_eq!(s.draft.media(key).unwrap(), [101, 110]);
        s.edit(Action::Media(key, 1));
        s.edit(Action::ClearMedia);
        assert!(!s.dirty() && s.draft == s.base);
    }
}
