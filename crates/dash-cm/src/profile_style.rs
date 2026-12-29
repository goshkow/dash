//! Personal profile settings on the selected Steam CM connection.
//! https://github.com/SteamTracking/Protobufs/blob/master/steam/steammessages_player.steamclient.proto
use crate::discovery::{Discovery, Failure};
use prost::Message;
use std::{sync::Weak, time::Duration};
use tokio::time::timeout;

const DEFAULT: &str = "Default";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Themes {
    pub current: Option<String>,
    pub available: Vec<Theme>,
    pub hide_profile_awards: Option<bool>,
}

#[derive(Clone, PartialEq, Eq, Message)]
pub struct Theme {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(string, tag = "2")]
    pub title: String,
}

/// Game badges use a Steam community item ID, never an app ID.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Badge {
    Community(u32),
    Item(u64),
}

#[derive(Message)]
pub(super) struct Empty {}

#[derive(Message)]
struct GetCustomization {
    #[prost(fixed64, required, tag = "1")]
    steamid: u64,
}

#[derive(Message)]
struct Customization {
    // Skip showcases, slots and purchases. Only edit these two settings.
    #[prost(message, optional, tag = "3")]
    theme: Option<Theme>,
    #[prost(message, optional, tag = "5")]
    preferences: Option<Preferences>,
}

#[derive(Message)]
struct Preferences {
    #[prost(bool, optional, tag = "1")]
    hide_profile_awards: Option<bool>,
}

#[derive(Message)]
struct SetPreferences {
    #[prost(message, required, tag = "1")]
    preferences: Preferences,
}

#[derive(Message)]
struct Available {
    #[prost(message, repeated, tag = "1")]
    themes: Vec<Theme>,
}

#[derive(Message)]
struct SetTheme {
    #[prost(string, required, tag = "1")]
    id: String,
}

#[derive(Message)]
struct GetFavorite {
    // GetFavoriteBadge uses a varint, unlike GetProfileCustomization.
    #[prost(uint64, required, tag = "1")]
    steamid: u64,
}

#[derive(Message)]
struct Favorite {
    #[prost(bool, optional, tag = "1")]
    selected: Option<bool>,
    #[prost(uint32, tag = "2")]
    badge: u32,
    #[prost(uint64, tag = "3")]
    item: u64,
}

#[derive(Message)]
struct SetFavorite {
    #[prost(uint64, tag = "1")]
    item: u64,
    #[prost(uint32, tag = "2")]
    badge: u32,
}

impl Favorite {
    fn choice(self) -> Result<Option<Badge>, Failure> {
        match (self.selected, self.badge, self.item) {
            (Some(false), 0, 0) => Ok(None),
            (Some(true), id, 0) if id != 0 && id != u32::MAX => Ok(Some(Badge::Community(id))),
            (Some(true), 0, id) if id != 0 && id != u64::MAX => Ok(Some(Badge::Item(id))),
            _ => Err(Failure::Unconfirmed),
        }
    }
}

impl SetFavorite {
    fn new(desired: Option<Badge>) -> Result<Self, Failure> {
        // Steam's editor clears the favorite by sending neither optional ID.
        let (badge, item) = match desired {
            Some(Badge::Community(id)) if id != 0 && id != u32::MAX => (id, 0),
            Some(Badge::Item(id)) if id != 0 && id != u64::MAX => (0, id),
            Some(_) => return Err(Failure::Unconfirmed),
            None => (0, 0),
        };
        Ok(Self { badge, item })
    }
}

// Steam Community profile.js represents the empty theme ID as "Default".
// Keep the selector independent of CSS and localize the standard Steam tokens.
fn theme_id(id: &str) -> Result<&str, Failure> {
    if id.is_empty() {
        return Ok(DEFAULT);
    }
    if id.len() > 64
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return Err(Failure::Unconfirmed);
    }
    Ok(id)
}

impl Themes {
    fn from_steam(data: Customization, menu: Available) -> Result<Self, Failure> {
        let current = theme_id(data.theme.as_ref().map_or("", |t| t.id.as_str()))?;
        if menu.themes.len() > 128 {
            return Err(Failure::Unconfirmed);
        }
        let mut available = Vec::<Theme>::with_capacity(menu.themes.len());
        for row in menu.themes {
            let id = theme_id(&row.id)?;
            if available.iter().any(|t| t.id == id) || (row.id.is_empty() && row.title.is_empty()) {
                return Err(Failure::Unconfirmed);
            }
            let title = match id {
                DEFAULT => "По умолчанию",
                "Cosmic" => "Космос",
                "Summer" => "Лето",
                "Midnight" => "Полночь",
                "DarkMode" => "Тьма",
                "Steel" => "Сталь",
                _ => match row.title.trim() {
                    "" => id,
                    s if s.starts_with('#') || s.len() > 256 || s.contains(char::is_control) => id,
                    s => s,
                },
            };
            available.push(Theme {
                id: id.into(),
                title: title.into(),
            });
        }
        Ok(Self {
            current: Some(current.into()),
            available,
            hide_profile_awards: data.preferences.and_then(|p| p.hide_profile_awards),
        })
    }

    fn permits(&self, id: &str) -> bool {
        self.current.as_deref().is_some_and(|s| s != id)
            && self.available.iter().any(|theme| theme.id == id)
    }
}

// Only poll the write after a fresh check. Once the write was sent, silence
// or a failed readback is ambiguous. Never retry a mutation here.
pub(super) async fn change<T, F: Future<Output = Result<T, Failure>>>(
    lifetime: &Weak<()>,
    read: impl Fn() -> F,
    allowed: impl FnOnce(&T) -> bool,
    write: impl Future<Output = Result<Empty, Failure>>,
    confirmed: impl FnOnce(&T) -> bool,
) -> Result<T, Failure> {
    timeout(Duration::from_secs(24), async {
        if !allowed(&read().await?) {
            return Err(Failure::Unconfirmed);
        }
        if lifetime.upgrade().is_none() {
            return Err(Failure::Disconnected);
        }
        write.await.map_err(|error| match error {
            Failure::Rejected(_) => error,
            _ => Failure::Unconfirmed,
        })?;
        let after = read().await.map_err(|_| Failure::Unconfirmed)?;
        confirmed(&after)
            .then_some(after)
            .ok_or(Failure::Unconfirmed)
    })
    .await
    .map_err(|_| Failure::Unconfirmed)?
}

impl Discovery {
    pub async fn profile_themes(&self, owner: u64) -> Result<Themes, Failure> {
        let query = GetCustomization { steamid: owner };
        let (data, menu) = tokio::try_join!(
            self.read(owner, "Player.GetProfileCustomization#1", &query),
            self.read(owner, "Player.GetProfileThemesAvailable#1", &Empty {}),
        )?;
        Themes::from_steam(data, menu)
    }

    pub async fn set_profile_theme(
        &self,
        owner: u64,
        source: &Themes,
        id: &str,
        lifetime: &Weak<()>,
    ) -> Result<Themes, Failure> {
        if !source.permits(id) {
            return Err(Failure::Unconfirmed);
        }
        let request = SetTheme {
            id: if id == DEFAULT { "" } else { id }.into(),
        };
        change(
            lifetime,
            || self.profile_themes(owner),
            |fresh| fresh.current == source.current && fresh.permits(id),
            self.read(owner, "Player.SetProfileTheme#1", &request),
            |after| after.current.as_deref() == Some(id),
        )
        .await
    }

    pub async fn set_hide_profile_awards(
        &self,
        owner: u64,
        source: &Themes,
        hide: bool,
        lifetime: &Weak<()>,
    ) -> Result<Themes, Failure> {
        if source.hide_profile_awards != Some(!hide) {
            return Err(Failure::Unconfirmed);
        }
        let request = SetPreferences {
            preferences: Preferences {
                hide_profile_awards: Some(hide),
            },
        };
        change(
            lifetime,
            || self.profile_themes(owner),
            |fresh| fresh.hide_profile_awards == source.hide_profile_awards,
            self.read(owner, "Player.SetProfilePreferences#1", &request),
            |after| after.hide_profile_awards == Some(hide),
        )
        .await
    }

    pub async fn favorite_badge(&self, owner: u64) -> Result<Option<Badge>, Failure> {
        let request = GetFavorite { steamid: owner };
        self.read::<Favorite>(owner, "Player.GetFavoriteBadge#1", &request)
            .await?
            .choice()
    }

    /// The caller offers only badges returned by this account's editor.
    /// Steam checks ownership. None explicitly removes the current favorite.
    pub async fn set_favorite_badge(
        &self,
        owner: u64,
        previous: Option<Badge>,
        desired: Option<Badge>,
        lifetime: &Weak<()>,
    ) -> Result<Option<Badge>, Failure> {
        if previous == desired {
            return Err(Failure::Unconfirmed);
        }
        let request = SetFavorite::new(desired)?;
        change(
            lifetime,
            || self.favorite_badge(owner),
            |fresh| *fresh == previous,
            self.read(owner, "Player.SetFavoriteBadge#1", &request),
            |after| *after == desired,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, sync::Arc};

    #[test]
    fn steam_ids_have_different_wire_formats_and_false_is_explicit() {
        assert_eq!(
            GetCustomization { steamid: 300 }.encode_to_vec(),
            [9, 44, 1, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(GetFavorite { steamid: 300 }.encode_to_vec(), [8, 172, 2]);
        let show_awards = SetPreferences {
            preferences: Preferences {
                hide_profile_awards: Some(false),
            },
        };
        assert_eq!(show_awards.encode_to_vec(), [10, 2, 8, 0]);
        assert_eq!(SetTheme { id: String::new() }.encode_to_vec(), [10, 0]);
    }

    #[test]
    fn default_and_localized_themes_are_only_offered_from_steam() {
        let data = Customization::decode(&[26, 0, 42, 2, 8, 0][..]).unwrap();
        let default = Theme {
            id: "".into(),
            title: "#ProfileTheme_Default".into(),
        };
        let cosmic = Theme {
            id: "Cosmic".into(),
            title: "#ProfileTheme_Cosmic".into(),
        };
        let menu = Available {
            themes: vec![default.clone(), cosmic],
        };
        let themes = Themes::from_steam(data, menu).unwrap();
        assert_eq!(themes.current.as_deref(), Some("Default"));
        assert_eq!(themes.hide_profile_awards, Some(false));
        assert_eq!(themes.available[0].id, "Default");
        assert_eq!(themes.available[1].title, "Космос");
        assert!(themes.permits("Cosmic"));
        assert!(!themes.permits("Default"));
        assert!(!themes.permits("Unowned"));
        let unavailable =
            Themes::from_steam(Customization::default(), Available::default()).unwrap();
        assert_eq!(unavailable.hide_profile_awards, None);
        assert!(unavailable.available.is_empty());
        let duplicate = Available {
            themes: vec![default.clone(), default],
        };
        assert!(Themes::from_steam(Customization::default(), duplicate).is_err());
        assert!(theme_id("invalid\n").is_err());
    }

    #[test]
    fn badge_types_and_explicit_removal_cannot_be_confused() {
        for (choice, reply, edit) in [
            (
                Some(Badge::Community(13)),
                &[8, 1, 16, 13][..],
                &[16, 13][..],
            ),
            (
                Some(Badge::Item(300)),
                &[8, 1, 24, 172, 2][..],
                &[8, 172, 2][..],
            ),
            (None, &[8, 0][..], &[][..]),
        ] {
            assert_eq!(Favorite::decode(reply).unwrap().choice(), Ok(choice));
            assert_eq!(SetFavorite::new(choice).unwrap().encode_to_vec(), edit);
        }
        for reply in [&[][..], &[8, 1], &[8, 0, 16, 1], &[8, 1, 16, 1, 24, 2]] {
            assert_eq!(
                Favorite::decode(reply).unwrap().choice(),
                Err(Failure::Unconfirmed)
            );
        }
        for badge in [Badge::Community(0), Badge::Item(0), Badge::Item(u64::MAX)] {
            assert!(SetFavorite::new(Some(badge)).is_err());
        }
    }

    #[tokio::test]
    async fn stale_changes_never_send_and_acknowledgement_alone_is_insufficient() {
        let editor = Arc::new(());
        for (before, after, writes, expected) in [
            (true, Ok(true), 0, Err(Failure::Unconfirmed)),
            (false, Ok(false), 1, Err(Failure::Unconfirmed)),
            (
                false,
                Err(Failure::Disconnected),
                1,
                Err(Failure::Unconfirmed),
            ),
            (false, Ok(true), 1, Ok(true)),
        ] {
            let sent = Cell::new(0);
            let actual = change(
                &Arc::downgrade(&editor),
                || async { if sent.get() == 0 { Ok(before) } else { after } },
                |old| !*old,
                async {
                    sent.set(sent.get() + 1);
                    Ok(Empty {})
                },
                |new| *new,
            )
            .await;
            assert_eq!(sent.get(), writes);
            assert_eq!(actual, expected);
        }
    }

    #[tokio::test]
    async fn closing_the_editor_during_preflight_cancels_the_write() {
        let editor = Arc::new(());
        let lifetime = Arc::downgrade(&editor);
        let live = Cell::new(Some(editor));
        let actual = change(
            &lifetime,
            || async {
                drop(live.take());
                Ok(())
            },
            |_| true,
            async { panic!("closed editor sent a mutation") },
            |_| true,
        )
        .await;
        assert_eq!(actual, Err(Failure::Disconnected));
    }
}
