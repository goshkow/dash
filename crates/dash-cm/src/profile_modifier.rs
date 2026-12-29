//! Special game profiles have their own switch, separate from ordinary themes.
//! https://github.com/SteamTracking/Protobufs/blob/master/webui/service_quest.proto
use crate::{
    discovery::{Discovery, Failure},
    profile_style::change,
    wardrobe::image,
};
use prost::Message;
use std::{collections::HashSet, sync::Weak};

const CLASS: u32 = 8;
const LANGUAGE: &str = "russian";
const UNTITLED: &str = "Игровой профиль Steam";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Modifier {
    pub id: u64,
    pub appid: u32,
    pub title: String,
    pub picture: Option<String>,
}

#[derive(Default)]
pub struct Catalog {
    pub items: Vec<Modifier>,
    pub active: Option<Modifier>,
}

#[derive(Message)]
struct OwnedQuery {
    #[prost(string, required, tag = "1")]
    language: String,
    #[prost(uint32, repeated, packed = "false", tag = "2")]
    filters: Vec<u32>,
}

#[derive(Message)]
struct EquippedQuery {
    #[prost(fixed64, required, tag = "1")]
    steamid: u64,
    #[prost(string, required, tag = "2")]
    language: String,
}

#[derive(Message)]
struct Owned {
    #[prost(message, repeated, tag = "5")]
    items: Vec<Row>,
}

#[derive(Message)]
struct Equipped {
    #[prost(message, optional, tag = "5")]
    active: Option<Row>,
}

#[derive(Message)]
struct Row {
    #[prost(uint64, tag = "1")]
    id: u64,
    #[prost(string, tag = "2")]
    small: String,
    #[prost(string, tag = "3")]
    large: String,
    #[prost(string, tag = "4")]
    name: String,
    #[prost(string, tag = "5")]
    title: String,
    #[prost(uint32, tag = "7")]
    appid: u32,
    #[prost(uint32, optional, tag = "9")]
    class: Option<u32>,
}

#[derive(Message)]
struct Activate {
    #[prost(uint32, required, tag = "1")]
    appid: u32,
    #[prost(uint64, required, tag = "2")]
    id: u64,
    #[prost(bool, required, tag = "3")]
    activate: bool,
}

impl Row {
    fn parse(self) -> Result<Modifier, Failure> {
        if matches!(self.id, 0 | u64::MAX)
            || matches!(self.appid, 0 | u32::MAX)
            || self.class.is_some_and(|class| class != CLASS)
        {
            return Err(Failure::Unconfirmed);
        }
        let title = [self.title.trim(), self.name.trim()]
            .into_iter()
            .find(|s| {
                !s.is_empty()
                    && s.len() <= 384
                    && !s.starts_with('#')
                    && !s.contains(char::is_control)
            })
            .unwrap_or(UNTITLED);
        Ok(Modifier {
            id: self.id,
            appid: self.appid,
            title: title.into(),
            picture: image(&self.large).or_else(|| image(&self.small)),
        })
    }
}

impl Catalog {
    fn parse(owned: Owned, equipped: Equipped) -> Result<Self, Failure> {
        let mut ids = HashSet::new();
        let mut items = Vec::new();
        for row in owned.items {
            if !ids.insert(row.id) {
                return Err(Failure::Unconfirmed);
            }
            items.push(row.parse()?);
        }
        let mut active = equipped.active.map(Row::parse).transpose()?;
        if let Some(current) = &mut active
            && let Some(known) = items.iter().find(|item| item.id == current.id)
        {
            if known.appid != current.appid {
                return Err(Failure::Unconfirmed);
            }
            if current.title == UNTITLED {
                current.title.clone_from(&known.title);
            }
            if current.picture.is_none() {
                current.picture.clone_from(&known.picture);
            }
        }
        items.reverse();
        Ok(Self { items, active })
    }
}

impl Activate {
    fn matches(&self, item: &Modifier) -> bool {
        item.id == self.id && item.appid == self.appid
    }

    fn allowed(&self, catalog: &Catalog) -> bool {
        if self.activate {
            catalog.active.is_none() && catalog.items.iter().any(|item| self.matches(item))
        } else {
            catalog
                .active
                .as_ref()
                .is_some_and(|item| self.matches(item))
        }
    }

    fn applied(&self, catalog: &Catalog) -> bool {
        match &catalog.active {
            Some(item) => self.activate && self.matches(item),
            None => !self.activate,
        }
    }
}

impl Discovery {
    pub async fn profile_modifiers(&self, owner: u64) -> Result<Catalog, Failure> {
        let owned = OwnedQuery {
            language: LANGUAGE.into(),
            filters: vec![CLASS],
        };
        let equipped = EquippedQuery {
            steamid: owner,
            language: LANGUAGE.into(),
        };
        let (items, current) = tokio::try_join!(
            self.read(owner, "Player.GetProfileItemsOwned#1", &owned),
            self.read(owner, "Player.GetProfileItemsEquipped#1", &equipped),
        )?;
        Catalog::parse(items, current)
    }

    /// One confirmed operation only. Switching requires a separate, verified
    /// deactivation so a failed activation cannot silently remove a profile.
    pub async fn set_profile_modifier(
        &self,
        owner: u64,
        item: &Modifier,
        activate: bool,
        lifetime: &Weak<()>,
    ) -> Result<Catalog, Failure> {
        let request = Activate {
            appid: item.appid,
            id: item.id,
            activate,
        };
        change(
            lifetime,
            || self.profile_modifiers(owner),
            |fresh| request.allowed(fresh),
            self.read(owner, "Quest.ActivateProfileModifierItem#1", &request),
            |after| request.applied(after),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: u64) -> Row {
        Row {
            id,
            appid: 42,
            class: Some(CLASS),
            title: "Зима".into(),
            large: "https://example.org/unsafe.jpg".into(),
            small: "items/42/art.png".into(),
            ..Default::default()
        }
    }

    #[test]
    fn only_modifier_rows_are_decoded_and_images_use_steam() {
        let owned = Owned::decode(&[10, 0, 42, 6, 8, 7, 56, 42, 72, 8][..]).unwrap();
        let catalog = Catalog::parse(owned, Equipped::default()).unwrap();
        assert_eq!(catalog.items.len(), 1);
        assert_eq!(catalog.items[0].id, 7);
        assert_eq!(row(7).parse().unwrap().picture, image("items/42/art.png"));
        let equipped = Equipped::decode(&[42, 4, 8, 7, 56, 42][..]).unwrap();
        let active = Catalog::parse(
            Owned {
                items: vec![row(7)],
            },
            equipped,
        )
        .unwrap()
        .active
        .unwrap();
        assert_eq!(active.title, "Зима");
        assert_eq!(active.picture, image("items/42/art.png"));
        assert!(
            Row {
                class: Some(3),
                ..row(1)
            }
            .parse()
            .is_err()
        );
        assert!(
            Catalog::parse(
                Owned {
                    items: vec![row(2), row(2)]
                },
                Equipped::default()
            )
            .is_err()
        );
        assert!(
            Catalog::parse(
                Owned::default(),
                Equipped {
                    active: Some(row(0))
                }
            )
            .is_err()
        );
    }

    #[test]
    fn replacement_is_never_an_implicit_deactivation() {
        let enable = Activate {
            appid: 42,
            id: 8,
            activate: true,
        };
        let disable = Activate {
            appid: 42,
            id: 7,
            activate: false,
        };
        assert_eq!(disable.encode_to_vec(), [8, 42, 16, 7, 24, 0]);
        assert_eq!(enable.encode_to_vec(), [8, 42, 16, 8, 24, 1]);
        let mut data = Catalog::parse(
            Owned {
                items: vec![row(7), row(8)],
            },
            Equipped {
                active: Some(row(7)),
            },
        )
        .unwrap();
        assert!(!enable.allowed(&data));
        assert!(disable.allowed(&data));
        assert!(!disable.applied(&data));
        data.active = None;
        assert!(disable.applied(&data));
        assert!(!disable.allowed(&data));
        assert!(enable.allowed(&data));
        assert!(!enable.applied(&data));
        data.active = Some(row(8).parse().unwrap());
        assert!(enable.applied(&data));
        assert!(!disable.allowed(&data));
        data.active = None;
        data.items.clear();
        assert!(!enable.allowed(&data));
    }
}
