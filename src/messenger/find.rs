//! Window-local search in the loaded rows of one conversation.
use super::{
    epic,
    invite::{self, Invite, InviteLabel},
    ChatMessage, Editor, Launcher,
};
use std::collections::HashMap;

pub(super) const LIMIT: usize = 128;
type Stamp = (u32, u32);

fn stamp(row: &ChatMessage) -> Stamp {
    (row.timestamp, row.ordinal)
}

// A card can gain or lose its visible game title without a new chat message.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Library {
    session: u64,
    revision: u64,
    games: usize,
    visibility: [usize; 5],
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Steam(Stamp),
    Epic(String),
}

#[derive(Default)]
pub(super) struct Find {
    pub(super) editor: Editor,
    query: String,
    library: Option<Library>,
    scanned: usize,
    tail: Option<Stamp>,
    // Keep only indices and stable message IDs, never a second copy of history.
    hits: Vec<(usize, Key)>,
    epic_revision: Option<u64>,
    cursor: usize,
}

impl Find {
    // Epic can replace a full page in place, edit text, or evict the head.
    // Preserve selection by opaque event ID, never by date or list position.
    pub(super) fn sync_epic(&mut self, history: &epic::History) -> bool {
        let query = self.editor.text.trim();
        let changed = self.query != query;
        if !changed && self.epic_revision == Some(history.revision) {
            return false;
        }
        let previous = self.hits.get(self.cursor).map(|(_, key)| key.clone());
        self.hits.clear();
        self.cursor = 0;
        self.epic_revision = Some(history.revision);
        query.clone_into(&mut self.query);
        if query.is_empty() {
            return false;
        }
        let folded = query.to_lowercase();
        let terms: Vec<_> = folded.split_whitespace().collect();
        for (index, row) in history.rows.iter().enumerate() {
            // Treat Epic as plain text, never as Steam rich messages.
            let text = row.text.to_lowercase();
            if terms.iter().all(|&part| text.contains(part)) {
                self.hits.push((index, Key::Epic(row.id.clone())));
            }
        }
        if !changed {
            if let Some(i) = self
                .hits
                .iter()
                .position(|(_, key)| Some(key) == previous.as_ref())
            {
                self.cursor = i;
                return false;
            }
        }
        self.cursor = self.hits.len().saturating_sub(1);
        !self.hits.is_empty()
    }

    /// True when the caller should reveal a new selection. History backfill
    /// preserves the viewport itself, so don't re-center a surviving hit.
    pub(super) fn sync(&mut self, app: &Launcher, rows: &[ChatMessage]) -> bool {
        let rt = &app.rt;
        let library = (app.demo || app.chat_profile().is_some()).then(|| Library {
            session: rt.session,
            revision: rt.revision,
            games: app.games.len(),
            visibility: [
                rt.prefs.private.len(),
                rt.prefs.hidden.len(),
                rt.hidden_steam.len(),
                rt.blocked_apps.len(),
                rt.blocked_names.len(),
            ],
        });
        self.update(rows, library, |id| {
            invite::matching_game(app, id).map(|(_, game)| game.title.as_str())
        })
    }

    fn update<'a>(
        &mut self,
        rows: &[ChatMessage],
        library: Option<Library>,
        title: impl Fn(u32) -> Option<&'a str>,
    ) -> bool {
        let query = self.editor.text.trim();
        let changed = self.query != query;
        // Thread::merge inserts immutable rows in timestamp/ordinal order.
        // If the previous tail hasn't moved, only the suffix can be new.
        let append = !changed
            && self.library == library
            && self.scanned <= rows.len()
            && rows[..self.scanned].last().map(stamp) == self.tail;
        if append && self.scanned == rows.len() {
            return false;
        }
        let previous = self.hits.get(self.cursor).map(|(_, key)| key.clone());
        if !append {
            self.scanned = 0;
            self.hits.clear();
        }
        if changed {
            query.clone_into(&mut self.query);
        }
        self.library = library;
        let start = self.scanned;
        self.scanned = rows.len();
        self.tail = rows.last().map(stamp);
        if query.is_empty() {
            self.cursor = 0;
            return false;
        }

        let folded = query.to_lowercase();
        let terms: Vec<_> = folded.split_whitespace().collect();
        let mut titles = HashMap::new();
        for (index, row) in rows.iter().enumerate().skip(start) {
            let body = row.message.trim();
            if body.is_empty() {
                continue;
            }
            // Never index lobby addresses, commands or Remote Play parameters.
            let text = if let Some(invite) = Invite::parse(body) {
                let game = library
                    .and(invite.app)
                    .and_then(|id| *titles.entry(id).or_insert_with(|| title(id)));
                format!("{} {}", invite.title(), game.unwrap_or_default()).to_lowercase()
            } else {
                body.to_lowercase()
            };
            if terms.iter().all(|&part| text.contains(part)) {
                self.hits.push((index, Key::Steam(stamp(row))));
            }
        }

        if !changed {
            if let Some(cursor) =
                previous.and_then(|id| self.hits.binary_search_by(|(_, key)| key.cmp(&id)).ok())
            {
                self.cursor = cursor;
                return false;
            }
        }
        self.cursor = self.hits.len().saturating_sub(1);
        !self.hits.is_empty()
    }

    pub(super) fn selected(&self) -> Option<usize> {
        self.hits.get(self.cursor).map(|&(index, _)| index)
    }

    pub(super) fn matches(&self, index: usize) -> bool {
        self.hits.binary_search_by_key(&index, |&(i, _)| i).is_ok()
    }

    pub(super) fn position(&self) -> (usize, usize) {
        (self.hits.len() - self.cursor, self.hits.len())
    }

    pub(super) fn step(&mut self, older: bool) {
        let count = self.hits.len();
        if count > 0 {
            self.cursor = if older {
                self.cursor.checked_sub(1).unwrap_or(count - 1)
            } else {
                (self.cursor + 1) % count
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(timestamp: u32, ordinal: u32, body: &str) -> ChatMessage {
        ChatMessage {
            steamid: 42,
            timestamp,
            ordinal,
            message: body.into(),
            from_local: ordinal == 1,
        }
    }

    #[test]
    fn partial_words_match_in_one_row_and_replacing_the_query_resets_the_cursor() {
        let rows = [
            row(10, 0, "   "),
            row(11, 0, "Играем\nсегодня в Portal?"),
            row(11, 1, "PORTAL"),
            row(12, 0, "ИГРАЕМ завтра"),
        ];
        let mut find = Find::default();
        assert!(find.editor.replace("  PorT  граЕ  ", LIMIT));
        assert!(find.update(&rows, None, |_| None));
        assert_eq!(find.selected(), Some(1));
        assert_eq!(find.position(), (1, 1));
        assert!(!find.matches(0) && find.matches(1) && !find.matches(2));
        find.editor.select_all();
        assert!(find.editor.replace("пусто", LIMIT));
        assert!(!find.update(&rows, None, |_| None));
        find.step(false);
        assert_eq!(find.position(), (0, 0));
        assert_eq!(find.selected(), None);
        find.editor.select_all();
        assert!(find.editor.replace("ИГРА", LIMIT));
        assert!(find.update(&rows, None, |_| None));
        assert_eq!(find.selected(), Some(3));
        find.step(true);
        assert_eq!(find.selected(), Some(1));
        find.editor.select_all();
        assert!(find.editor.replace("  ", LIMIT));
        assert!(!find.update(&rows, None, |_| None));
        assert_eq!(find.position(), (0, 0));
    }

    #[test]
    fn cycling_backfill_and_live_replies_preserve_the_exact_message() {
        let mut find = Find::default();
        find.editor.text = "да".into();
        let mut rows = vec![row(10, 1, "Да"), row(10, 2, "да")];
        assert!(find.update(&rows, None, |_| None));
        assert_eq!(find.selected(), Some(1));
        find.step(true);
        assert_eq!(find.position(), (2, 2));
        find.step(true);
        assert_eq!(find.selected(), Some(1));
        find.step(false);
        assert_eq!(find.selected(), Some(0));
        rows.insert(0, row(9, 0, "ДА"));
        assert!(!find.update(&rows, None, |_| None));
        assert_eq!(find.selected(), Some(1));
        rows.push(row(11, 0, "Да!"));
        assert!(!find.update(&rows, None, |_| None));
        assert_eq!(find.position(), (3, 4));
        assert_eq!(find.selected(), Some(1));
        find.step(false);
        assert_eq!(find.selected(), Some(2));
    }

    #[test]
    fn invitations_expose_only_visible_titles_and_skip_unchanged_rows() {
        let mut rows = vec![
            row(1, 0, r#"[gameinvite appid="12" connect="secret"]"#),
            row(2, 0, "steam://joinlobby/12/123456789/42"),
        ];
        let library = Some(Library {
            session: 1,
            revision: 1,
            games: 1,
            visibility: [0; 5],
        });
        let mut find = Find::default();
        find.editor.text = "приглаш RAID".into();
        assert!(find.update(&rows, library, |_| Some("Arc Raiders")));
        assert_eq!(find.position(), (1, 2));
        assert!(!find.update(&rows, library, |_| panic!("unchanged")));
        rows.push(row(3, 0, "завтра"));
        assert!(!find.update(&rows, library, |_| panic!("append only")));
        assert!(!find.update(&rows, None, |_| panic!("private")));
        assert_eq!(find.position(), (0, 0));
        for transport in ["secret", "appid", "123456789", "steam://"] {
            find.editor.text = transport.into();
            assert!(!find.update(&rows, library, |_| Some("Arc Raiders")));
            assert_eq!(find.position(), (0, 0));
        }
    }
}
