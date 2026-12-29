//! A Game Collector belongs to a single Steam showcase purchase. Sites with
//! server-rendered fields submit those names; slot-only previews use Valve's
//! SetShowcaseGame operation. Never infer a slot from an image or its order.
use super::*;
use serde::Deserialize;

#[cfg(test)]
mod tests;

#[derive(Clone, PartialEq, Eq, Default)]
pub(super) struct Collector {
    apps: Vec<u32>,
    // Empty when a preview exposes only data-slotjson.
    fields: Vec<usize>,
    // Extra blank JSON markers are never offered as editable places.
    unbound: usize,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Number {
    Int(u64),
    Text(String),
}

impl Number {
    fn get(self) -> Option<u64> {
        match self {
            Self::Int(n) => Some(n),
            Self::Text(s) => s.parse::<u64>().ok().filter(|n| n.to_string() == s),
        }
    }
}

#[derive(Deserialize)]
struct Metadata {
    slot: Number,
    appid: Number,
    #[serde(default, deserialize_with = "present_number")]
    purchaseid: Option<Number>,
    #[serde(default, deserialize_with = "present_number")]
    customization_type: Option<Number>,
}

// A binding may be absent, but a present null is not a valid identifier.
fn present_number<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Number>, D::Error> {
    Number::deserialize(d).map(Some)
}

fn prefix(k: Key) -> String {
    format!("rgShowcaseConfig[2_{}]", k.1)
}

// Both spelling variants address one base showcase. Mixing them in the
// same purchase, or accepting another occurrence in the form, is ambiguous.
fn control<'a>(name: &'a str, k: Key, full: &str) -> Option<(&'a str, bool)> {
    if let Some(tail) = name.strip_prefix(full) {
        return Some((tail, false));
    }
    (k.1 == 0)
        .then(|| name.strip_prefix("rgShowcaseConfig[2]"))
        .flatten()
        .map(|tail| (tail, true))
}

impl Collector {
    pub(super) fn parse(
        mut body: &str,
        k: Key,
        fields: &Fields,
        prior: Option<&Self>,
    ) -> Option<Self> {
        let mut metadata = BTreeMap::new();
        let mut blanks = 0;
        let mut controls = Self::default();
        let mut shortened = None;
        let full = prefix(k);
        while let Some(t) = next_tag(&mut body) {
            if t.attr("data-eshowcasetype").is_some() {
                return None;
            }
            let json = t.attr("data-slotjson");
            if json == Some("") {
                blanks += 1;
            }
            if let Some(raw) = json.filter(|s| !s.is_empty()) {
                if raw.len() > 4096 {
                    return None;
                }
                let meta: Metadata = serde_json::from_str(&value(raw)?).ok()?;
                let slot = usize::try_from(meta.slot.get()?).ok()?;
                if slot >= 12
                    || meta.purchaseid.is_some_and(|id| id.get() != Some(k.1))
                    || meta
                        .customization_type
                        .is_some_and(|id| id.get() != Some(2))
                {
                    return None;
                }
                let app = u32::try_from(meta.appid.get()?).ok()?;
                if metadata.insert(slot, app).is_some() {
                    return None;
                }
            }
            let Some(name) = t.attr("name").filter(|n| n.ends_with("[appid]")) else {
                continue;
            };
            let (tail, short) = control(name, k, &full)?;
            if tag_name(&t) != "input"
                || t.attr("type") != Some("hidden")
                || ["readonly", "disabled"].iter().any(|a| flag(&t, a))
                || t.attr("form").is_some()
                || shortened.replace(short).is_some_and(|old| old != short)
                || controls.apps.len() >= 12
                || tail != format!("[{}][appid]", controls.apps.len())
            {
                return None;
            }
            let index = fields.iter().position(|(n, _)| n == name)?;
            let id = &fields[index].1;
            let app = if id.is_empty() {
                0
            } else {
                id.parse::<u32>().ok().filter(|n| n.to_string() == *id)?
            };
            controls.apps.push(app);
            controls.fields.push(index);
        }
        // Steam's ShowcaseGatherSlots skips blank attributes. Only a previous
        // complete binding for this purchase can give them meaning. Require
        // one marker per known slot and every remaining ID to be explicit.
        // Never derive an index from the position of an HTML element.
        if controls.fields.is_empty() {
            if metadata.len() + blanks > 12 {
                return None;
            }
            controls.unbound = blanks;
            if let Some(bound) = prior.filter(|c| !c.apps.is_empty() && c.fields.is_empty()) {
                if bound.apps.len() + bound.unbound != metadata.len() + blanks
                    || bound.unbound > blanks
                {
                    return None;
                }
                controls.unbound = bound.unbound;
                for slot in 0..bound.apps.len() {
                    metadata.entry(slot).or_insert(0);
                }
                if metadata.len() != bound.apps.len() {
                    return None;
                }
            }
        }
        for (slot, app) in metadata {
            if controls.fields.is_empty() && slot == controls.apps.len() {
                controls.apps.push(app);
            } else if controls.apps.get(slot) != Some(&app) {
                return None;
            }
        }
        if controls.apps.is_empty()
            || controls
                .apps
                .iter()
                .enumerate()
                .any(|(i, app)| *app != 0 && controls.apps[..i].contains(app))
        {
            return None;
        }
        Some(controls)
    }

    pub(super) fn demo() -> Self {
        Self {
            apps: vec![1091500, 367520, 1174180, 0],
            fields: vec![],
            unbound: 0,
        }
    }
}

impl Form {
    // The global showcase endpoint also receives untouched fields. Disabling
    // a picker alone would still post a duplicate or foreign appid whenever
    // the user edited a different showcase. Validate every possible sender,
    // including inactive purchases and common inputs, before enabling edits.
    fn game_fields_safe(&self) -> bool {
        self.configs
            .iter()
            .map(|(k, c)| (*k, c))
            .chain(std::iter::once((Key(0, 0), &self.common)))
            .all(|(key, c)| {
                c.fields.iter().enumerate().all(|(index, (name, _))| {
                    if let Some(path) = name.strip_prefix("rgShowcaseConfig") {
                        // A scalar or an array-valued alias can replace a
                        // nested appid even if the literal name is different.
                        if path.is_empty() || path.starts_with("[]") {
                            return false;
                        }
                        if path.starts_with("[2]") || path.starts_with("[2_") {
                            return key.0 == 2 && c.collection.fields.contains(&index);
                        }
                        if path.starts_with("[6]") || path.starts_with("[6_") {
                            return key.0 == 6
                                && c.game == Some(index)
                                && self.favorite(key).is_some();
                        }
                    }
                    !matches!(key.0, 2 | 6) || !name.ends_with("[appid]")
                })
            })
    }

    pub(super) fn submission_fields(&self) -> Result<Fields, Error> {
        if !self.valid() || !self.game_fields_safe() {
            return Err(Error::Invalid);
        }
        Ok(self.fields())
    }

    pub(super) fn loaded_phase(&self) -> Phase {
        if self.game_fields_safe() {
            Phase::Ready
        } else {
            Phase::ReadOnly
        }
    }

    pub(super) fn check_collectors(&mut self) {
        // Scan once when parsing, never per frame. A common control or a
        // different showcase must not submit data for this purchase.
        for k in self
            .configs
            .keys()
            .filter(|k| k.0 == 2)
            .copied()
            .collect::<Vec<_>>()
        {
            let full = prefix(k);
            let conflict = self
                .configs
                .iter()
                .map(|(key, c)| (*key, c))
                .chain(std::iter::once((Key(0, 0), &self.common)))
                .any(|(key, c)| {
                    key != k
                        && c.fields
                            .iter()
                            .any(|(n, _)| n.ends_with("[appid]") && control(n, k, &full).is_some())
                });
            if conflict {
                self.configs.get_mut(&k).unwrap().collection = Collector::default();
            }
        }
    }

    pub fn collection(&self, k: Key) -> Option<&[u32]> {
        let c = &self.configs.get(&k)?.collection;
        (k.0 == 2 && !c.apps.is_empty()).then_some(c.apps.as_slice())
    }

    pub fn selected_app(&self, k: Key, slot: usize) -> Option<u32> {
        match k.0 {
            2 => self.collection(k)?.get(slot).copied(),
            6 if slot == 0 => self.favorite(k),
            _ => None,
        }
    }

    pub(super) fn assign(&mut self, k: Key, slot: usize, app: u32) -> bool {
        if (k.0 != 2 && app == 0)
            || !self.order.contains(&k)
            || self.selected_app(k, slot).is_none()
        {
            return false;
        }
        if k.0 == 6 {
            self.set_favorite(k, app);
        } else {
            let Some(c) = self.configs.get_mut(&k) else {
                return false;
            };
            let collector = &mut c.collection;
            if app != 0 && collector.apps[slot] != app && collector.apps.contains(&app) {
                return false;
            }
            if let Some(&field) = collector.fields.get(slot) {
                c.fields[field].1 = if app == 0 {
                    String::new()
                } else {
                    app.to_string()
                };
            }
            collector.apps[slot] = app;
        }
        true
    }

    fn exchange(&mut self, k: Key, a: usize, b: usize) -> bool {
        if a == b
            || !self.order.contains(&k)
            || !self
                .collection(k)
                .is_some_and(|ids| a < ids.len() && b < ids.len() && ids[a] != ids[b])
        {
            return false;
        }
        let c = self.configs.get_mut(&k).unwrap();
        c.collection.apps.swap(a, b);
        let fields = &c.collection.fields;
        if !fields.is_empty() {
            let from = fields[a];
            let to = fields[b];
            let previous = c.fields[from].1.clone();
            let other = std::mem::replace(&mut c.fields[to].1, previous);
            c.fields[from].1 = other;
        }
        true
    }

    pub(super) fn changed_games(&self, base: &Self) -> Vec<u32> {
        let mut ids = Vec::new();
        for &k in &self.order {
            if let Some(app) = self.favorite(k).filter(|id| Some(*id) != base.favorite(k)) {
                ids.push(app);
            }
            if let Some(apps) = self.collection(k) {
                for (i, &id) in apps.iter().enumerate() {
                    let before = base.selected_app(k, i).unwrap_or_default();
                    if id != before {
                        ids.push(if id == 0 { before } else { id });
                    }
                }
            }
        }
        ids
    }

    // A full form is preferable. With explicit hidden inputs we can exchange
    // values atomically, preserving the exact name and empty spelling. Clearing
    // an occupied place without a corresponding empty input uses Valve's
    // dedicated endpoint instead of inventing a value for that input.
    fn per_slot(&self, base: &Self, k: Key) -> bool {
        let c = &self.configs[&k].collection;
        let empties = |f: &Form, spelling: &str| {
            let config = &f.configs[&k];
            config
                .collection
                .fields
                .iter()
                .filter(|&&i| config.fields[i].1 == spelling)
                .count()
        };
        c.fields.is_empty()
            || ["", "0"]
                .iter()
                .any(|s| empties(self, s) > empties(base, s))
    }

    pub(super) fn updates(&self, base: &Self) -> Option<Vec<(Key, usize, u32)>> {
        let mut updates = vec![];
        for &k in self.order.iter().filter(|k| k.0 == 2) {
            let Some(desired) = self.collection(k) else {
                continue;
            };
            let mut live = base.collection(k)?.to_vec();
            if live.len() != desired.len()
                || desired
                    .iter()
                    .enumerate()
                    .any(|(i, &id)| id != 0 && desired[..i].contains(&id))
            {
                return None;
            }
            if !self.per_slot(base, k) {
                continue;
            }
            while live != desired {
                // Place free items first. A remaining cycle needs exactly one
                // temporary opening. Never clear a second member of that cycle.
                let free = desired
                    .iter()
                    .enumerate()
                    .position(|(i, &id)| id != live[i] && (id == 0 || !live.contains(&id)));
                let (i, app) = match free {
                    Some(i) => (i, desired[i]),
                    None => (
                        live.iter()
                            .enumerate()
                            .position(|(i, &id)| id != 0 && id != desired[i])?,
                        0,
                    ),
                };
                updates.push((k, i, app));
                live[i] = app;
            }
        }
        Some(updates)
    }

    // Only the two supported representations of an explicitly bound empty
    // control are interchangeable. Compare inactive purchases and controls too.
    pub(super) fn corresponds(&self, expected: &Form) -> bool {
        if self == expected {
            return self.game_fields_safe();
        }
        let mut normalized = expected.clone();
        for (k, c) in &mut normalized.configs {
            let Some(actual) = self.configs.get(k) else {
                return false;
            };
            if expected.order.contains(k) {
                c.media.normalize_empty_fields(&mut c.fields, actual);
            }
            for (&id, &index) in c.collection.apps.iter().zip(&c.collection.fields) {
                if id == 0 {
                    if let Some((_, v)) = actual
                        .fields
                        .get(index)
                        .filter(|(_, v)| v == "0" || v.is_empty())
                    {
                        c.fields[index].1.clone_from(v);
                    }
                }
            }
        }
        self == &normalized && self.game_fields_safe()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    Form,
    Slot {
        key: Key,
        slot: usize,
        before: u32,
        after: u32,
    },
}

pub(super) struct Plan {
    form: Form,
    steps: Vec<Step>,
}

impl Plan {
    fn build(base: &Form, draft: &Form) -> Option<Self> {
        // Edits in a showcase subsequently removed from the profile are
        // absent from the form and must not be expected on the next read.
        let mut draft = draft.clone();
        for (k, c) in &mut draft.configs {
            if !draft.order.contains(k) {
                c.clone_from(base.configs.get(k)?);
            }
        }
        let mut form = draft.clone();
        let updates = draft.updates(base)?;
        for &(key, _, _) in &updates {
            let c = form.configs.get_mut(&key)?;
            let previous = base.configs.get(&key)?;
            c.collection.clone_from(&previous.collection);
            for &field in &c.collection.fields {
                c.fields[field].1.clone_from(&previous.fields[field].1);
            }
        }
        let mut live = form.clone();
        let mut steps = vec![];
        if base.submission_fields().ok()? != form.submission_fields().ok()? {
            steps.push(Step::Form);
        }
        for (key, slot, after) in updates {
            let before = live.selected_app(key, slot)?;
            if !live.assign(key, slot, after) {
                return None;
            }
            steps.push(Step::Slot {
                key,
                slot,
                before,
                after,
            });
        }
        live.corresponds(&draft).then_some(Self { form, steps })
    }

    fn advance(&self, live: &mut Form, step: Step) -> Result<(), Error> {
        match step {
            Step::Form => live.clone_from(&self.form),
            Step::Slot {
                key,
                slot,
                before,
                after,
            } => {
                if live.selected_app(key, slot) != Some(before) || !live.assign(key, slot, after) {
                    return Err(Error::Invalid);
                }
            }
        }
        Ok(())
    }

    pub(super) fn completed(&self, base: &Form, actual: &Form) -> bool {
        // Replay exactly what would have been sent. This excludes inactive
        // purchases and includes each individual game-slot update.
        let mut expected = base.clone();
        self.steps
            .iter()
            .all(|&step| self.advance(&mut expected, step).is_ok())
            && actual.corresponds(&expected)
    }

    fn recover(&self, base: &Form, confirmed: usize, actual: &Form) -> Option<Form> {
        // A dropped reply leaves only two possible prefixes. Never restore
        // over another user's edit or an unrelated change in the Steam client.
        let mut expected = base.clone();
        for (index, step) in self.steps.iter().enumerate() {
            self.advance(&mut expected, *step).ok()?;
            if (index + 1 == confirmed || index == confirmed) && actual.corresponds(&expected) {
                // Restore only the per-slot edits. Keep any unrelated, already
                // verified changes from the first form submission.
                let restored = self.form.clone();
                return (!actual.corresponds(&restored)).then_some(restored);
            }
        }
        None
    }
}

impl State {
    // Hidden fields move together in a single form submission. List each
    // changed place in its review without creating separate network steps.
    pub fn form_slots(&self) -> Vec<Step> {
        let mut slots = Vec::new();
        if self.steps.first() != Some(&Step::Form) {
            return slots;
        }
        for &key in &self.draft.order {
            let Some(desired) = self.draft.collection(key) else {
                continue;
            };
            if self
                .steps
                .iter()
                .any(|s| matches!(s, Step::Slot {key:k,..} if *k == key))
            {
                continue;
            }
            for (slot, &after) in desired.iter().enumerate() {
                if let Some(before) = self.base.selected_app(key, slot).filter(|id| *id != after) {
                    slots.push(Step::Slot {
                        key,
                        slot,
                        before,
                        after,
                    });
                }
            }
        }
        slots
    }

    pub fn slot_changed(&self, k: Key, slot: usize) -> bool {
        self.draft.selected_app(k, slot) != self.base.selected_app(k, slot)
    }
    pub fn confirmed(&self) -> usize {
        self.confirmed.load(std::sync::atomic::Ordering::Acquire)
    }
    pub(super) fn review_steps(&mut self) -> bool {
        let Some(plan) = Plan::build(&self.base, &self.draft) else {
            return false;
        };
        self.steps = plan.steps;
        !self.steps.is_empty()
    }
    pub(super) fn reviewed_plan(&self) -> Option<Plan> {
        let plan = Plan::build(&self.base, &self.draft)?;
        (!plan.steps.is_empty() && plan.steps == self.steps).then_some(plan)
    }
    pub(super) fn restore_draft(&self, actual: &Form) -> Option<Form> {
        self.reviewed_plan()?
            .recover(&self.base, self.confirmed(), actual)
    }
    pub(super) fn exchange(&mut self, key: Key, from: usize, to: usize) {
        if !self.draft.exchange(key, from, to) {
            return;
        }
        let a = self.choices.remove(&(key, from));
        if let Some(b) = self.choices.remove(&(key, to)) {
            self.choices.insert((key, from), b);
        }
        if let Some(a) = a {
            self.choices.insert((key, to), a);
        }
    }
}

impl Plan {
    // Treat each write as possibly applied until a new page from this exact
    // session proves the expected state. Never retry a partially accepted batch.
    pub(super) async fn save(
        self,
        web: &crate::profile::community_edit::Web,
        base: Form,
        mut current: (Form, Previews),
        confirmed: &std::sync::atomic::AtomicUsize,
    ) -> Result<(Form, Previews), Error> {
        let mut expected = base;
        for (i, &step) in self.steps.iter().enumerate() {
            self.advance(&mut expected, step)
                .map_err(|_| Error::Unconfirmed)?;
            let (endpoint, fields) = match step {
                Step::Form => (Endpoint::Showcase, self.form.submission_fields()?),
                Step::Slot {
                    key,
                    slot,
                    after: 0,
                    ..
                } => (
                    Endpoint::ClearCollector {
                        purchase: key.1,
                        slot: slot as u8,
                    },
                    vec![],
                ),
                Step::Slot {
                    key, slot, after, ..
                } => (
                    Endpoint::Collector {
                        purchase: key.1,
                        slot: slot as u8,
                        app: after,
                    },
                    vec![],
                ),
            };
            match web.submit(endpoint, fields).await {
                Ok(_) | Err(Error::Unconfirmed) => (),
                Err(error) if i == 0 => return Err(error),
                Err(_) => return Err(Error::Unconfirmed),
            }
            let html = web.showcases().await.map_err(|_| Error::Unconfirmed)?;
            current = Form::parse_bound(&html, Some(&expected)).ok_or(Error::Unconfirmed)?;
            if !current.0.corresponds(&expected) {
                return Err(Error::Unconfirmed);
            }
            confirmed.store(i + 1, std::sync::atomic::Ordering::Release);
        }
        Ok(current)
    }
}

#[cfg(feature = "previews")]
impl Launcher {
    pub(super) fn preview_exhibit_picker(&mut self, cx: &mut Cx) {
        let s = &mut self.rt.decorations.editor.exhibits;
        let key = Key(2, 0);
        match std::env::var("DASH_PREVIEW_COLLECTION").as_deref() {
            Ok(mode @ ("1" | "2" | "3" | "4")) => {
                s.base.order[0] = key;
                s.draft = s.base.clone();
                let stamp = s.token;
                self.exhibit_action(stamp, Action::Games(key, 1), cx);
                if mode == "3" || mode == "4" {
                    let s = &mut self.rt.decorations.editor.exhibits;
                    s.edit(if mode == "3" {
                        Action::Exchange(2)
                    } else {
                        Action::ClearSlot
                    });
                    if s.review_steps() {
                        s.phase = Phase::Review;
                    }
                } else if mode == "2" {
                    self.exhibit_action(
                        self.rt.decorations.editor.exhibits.token,
                        Action::ChooseGame(1145360),
                        cx,
                    );
                }
            }
            _ if std::env::var("DASH_PREVIEW_FAVORITE").as_deref() == Ok("1") => {
                let stamp = s.token;
                self.exhibit_action(stamp, Action::Games(Key(6, 0), 0), cx);
            }
            _ => (),
        }
    }
}
