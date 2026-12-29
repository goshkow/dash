//! Personal Steam Workshop subscriptions over the same authenticated CM login as the cart.
//! https://github.com/SteamDatabase/Protobufs/blob/master/steam/steammessages_publishedfile.steamclient.proto
use crate::{
    Duration, is_person, timeout,
    wishlist::{Failure, Wishlist},
};
use prost::Message;
use std::collections::HashSet;

const PER_PAGE: u32 = 24;
const SUBSCRIPTIONS: u32 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Status {
    pub subscribed: bool,
    pub can_change: bool,
}

#[derive(Clone, Debug)]
pub struct Page {
    pub rows: Vec<Item>,
    pub more: bool,
}

/// Text and preview URLs are untrusted and still need the public browser's filters.
#[derive(Clone, Debug)]
pub struct Item {
    pub id: u64,
    pub title: String,
    pub creator: u64,
    pub image: Option<String>,
    pub summary: String,
    pub subscriptions: Option<u64>,
    pub views: Option<u64>,
    pub size: Option<u64>,
    pub updated: Option<u64>,
    pub tags: Vec<String>,
}

#[derive(Message)]
struct UserFiles {
    #[prost(fixed64, required, tag = "1")]
    owner: u64,
    #[prost(uint32, required, tag = "2")]
    app: u32,
    #[prost(uint32, required, tag = "4")]
    page: u32,
    #[prost(uint32, required, tag = "5")]
    per_page: u32,
    #[prost(string, required, tag = "6")]
    kind: String,
    #[prost(bool, required, tag = "19")]
    return_vote_data: bool,
    #[prost(bool, required, tag = "20")]
    return_tags: bool,
    #[prost(bool, required, tag = "21")]
    return_kv_tags: bool,
    #[prost(uint32, required, tag = "25")]
    start_index: u32,
    #[prost(int32, required, tag = "29")]
    language: i32,
    #[prost(bool, required, tag = "32")]
    strip_bbcode: bool,
}

#[derive(Message)]
struct UserFilesReply {
    #[prost(uint32, optional, tag = "1")]
    total: Option<u32>,
    #[prost(uint32, optional, tag = "2")]
    start_index: Option<u32>,
    #[prost(message, repeated, tag = "3")]
    files: Vec<File>,
}

#[derive(Message)]
struct Details {
    #[prost(fixed64, repeated, packed = "false", tag = "1")]
    ids: Vec<u64>,
    #[prost(bool, required, tag = "8")]
    short_description: bool,
    #[prost(bool, required, tag = "10")]
    include_for_sale_data: bool,
    #[prost(uint32, required, tag = "14")]
    app: u32,
}

#[derive(Message)]
struct DetailsReply {
    #[prost(message, repeated, tag = "1")]
    files: Vec<File>,
}

#[derive(Message)]
struct File {
    #[prost(uint32, tag = "1")]
    result: u32,
    #[prost(uint64, tag = "2")]
    id: u64,
    #[prost(fixed64, tag = "3")]
    creator: u64,
    #[prost(uint32, tag = "5")]
    consumer_app: u32,
    #[prost(uint64, optional, tag = "8")]
    size: Option<u64>,
    #[prost(string, optional, tag = "11")]
    preview_url: Option<String>,
    #[prost(string, tag = "16")]
    title: String,
    #[prost(string, tag = "18")]
    summary: String,
    #[prost(uint32, optional, tag = "20")]
    updated: Option<u32>,
    #[prost(bool, optional, tag = "28")]
    banned: Option<bool>,
    #[prost(bool, tag = "32")]
    incompatible: bool,
    #[prost(uint32, optional, tag = "34")]
    file_type: Option<u32>,
    #[prost(bool, optional, tag = "35")]
    can_subscribe: Option<bool>,
    #[prost(uint32, optional, tag = "36")]
    subscriptions: Option<u32>,
    #[prost(uint32, optional, tag = "42")]
    views: Option<u32>,
    #[prost(message, repeated, tag = "52")]
    tags: Vec<Tag>,
    #[prost(message, optional, tag = "57")]
    sale: Option<Sale>,
}

#[derive(Message)]
struct Tag {
    #[prost(string, tag = "1")]
    name: String,
    #[prost(bool, tag = "2")]
    admin_only: bool,
    #[prost(string, optional, tag = "3")]
    display_name: Option<String>,
}

#[derive(Message)]
struct Sale {
    #[prost(bool, tag = "1")]
    for_sale: bool,
    #[prost(uint32, tag = "2")]
    price: u32,
    #[prost(int32, tag = "3")]
    status: i32,
    #[prost(uint32, tag = "4")]
    floor: u32,
    #[prost(bool, tag = "5")]
    pay_what_you_want: bool,
}

#[derive(Message)]
struct Membership {
    #[prost(uint32, required, tag = "1")]
    app: u32,
    #[prost(fixed64, repeated, packed = "false", tag = "2")]
    ids: Vec<u64>,
    #[prost(uint32, required, tag = "3")]
    list_type: u32,
}

#[derive(Message)]
struct MembershipReply {
    #[prost(message, repeated, tag = "1")]
    files: Vec<InList>,
}

#[derive(Message)]
struct InList {
    #[prost(fixed64, tag = "1")]
    id: u64,
    #[prost(bool, optional, tag = "2")]
    subscribed: Option<bool>,
}

#[derive(Message)]
struct CanSubscribe {
    #[prost(uint64, required, tag = "1")]
    id: u64,
}

#[derive(Message)]
struct CanSubscribeReply {
    #[prost(bool, optional, tag = "1")]
    allowed: Option<bool>,
}

// Subscribe/Unsubscribe use a varint ID, unlike GetDetails and the membership query.
#[derive(Message)]
struct Edit {
    #[prost(uint64, required, tag = "1")]
    id: u64,
    #[prost(uint32, required, tag = "2")]
    list_type: u32,
    #[prost(int32, required, tag = "3")]
    app: i32,
    #[prost(bool, required, tag = "4")]
    notify_client: bool,
    #[prost(bool, optional, tag = "5")]
    include_dependencies: Option<bool>,
}

#[derive(Message)]
struct Empty {}

fn valid_app(app: u32) -> bool {
    (1..=i32::MAX as u32).contains(&app)
}

fn valid_file(id: u64) -> bool {
    !matches!(id, 0 | u64::MAX)
}

impl UserFiles {
    fn new(owner: u64, app: u32, page: usize) -> Result<Self, Failure> {
        if !valid_app(app) {
            return Err(Failure::Unconfirmed);
        }
        let page = u32::try_from(page).map_err(|_| Failure::Unconfirmed)?;
        let start_index = page.checked_mul(PER_PAGE).ok_or(Failure::Unconfirmed)?;
        Ok(Self {
            owner,
            app,
            page: page + 1,
            per_page: PER_PAGE,
            kind: "mysubscriptions".into(),
            return_vote_data: false,
            return_tags: true,
            return_kv_tags: false,
            start_index,
            language: 8, // Russian
            strip_bbcode: true,
        })
    }

    fn page(&self, reply: UserFilesReply) -> Result<Page, Failure> {
        let total = reply.total.ok_or(Failure::Unconfirmed)?;
        if reply
            .start_index
            .is_some_and(|start| start != self.start_index)
            || reply.files.len() > self.per_page as usize
            || reply.files.len() > total.saturating_sub(self.start_index) as usize
        {
            return Err(Failure::Unconfirmed);
        }
        let mut ids = HashSet::new();
        let mut rows = Vec::new();
        for file in reply.files {
            // Steam may retain a deleted/private file's slot. Never render its metadata.
            if file.result > 1 {
                continue;
            }
            if file.result != 1
                || file.consumer_app != self.app
                || !valid_file(file.id)
                || !ids.insert(file.id)
            {
                return Err(Failure::Unconfirmed);
            }
            if file.banned != Some(false)
                || !is_person(file.creator)
                || file.title.trim().is_empty()
            {
                continue;
            }
            rows.push(Item {
                id: file.id,
                title: file.title,
                creator: file.creator,
                image: file.preview_url,
                summary: file.summary,
                subscriptions: file.subscriptions.map(u64::from),
                views: file.views.map(u64::from),
                size: file.size.filter(|&s| s > 0),
                updated: file.updated.filter(|&t| t > 0).map(u64::from),
                tags: file
                    .tags
                    .into_iter()
                    .filter(|t| !t.admin_only)
                    .take(12)
                    .map(|t| t.display_name.unwrap_or(t.name))
                    .collect(),
            });
        }
        Ok(Page {
            rows,
            more: total.saturating_sub(self.start_index) > self.per_page,
        })
    }
}

impl DetailsReply {
    fn verified(self, app: u32, id: u64) -> Result<File, Failure> {
        let [file]: [File; 1] = self.files.try_into().map_err(|_| Failure::Unconfirmed)?;
        if file.result != 1 || file.id != id || file.consumer_app != app || !is_person(file.creator)
        {
            return Err(Failure::Unconfirmed);
        }
        Ok(file)
    }
}

impl File {
    fn editable(&self) -> bool {
        // EWorkshopFileTypeCommunity only. Steam can report workshop_file=false
        // even for normal subscribable items. Use file_type and can_subscribe.
        self.file_type == Some(0)
            && self.banned == Some(false)
            && !self.incompatible
            && self.sale.as_ref().is_none_or(|s| {
                !s.for_sale && s.price == 0 && s.status == 0 && s.floor == 0 && !s.pay_what_you_want
            })
    }
}

impl MembershipReply {
    fn status(&self, id: u64) -> Result<bool, Failure> {
        match self.files.as_slice() {
            [file] if file.id == id => file.subscribed.ok_or(Failure::Unconfirmed),
            _ => Err(Failure::Unconfirmed),
        }
    }
}

impl Status {
    fn confirmed(self, requested: bool) -> Result<Self, Failure> {
        (self.subscribed == requested)
            .then_some(self)
            .ok_or(Failure::Unconfirmed)
    }

    fn edit(
        self,
        app: u32,
        id: u64,
        subscribe: bool,
    ) -> Result<Option<(&'static str, Edit)>, Failure> {
        if self.subscribed == subscribe {
            return Ok(None);
        }
        if !self.can_change {
            return Err(Failure::Unconfirmed);
        }
        let method = if subscribe {
            "PublishedFile.Subscribe#1"
        } else {
            "PublishedFile.Unsubscribe#1"
        };
        Ok(Some((
            method,
            Edit {
                id,
                list_type: SUBSCRIPTIONS,
                app: app as i32,
                notify_client: true,
                include_dependencies: subscribe.then_some(false),
            },
        )))
    }
}

impl Wishlist {
    pub async fn workshop_subscriptions(
        &self,
        owner: u64,
        app: u32,
        page: usize,
    ) -> Result<Page, Failure> {
        let query = UserFiles::new(owner, app, page)?;
        let reply = timeout(
            Duration::from_secs(12),
            self.call(owner, "PublishedFile.GetUserFiles#1", &query),
        )
        .await
        .map_err(|_| Failure::Unconfirmed)??;
        query.page(reply)
    }

    async fn workshop_member(&self, owner: u64, app: u32, id: u64) -> Result<bool, Failure> {
        let query = Membership {
            app,
            ids: vec![id],
            list_type: SUBSCRIPTIONS,
        };
        self.call::<MembershipReply>(owner, "PublishedFile.AreFilesInSubscriptionList#1", &query)
            .await?
            .status(id)
    }

    pub async fn workshop_status(&self, owner: u64, app: u32, id: u64) -> Result<Status, Failure> {
        if !valid_app(app) || !valid_file(id) {
            return Err(Failure::Unconfirmed);
        }
        timeout(Duration::from_secs(12), async {
            let query = Details {
                ids: vec![id],
                short_description: true,
                include_for_sale_data: true,
                app,
            };
            let (details, subscribed) = tokio::try_join!(
                self.call::<DetailsReply>(owner, "PublishedFile.GetDetails#1", &query),
                self.workshop_member(owner, app, id),
            )?;
            let file = details.verified(app, id)?;
            let can_change = match file.can_subscribe {
                _ if !file.editable() => false,
                _ if subscribed => true,
                Some(allowed) => allowed,
                None => {
                    let reply: CanSubscribeReply = self
                        .call(owner, "PublishedFile.CanSubscribe#1", &CanSubscribe { id })
                        .await?;
                    reply.allowed == Some(true)
                }
            };
            Ok(Status {
                subscribed,
                can_change,
            })
        })
        .await
        .map_err(|_| Failure::Unconfirmed)?
    }

    /// Only call after user confirmation. Check again in the bound login, issue
    /// at most one edit, and require a fresh, explicit matching membership reply.
    pub async fn workshop_set(
        &self,
        owner: u64,
        app: u32,
        id: u64,
        subscribe: bool,
    ) -> Result<Status, Failure> {
        timeout(Duration::from_secs(20), async {
            let current = self.workshop_status(owner, app, id).await?;
            let Some((method, edit)) = current.edit(app, id, subscribe)? else {
                return Ok(current);
            };
            self.call::<Empty>(owner, method, &edit).await?;
            self.workshop_status(owner, app, id)
                .await
                .map_err(|_| Failure::Unconfirmed)?
                .confirmed(subscribe)
        })
        .await
        .map_err(|_| Failure::Unconfirmed)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: u64 = 0x0110_0001_0000_0012;

    fn file() -> File {
        File {
            result: 1,
            id: 150,
            creator: OWNER + 1,
            consumer_app: 440,
            title: "Test map".into(),
            file_type: Some(0),
            banned: Some(false),
            can_subscribe: Some(true),
            ..Default::default()
        }
    }

    #[test]
    fn only_a_matching_explicit_membership_is_authoritative() {
        let query = Membership {
            app: 440,
            ids: vec![150],
            list_type: SUBSCRIPTIONS,
        };
        assert_eq!(
            query.encode_to_vec(),
            [8, 184, 3, 17, 150, 0, 0, 0, 0, 0, 0, 0, 24, 1]
        );
        let mut reply =
            MembershipReply::decode(&[10, 11, 9, 150, 0, 0, 0, 0, 0, 0, 0, 16, 0][..]).unwrap();
        assert_eq!(reply.status(150), Ok(false));
        assert_eq!(reply.status(151), Err(Failure::Unconfirmed));
        reply.files[0].subscribed = Some(true);
        assert_eq!(reply.status(150), Ok(true));
        reply.files.push(InList {
            id: 150,
            subscribed: Some(true),
        });
        assert_eq!(reply.status(150), Err(Failure::Unconfirmed));
        reply.files.remove(0);
        reply.files[0].subscribed = None;
        assert_eq!(reply.status(150), Err(Failure::Unconfirmed));
        reply.files.clear();
        assert_eq!(reply.status(150), Err(Failure::Unconfirmed));
    }

    #[test]
    fn only_verified_community_files_of_the_consumer_app_are_editable() {
        let verify = |files| DetailsReply { files }.verified(440, 150);
        // GetDetails can set workshop_file=false on an ordinary Community item.
        // https://github.com/Nexus-Mods/NexusMods.App/issues/324
        let mut community = file();
        community
            .merge(&[184, 1, 0, 224, 1, 0, 144, 2, 0, 152, 2, 1][..])
            .unwrap();
        assert!(verify(vec![community]).unwrap().editable());
        assert!(verify(vec![file(), file()]).is_err());
        for bad in [
            File { id: 149, ..file() },
            File {
                consumer_app: 730,
                ..file()
            },
            File {
                creator: 0,
                ..file()
            },
            File {
                result: 15,
                ..file()
            },
        ] {
            assert!(verify(vec![bad]).is_err());
        }
        for blocked in [
            File {
                file_type: None,
                ..file()
            },
            File {
                file_type: Some(2),
                ..file()
            },
            File {
                file_type: Some(1),
                ..file()
            },
            File {
                banned: Some(true),
                ..file()
            },
            File {
                banned: None,
                ..file()
            },
            File {
                incompatible: true,
                ..file()
            },
            File {
                sale: Some(Sale {
                    price: 2,
                    ..Default::default()
                }),
                ..file()
            },
            File {
                sale: Some(Sale {
                    for_sale: true,
                    ..Default::default()
                }),
                ..file()
            },
        ] {
            assert!(!blocked.editable());
        }
    }

    #[test]
    fn edit_one_file_only_and_require_the_requested_state() {
        for subscribe in [true, false] {
            let before = Status {
                subscribed: !subscribe,
                can_change: true,
            };
            let (method, query) = before.edit(440, 150, subscribe).unwrap().unwrap();
            if subscribe {
                assert_eq!(method, "PublishedFile.Subscribe#1");
                assert_eq!(
                    query.encode_to_vec(),
                    [8, 150, 1, 16, 1, 24, 184, 3, 32, 1, 40, 0]
                );
            } else {
                assert_eq!(method, "PublishedFile.Unsubscribe#1");
                assert_eq!(query.encode_to_vec(), [8, 150, 1, 16, 1, 24, 184, 3, 32, 1]);
            }
            assert!(before.edit(440, 150, !subscribe).unwrap().is_none());
            assert!(
                Status {
                    can_change: false,
                    ..before
                }
                .edit(440, 150, subscribe)
                .is_err()
            );
            assert_eq!(before.confirmed(subscribe), Err(Failure::Unconfirmed));
            let after = Status {
                subscribed: subscribe,
                ..before
            };
            assert_eq!(after.confirmed(subscribe), Ok(after));
        }
    }

    #[test]
    fn private_listing_uses_the_bound_account_and_checked_pagination() {
        assert!(UserFiles::new(OWNER, 440, usize::MAX).is_err());
        assert!(UserFiles::new(OWNER, u32::MAX, 0).is_err());
        assert!(!valid_file(0) && !valid_file(u64::MAX));
        let query = UserFiles::new(OWNER, 440, 1).unwrap();
        assert_eq!(
            (query.owner, query.app, query.page, query.start_index),
            (OWNER, 440, 2, 24)
        );
        assert_eq!(query.kind, "mysubscriptions");
        let page = |files, start_index, total| {
            query.page(UserFilesReply {
                files,
                start_index,
                total,
            })
        };
        assert!(page(vec![], None, None).is_err());
        assert!(page(vec![file()], Some(0), Some(25)).is_err());
        assert!(page(vec![file(), file()], Some(24), Some(26)).is_err());
        assert!(
            page(
                vec![File {
                    consumer_app: 730,
                    ..file()
                }],
                Some(24),
                Some(25)
            )
            .is_err()
        );
        let last = page(vec![file()], Some(24), Some(25)).unwrap();
        assert!(!last.more);
        assert_eq!(last.rows[0].id, 150);
        let hidden = page(
            vec![File {
                result: 15,
                ..file()
            }],
            Some(24),
            Some(49),
        )
        .unwrap();
        assert!(hidden.more && hidden.rows.is_empty());
        let empty = UserFiles::new(OWNER, 440, 0)
            .unwrap()
            .page(UserFilesReply {
                total: Some(0),
                ..Default::default()
            })
            .unwrap();
        assert!(!empty.more && empty.rows.is_empty());
    }
}
