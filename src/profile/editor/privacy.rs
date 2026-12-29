//! Steam stores each audience separately, even when a parent currently hides it.
use super::Tab;
use crate::{
    accounts,
    profile::community_edit::{Endpoint, Error, Page, Session},
    Cx, Launcher, D,
};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Audience {
    Private = 1,
    Friends = 2,
    Everyone = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    Profile,
    Games,
    Playtime,
    Friends,
    Inventory,
    Gifts,
    Comments,
}

impl Field {
    pub(crate) const ALL: [Self; 7] = [
        Self::Profile,
        Self::Games,
        Self::Playtime,
        Self::Friends,
        Self::Inventory,
        Self::Gifts,
        Self::Comments,
    ];

    fn key(self) -> &'static str {
        match self {
            Self::Profile => "PrivacyProfile",
            Self::Games => "PrivacyOwnedGames",
            Self::Playtime => "PrivacyPlaytime",
            Self::Friends => "PrivacyFriendsList",
            Self::Inventory => "PrivacyInventory",
            Self::Gifts => "PrivacyInventoryGifts",
            Self::Comments => "eCommentPermission",
        }
    }

    pub(crate) fn toggle(self) -> bool {
        matches!(self, Self::Playtime | Self::Gifts)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Settings([Audience; Field::ALL.len()]);

impl Settings {
    fn parse(config: &Value) -> Result<Self, Error> {
        use Audience::*;
        let privacy = &config["Privacy"];
        let mut settings = Self([Private; Field::ALL.len()]);
        for field in Field::ALL {
            let comments = field == Field::Comments;
            let source = if comments {
                privacy
            } else {
                &privacy["PrivacySettings"]
            };
            // Comment permissions use their own wire enum. Zero means friends.
            settings.0[field as usize] = match (comments, source[field.key()].as_u64()) {
                (true, Some(2)) | (false, Some(1)) => Private,
                (true, Some(0)) | (false, Some(2)) => Friends,
                (true, Some(1)) | (false, Some(3)) => Everyone,
                _ => return Err(Error::Invalid),
            };
        }
        Ok(settings)
    }

    pub(crate) fn limit(self, field: Field) -> Audience {
        match field {
            Field::Profile => Audience::Everyone,
            Field::Playtime => self.visible(Field::Games),
            Field::Gifts => self.visible(Field::Inventory),
            _ => self.visible(Field::Profile),
        }
    }

    pub(crate) fn visible(self, field: Field) -> Audience {
        self.0[field as usize].min(self.limit(field))
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Draft {
    pub before: Settings,
    pub after: Settings,
}

impl Draft {
    fn new(settings: Settings) -> Self {
        Self {
            before: settings,
            after: settings,
        }
    }

    fn choose(&mut self, field: Field, audience: Audience) {
        let limit = self.after.limit(field);
        if audience > limit || audience == self.after.visible(field) {
            return;
        }
        // Steam's two "always hide" switches store 1 or 3, not the current
        // audience inherited from the game library or inventory.
        self.after.0[field as usize] = if field.toggle() && audience != Audience::Private {
            Audience::Everyone
        } else {
            audience
        };
        // Drop a pending edit if a later parent selection completely masks it.
        // Never submit an invisible change that could expose data in future.
        for key in Field::ALL {
            let original = self.before.0[key as usize];
            let visible = self.after.visible(key);
            if original.min(self.after.limit(key)) == visible {
                self.after.0[key as usize] = original;
            } else if !key.toggle() {
                self.after.0[key as usize] = visible;
            }
        }
    }

    fn fields(self, fresh: &Value) -> Result<Vec<(String, String)>, Error> {
        if self.before == self.after {
            return Err(Error::Invalid);
        }
        if Settings::parse(fresh)? != self.before {
            return Err(Error::Stale);
        }
        // This endpoint replaces the whole object. Preserve any extra Steam keys.
        let mut settings = fresh["Privacy"]["PrivacySettings"].clone();
        for field in Field::ALL {
            if field != Field::Comments {
                settings[field.key()] = Value::from(self.after.0[field as usize] as u8);
            }
        }
        let comments = match self.after.0[Field::Comments as usize] {
            Audience::Private => "2",
            Audience::Friends => "0",
            Audience::Everyone => "1",
        };
        Ok(vec![
            ("Privacy".into(), settings.to_string()),
            (Field::Comments.key().into(), comments.into()),
        ])
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Phase {
    #[default]
    Ready,
    Loading,
    Review,
    Saving,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Action {
    Choose(Field, Audience),
    Reset,
    Reload,
    Review,
    Back,
    Confirm,
}

#[derive(Default)]
pub(crate) struct State {
    session: Option<Session>,
    pub stamp: u64,
    pub draft: Option<Draft>,
    pub phase: Phase,
    pub error: Option<Error>,
    pub saved: bool,
}

impl State {
    pub(crate) fn preview() -> Self {
        use Audience::*;
        let sample = Settings([
            Everyone, Friends, Everyone, Friends, Everyone, Private, Friends,
        ]);
        Self {
            draft: Some(Draft::new(sample)),
            ..Self::default()
        }
    }

    pub(crate) fn dirty(&self) -> bool {
        self.draft.is_some_and(|d| d.before != d.after)
    }

    pub(crate) fn saving(&self) -> bool {
        self.phase == Phase::Saving
    }

    pub(crate) fn owner(&self) -> Option<u64> {
        self.session.as_ref().map(Session::owner)
    }

    fn can_confirm(&self) -> bool {
        self.phase == Phase::Review && self.dirty() && self.session.is_some()
    }

    fn edit(&mut self, action: Action) {
        let Some(draft) = &mut self.draft else { return };
        match (self.phase, action) {
            (Phase::Ready, Action::Choose(key, value)) => draft.choose(key, value),
            (Phase::Ready, Action::Reset) => draft.after = draft.before,
            (Phase::Ready, Action::Review) if draft.before != draft.after => {
                self.phase = Phase::Review;
            }
            (Phase::Review, Action::Back) => self.phase = Phase::Ready,
            (Phase::Ready, Action::Back) if self.error.is_some() => {}
            _ => return,
        }
        self.error = None;
        self.saved = false;
        self.stamp = self.stamp.wrapping_add(1);
    }
}

impl Launcher {
    pub(crate) fn load_editor_privacy(&mut self, cx: &mut Cx) {
        let state = &self.rt.decorations.editor.privacy;
        if !self.editor_open()
            || self.rt.decorations.editor.tab != Tab::Privacy
            || state.phase != Phase::Ready
            || state.draft.is_some()
        {
            return;
        }
        if self.demo || cfg!(any(test, feature = "previews")) {
            self.rt.decorations.editor.privacy = State::preview();
            cx.notify();
            return;
        }
        self.request_privacy(None, cx);
    }

    pub(crate) fn privacy_action(
        &mut self,
        revision: u64,
        stamp: u64,
        action: Action,
        cx: &mut Cx,
    ) {
        let editor = &self.rt.decorations.editor;
        let state = &editor.privacy;
        if self.popup != D::None
            || !self.editor_open()
            || self.wardrobe_open()
            || self.editor_revision() != revision
            || editor.tab != Tab::Privacy
            || editor.discard.is_some()
            || state.stamp != stamp
        {
            return;
        }
        match action {
            Action::Reload if state.phase == Phase::Ready && state.error.is_some() => {
                self.request_privacy(None, cx);
            }
            Action::Confirm if state.can_confirm() => {
                self.request_privacy(state.draft, cx);
            }
            _ => self.rt.decorations.editor.privacy.edit(action),
        }
        cx.notify();
    }

    fn request_privacy(&mut self, save: Option<Draft>, cx: &mut Cx) {
        if self.demo || cfg!(any(test, feature = "previews")) {
            return;
        }
        let revision = self.editor_revision();
        let session = if save.is_some() {
            self.rt
                .decorations
                .editor
                .privacy
                .session
                .clone()
                .filter(|s| s.matches(self))
        } else {
            Session::capture(self)
        };
        let state = &mut self.rt.decorations.editor.privacy;
        state.stamp = state.stamp.wrapping_add(1);
        state.saved = false;
        let (Some(session), Some(service)) = (session, accounts::service()) else {
            state.phase = Phase::Ready;
            state.error = Some(Error::Unavailable);
            cx.notify();
            return;
        };
        state.phase = if save.is_some() {
            Phase::Saving
        } else {
            Phase::Loading
        };
        state.error = None;
        let stamp = state.stamp;
        let client = session.clone();
        let job = service.spawn(async move {
            let web = client.connect().await?;
            let config = web.config(Page::Settings).await?;
            let Some(draft) = save else {
                return Settings::parse(&config);
            };
            let fields = draft.fields(&config)?;
            web.submit(Endpoint::Privacy, fields).await?;
            let confirmed = web
                .config(Page::Settings)
                .await
                .and_then(|v| Settings::parse(&v))
                .map_err(|_| Error::Unconfirmed)?;
            if confirmed != draft.after {
                return Err(Error::Unconfirmed);
            }
            Ok(confirmed)
        });
        cx.spawn(async move |weak, cx| {
            let result = job.await.unwrap_or(Err(Error::Unavailable));
            let _ = weak.update(cx, |app, cx| {
                if !app.editor_open()
                    || app.editor_revision() != revision
                    || app.rt.decorations.editor.privacy.stamp != stamp
                {
                    return;
                }
                let current = session.matches(app);
                let state = &mut app.rt.decorations.editor.privacy;
                state.phase = Phase::Ready;
                if !current {
                    state.draft = None;
                    state.session = None;
                    state.error = Some(Error::Stale);
                } else {
                    match result {
                        Ok(data) => {
                            state.session = Some(session);
                            state.draft = Some(Draft::new(data));
                            if save.is_some() {
                                state.saved = true;
                                app.editor_saved(cx);
                            }
                        }
                        Err(error) => state.error = Some(error),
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
    use serde_json::json;

    fn config() -> Value {
        json!({
            "Privacy": {
                "eCommentPermission": 0,
                "PrivacySettings": {
                    "PrivacyProfile": 3,
                    "PrivacyOwnedGames": 2,
                    "PrivacyFriendsList": 3,
                    "PrivacyInventory": 3,
                    "PrivacyPlaytime": 3,
                    "PrivacyInventoryGifts": 1,
                    "FutureSteamField": 2
                }
            }
        })
    }

    #[test]
    fn comments_have_a_separate_enum_and_unknown_settings_survive() {
        let config = config();
        let before = Settings::parse(&config).unwrap();
        assert_eq!(before.visible(Field::Comments), Audience::Friends);
        for (audience, wire) in [
            (Audience::Friends, "0"),
            (Audience::Everyone, "1"),
            (Audience::Private, "2"),
        ] {
            let mut draft = Draft::new(before);
            draft.choose(Field::Friends, Audience::Private);
            draft.choose(Field::Comments, audience);
            let fields = draft.fields(&config).unwrap();
            assert_eq!(fields.len(), 2);
            assert_eq!(fields[0].0, "Privacy");
            let settings: Value = serde_json::from_str(&fields[0].1).unwrap();
            assert_eq!(settings["FutureSteamField"], 2);
            assert_eq!(settings["PrivacyFriendsList"], 1);
            assert_eq!(settings["PrivacyOwnedGames"], 2);
            assert!(settings.get("eCommentPermission").is_none());
            assert_eq!(
                fields[1],
                ("eCommentPermission".to_string(), wire.to_string())
            );
            let mut saved = config.clone();
            saved["Privacy"]["PrivacySettings"] = settings;
            saved["Privacy"]["eCommentPermission"] = json!(wire.parse::<u8>().unwrap());
            assert_eq!(Settings::parse(&saved), Ok(draft.after));
        }
    }

    #[test]
    fn effective_access_follows_parents_and_hidden_edits_are_discarded() {
        let mut d = Draft::new(Settings::parse(&config()).unwrap());
        assert_eq!(d.after.visible(Field::Playtime), Audience::Friends);
        d.choose(Field::Gifts, Audience::Everyone);
        d.choose(Field::Games, Audience::Everyone);
        d.choose(Field::Profile, Audience::Private);
        for field in Field::ALL {
            assert_eq!(d.after.visible(field), Audience::Private);
            if field != Field::Profile {
                d.choose(field, Audience::Everyone);
                assert_eq!(d.after.0[field as usize], d.before.0[field as usize]);
            }
        }
        d.choose(Field::Profile, Audience::Everyone);
        assert_eq!(d.after, d.before);
        d.choose(Field::Playtime, Audience::Private);
        assert_eq!(d.after.visible(Field::Playtime), Audience::Private);
        d.choose(Field::Playtime, Audience::Friends);
        assert_eq!(d.after, d.before);
        d.choose(Field::Inventory, Audience::Friends);
        d.choose(Field::Gifts, Audience::Friends);
        assert_eq!(d.after.visible(Field::Gifts), Audience::Friends);
        let fields = d.fields(&config()).unwrap();
        let settings: Value = serde_json::from_str(&fields[0].1).unwrap();
        assert_eq!(settings["PrivacyInventoryGifts"], 3);
    }

    #[test]
    fn pending_public_access_cannot_exceed_the_audience_shown_in_review() {
        let mut initial = config();
        initial["Privacy"]["eCommentPermission"] = json!(2);
        let mut d = Draft::new(Settings::parse(&initial).unwrap());
        d.choose(Field::Comments, Audience::Everyone);
        d.choose(Field::Profile, Audience::Friends);
        assert_eq!(d.after.visible(Field::Comments), Audience::Friends);
        assert_eq!(d.fields(&initial).unwrap()[1].1, "0");
    }

    #[test]
    fn never_submit_malformed_stale_or_unchanged_data() {
        let mut changed = config();
        let mut d = Draft::new(Settings::parse(&changed).unwrap());
        assert_eq!(d.fields(&changed), Err(Error::Invalid));
        d.choose(Field::Friends, Audience::Private);
        changed["Privacy"]["eCommentPermission"] = json!(1);
        assert_eq!(d.fields(&changed), Err(Error::Stale));
        changed["Privacy"]["eCommentPermission"] = json!(3);
        assert_eq!(d.fields(&changed), Err(Error::Invalid));
        changed["Privacy"]["eCommentPermission"] = json!(0);
        for value in [Value::Null, json!(0), json!(4), json!(false), json!("1")] {
            changed["Privacy"]["PrivacySettings"]["PrivacyPlaytime"] = value;
            assert_eq!(d.fields(&changed), Err(Error::Invalid));
        }
    }

    #[test]
    fn preview_locks_choices_for_review_and_never_confirms() {
        let mut s = State::preview();
        s.edit(Action::Review);
        assert!(s.phase == Phase::Ready);
        s.edit(Action::Choose(Field::Profile, Audience::Friends));
        assert!(s.dirty());
        let stamp = s.stamp;
        s.edit(Action::Review);
        assert!(s.phase == Phase::Review);
        assert_ne!(stamp, s.stamp);
        let reviewed = s.draft.unwrap().after;
        s.edit(Action::Choose(Field::Profile, Audience::Private));
        assert_eq!(s.draft.unwrap().after, reviewed);
        assert!(!s.can_confirm());
        s.edit(Action::Back);
        s.edit(Action::Reset);
        assert!(!s.dirty() && !s.saving());
    }
}
