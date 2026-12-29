//! Profile threads on the authenticated Steam connection.
//! https://github.com/SteamTracking/Protobufs/blob/master/steam/steammessages_community.steamclient.proto
use crate::{
    discovery::{Discovery, Failure},
    is_person,
};
use prost::Message;

const PROFILE: u32 = 10;
const GET: &str = "Community.GetCommentThread#1";
const POST: &str = "Community.PostCommentToThread#1";
pub const PAGE_SIZE: u32 = 6;
pub const MAX_BYTES: usize = 1000;

#[derive(Clone, Default)]
pub struct Comment {
    pub id: u64,
    pub author: u64,
    pub name: String,
    pub avatar: String,
    pub timestamp: u32,
    pub text: String,
    pub upvotes: u32,
}

#[derive(Clone, Default)]
pub struct Page {
    pub comments: Vec<Comment>,
    pub start: u32,
    pub total: u32,
    pub can_post: bool,
    pub thread: u64,
}

fn displayable(text: &str) -> bool {
    !text.trim().is_empty()
        && !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
}

/// Check the exact UTF-8 payload. Never silently truncate a public post.
pub fn valid_text(text: &str) -> bool {
    text.len() <= MAX_BYTES && displayable(text)
}

#[derive(Message)]
struct Query {
    #[prost(fixed64, required, tag = "1")]
    profile: u64,
    #[prost(uint32, required, tag = "2")]
    kind: u32,
    #[prost(int32, required, tag = "6")]
    start: i32,
    #[prost(int32, required, tag = "7")]
    count: i32,
}

#[derive(Message)]
#[prost(skip_debug)]
struct Entry {
    #[prost(fixed64, tag = "1")]
    id: u64,
    #[prost(fixed64, tag = "2")]
    author: u64,
    #[prost(uint32, tag = "3")]
    timestamp: u32,
    #[prost(string, tag = "4")]
    text: String,
    #[prost(int32, tag = "5")]
    upvotes: i32,
    #[prost(bool, tag = "6")]
    hidden: bool,
    #[prost(bool, tag = "7")]
    hidden_by_user: bool,
    #[prost(bool, tag = "8")]
    deleted: bool,
}

#[derive(Message)]
#[prost(skip_debug)]
struct Thread {
    // Field 2 contains deleted comments and must never be shown.
    #[prost(message, repeated, tag = "1")]
    comments: Vec<Entry>,
    #[prost(fixed64, tag = "3")]
    profile: u64,
    #[prost(fixed64, tag = "4")]
    thread: u64,
    #[prost(int32, tag = "5")]
    start: i32,
    #[prost(int32, tag = "6")]
    count: i32,
    #[prost(int32, tag = "7")]
    total: i32,
    #[prost(bool, tag = "15")]
    can_post: bool,
    #[prost(uint32, optional, tag = "16")]
    kind: Option<u32>,
    #[prost(fixed64, tag = "17")]
    feature: u64,
    #[prost(fixed64, tag = "18")]
    feature2: u64,
}

#[derive(Message)]
#[prost(skip_debug)]
struct Post {
    #[prost(fixed64, required, tag = "1")]
    profile: u64,
    #[prost(uint32, required, tag = "2")]
    kind: u32,
    #[prost(string, required, tag = "6")]
    text: String,
    #[prost(bool, required, tag = "8")]
    suppress_notifications: bool,
}

#[derive(Message)]
struct Receipt {
    #[prost(fixed64, tag = "1")]
    comment: u64,
    #[prost(fixed64, tag = "2")]
    thread: u64,
}

impl Query {
    fn new(profile: u64, start: u32) -> Result<Self, Failure> {
        if !is_person(profile) || start > i32::MAX as u32 - PAGE_SIZE {
            return Err(Failure::Unconfirmed);
        }
        Ok(Self {
            profile,
            kind: PROFILE,
            start: start as i32,
            count: PAGE_SIZE as i32,
        })
    }

    fn page(&self, reply: Thread) -> Result<Page, Failure> {
        if reply.profile != self.profile
            || reply.kind.is_some_and(|kind| kind != self.kind)
            // Profile threads have no associated item. Steam Community's
            // InitializeCommentThread uses -1 for both empty features. In
            // fixed64 that is all ones; omitted protobuf fields decode as 0.
            || !matches!(reply.feature, 0 | u64::MAX)
            || !matches!(reply.feature2, 0 | u64::MAX)
            || reply.start != self.start
            || !(0..=self.count).contains(&reply.count)
            || reply.total < 0
            || reply.comments.len() > self.count as usize
            || reply.thread == u64::MAX
        {
            return Err(Failure::Unconfirmed);
        }
        let mut comments = Vec::<Comment>::new();
        for row in reply.comments {
            if row.deleted
                || row.hidden
                || row.hidden_by_user
                || matches!(row.id, 0 | u64::MAX)
                || !is_person(row.author)
                || row.timestamp == 0
                || !displayable(&row.text)
                || comments.iter().any(|c| c.id == row.id)
            {
                continue;
            }
            comments.push(Comment {
                id: row.id,
                author: row.author,
                timestamp: row.timestamp,
                text: row.text,
                upvotes: row.upvotes.max(0) as u32,
                ..Default::default()
            });
        }
        Ok(Page {
            comments,
            start: self.start as u32,
            total: reply.total as u32,
            can_post: reply.can_post,
            thread: reply.thread,
        })
    }
}

impl Receipt {
    fn confirmed(self, page: &Page) -> Result<u64, Failure> {
        // The server can allocate the thread when the first reply is posted.
        if matches!(self.comment, 0 | u64::MAX)
            || matches!(self.thread, 0 | u64::MAX)
            || (page.thread != self.thread && (page.thread != 0 || page.total != 0))
            || page.comments.iter().any(|c| c.id == self.comment)
        {
            return Err(Failure::Unconfirmed);
        }
        Ok(self.comment)
    }
}

impl Post {
    fn new(profile: u64, text: &str, page: &Page) -> Result<Self, Failure> {
        if !page.can_post || (page.thread == 0 && page.total > 0) {
            return Err(Failure::Unconfirmed);
        }
        Ok(Self {
            profile,
            kind: PROFILE,
            text: text.into(),
            suppress_notifications: true,
        })
    }
}

impl Discovery {
    async fn thread_page(&self, owner: u64, profile: u64, start: u32) -> Result<Page, Failure> {
        let query = Query::new(profile, start)?;
        query.page(self.read(owner, GET, &query).await?)
    }

    pub async fn profile_comments(
        &self,
        owner: u64,
        profile: u64,
        start: u32,
    ) -> Result<Page, Failure> {
        let mut page = self.thread_page(owner, profile, start).await?;
        let mut ids = Vec::new();
        for row in &page.comments {
            if !ids.contains(&row.author) {
                ids.push(row.author);
            }
        }
        if !ids.is_empty() {
            let authors = match self.profile_people(owner, &ids).await {
                Ok(authors) => authors,
                Err(Failure::Disconnected) => return Err(Failure::Disconnected),
                Err(_) => return Ok(page),
            };
            for row in &mut page.comments {
                if let Some(person) = authors.iter().find(|p| p.id == row.author) {
                    row.name.clone_from(&person.name);
                    row.avatar.clone_from(&person.avatar);
                }
            }
        }
        Ok(page)
    }

    /// Call once after explicit confirmation. An uncertain reply may still mean
    /// that Steam published the text. Refresh the thread before offering a retry.
    pub async fn post_profile_comment(
        &self,
        owner: u64,
        profile: u64,
        text: &str,
    ) -> Result<u64, Failure> {
        if !valid_text(text) {
            return Err(Failure::Unconfirmed);
        }
        let page = self.thread_page(owner, profile, 0).await?;
        let request = Post::new(profile, text, &page)?;
        let receipt: Receipt = self.read(owner, POST, &request).await?;
        receipt.confirmed(&page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILE_ID: u64 = 0x0110_0001_0000_0002;

    fn entry(id: u64) -> Entry {
        Entry {
            id,
            author: PROFILE_ID + 1,
            timestamp: 1_700_000_000,
            text: "Отличный профиль!".into(),
            upvotes: 3,
            ..Default::default()
        }
    }

    fn reply() -> Thread {
        Thread {
            profile: PROFILE_ID,
            kind: Some(PROFILE),
            thread: 40,
            total: 15,
            comments: vec![entry(12)],
            ..Default::default()
        }
    }

    #[test]
    fn profile_query_is_bounded_and_excludes_deleted_comments() {
        let query = Query::new(PROFILE_ID, 6).unwrap();
        assert_eq!(
            query.encode_to_vec(),
            [9, 2, 0, 0, 0, 1, 0, 16, 1, 16, 10, 48, 6, 56, 6]
        );
        for id in [0, 1, PROFILE_ID - 2, u64::MAX] {
            assert!(Query::new(id, 0).is_err());
        }
        assert!(Query::new(PROFILE_ID, i32::MAX as u32).is_err());
        assert!(Query::new(PROFILE_ID, u32::MAX).is_err());
    }

    #[test]
    fn profile_threads_accept_absent_and_minus_one_features_on_the_wire() {
        let query = Query::new(PROFILE_ID, 0).unwrap();
        let mut wire = Thread {
            count: PAGE_SIZE as i32,
            total: 20,
            comments: (1..=6).map(entry).collect(),
            ..reply()
        }
        .encode_to_vec();
        // Field 17 (gidfeature) and field 18 (gidfeature2), wire type 1.
        // Exercise both optional fields independently of the local encoder.
        for key in [0x89, 0x91] {
            wire.extend([key, 0x01]);
            wire.extend([0xff; 8]);
            let page = query.page(Thread::decode(&*wire).unwrap()).unwrap();
            assert_eq!((page.thread, page.start, page.total), (40, 0, 20));
            assert_eq!(page.comments.len(), PAGE_SIZE as usize);
            assert!(!page.can_post);
        }
        for invalid in [
            Thread {
                feature: 1,
                feature2: u64::MAX,
                ..reply()
            },
            Thread {
                feature: u64::MAX,
                feature2: u64::MAX - 1,
                ..reply()
            },
            Thread {
                profile: PROFILE_ID + 1,
                feature: u64::MAX,
                feature2: u64::MAX,
                ..reply()
            },
        ] {
            assert!(query.page(invalid).is_err());
        }
    }

    #[test]
    fn page_requires_matching_profile_offset_and_thread_kind() {
        let query = Query::new(PROFILE_ID, 0).unwrap();
        for invalid in [
            Thread {
                profile: PROFILE_ID + 1,
                ..reply()
            },
            Thread {
                kind: Some(11),
                ..reply()
            },
            Thread {
                start: 6,
                ..reply()
            },
            Thread {
                feature: 4,
                ..reply()
            },
            Thread {
                feature2: 5,
                ..reply()
            },
            Thread {
                count: -1,
                ..reply()
            },
            Thread {
                total: -1,
                ..reply()
            },
            Thread {
                comments: (1..=7).map(entry).collect(),
                ..reply()
            },
            Thread::default(),
        ] {
            assert!(query.page(invalid).is_err());
        }
    }

    #[test]
    fn only_distinct_visible_user_comments_survive_decoding() {
        let mut data = reply();
        data.comments.extend([
            Entry {
                deleted: true,
                ..entry(11)
            },
            Entry {
                hidden: true,
                ..entry(10)
            },
            Entry {
                hidden_by_user: true,
                ..entry(9)
            },
            Entry {
                author: 0,
                ..entry(8)
            },
            entry(12),
        ]);
        let mut wire = data.encode_to_vec();
        let deleted = entry(7).encode_to_vec();
        wire.extend([18, deleted.len() as u8]);
        wire.extend(deleted);
        let decoded = Thread::decode(&*wire).unwrap();
        let page = Query::new(PROFILE_ID, 0).unwrap().page(decoded).unwrap();
        assert_eq!(page.total, 15);
        assert_eq!(page.comments.len(), 1);
        let row = &page.comments[0];
        assert_eq!((row.id, row.author), (12, PROFILE_ID + 1));
        assert_eq!((row.timestamp, row.upvotes), (1_700_000_000, 3));
        assert_eq!(row.text, "Отличный профиль!");
        assert!(!page.can_post);
        assert!(Post::new(PROFILE_ID, "hi", &page).is_err());
    }

    #[test]
    fn posts_require_explicit_permission_and_a_new_matching_receipt() {
        let page = Page {
            can_post: true,
            ..Query::new(PROFILE_ID, 0).unwrap().page(reply()).unwrap()
        };
        assert_eq!(
            Post::new(PROFILE_ID, "hi", &page).unwrap().encode_to_vec(),
            [9, 2, 0, 0, 0, 1, 0, 16, 1, 16, 10, 50, 2, 104, 105, 64, 1]
        );
        let check = |comment, thread| Receipt { comment, thread }.confirmed(&page);
        assert_eq!(check(13, 40), Ok(13));
        assert!(check(12, 40).is_err());
        assert!(check(13, 41).is_err());
        assert!(check(0, 40).is_err());
        assert!(check(13, 0).is_err());
        let first = Receipt {
            comment: 1,
            thread: 40,
        };
        assert_eq!(first.confirmed(&Page::default()), Ok(1));
    }

    #[test]
    fn comment_text_limit_uses_utf8_bytes() {
        assert!(valid_text("Привет!\nСпасибо за игру 🎮"));
        assert!(valid_text(&"ю".repeat(MAX_BYTES / 2)));
        assert!(!valid_text(&"ю".repeat(MAX_BYTES / 2 + 1)));
        assert!(!valid_text("Привет\0"));
        assert!(!valid_text("\t\n "));
    }
}
