//! Short-lived, window-local cache for switching between Epic conversations.
//! Only complete verified head pages can be reused. Scrolled pages and
//! filtered reads are deliberately excluded, even when the app is offline.
use super::*;

const LIMIT: usize = 8;
const TTL: Duration = Duration::from_secs(60);

impl History {
    pub(super) fn reusable(&self, now: Instant) -> bool {
        self.ready()
            && self.refresh.enabled
            && self.refresh.missed == 0
            && !self.pages.expanded
            && self.pages.conversation.is_some()
            && (1..=PAGE_ROWS).contains(&self.rows.len())
            && self
                .refresh
                .verified
                .is_some_and(|time| now.saturating_duration_since(time) < TTL)
            && self
                .rows
                .first()
                .is_some_and(|row| library::now().saturating_sub(row.timestamp) <= 30 * 86400)
    }

    pub(super) fn preview_only(&mut self) {
        self.rows = self.rows.pop().into_iter().collect();
        self.pages = Pages::default();
        self.refresh.verified = None;
    }

    pub(super) fn update_recent(&mut self, page: epic_chat::Page, auto: bool) {
        // A background notification can update a preview but cannot turn
        // an evicted one back into a full conversation.
        let keep =
            auto && self.reusable(Instant::now()) && self.pages.conversation == page.conversation;
        self.rows = page.rows;
        self.revision = self.revision.wrapping_add(1);
        if keep && self.rows.len() <= PAGE_ROWS {
            self.pages.older = page.older;
            self.refresh.verified = Some(Instant::now());
        } else {
            self.preview_only();
        }
    }
}

impl Messenger {
    pub(in crate::messenger) fn limit_epic_pages(&mut self, auto: bool) {
        let now = Instant::now();
        let mut pages = Vec::new();
        for (&peer, h) in &mut self.epic_recent {
            // Never displace an in-flight send or the receipt of an
            // unconfirmed send. Only the matching POST can resolve it.
            if !h.ready() || h.refresh.verified.is_none() {
                continue;
            }
            if auto && h.reusable(now) {
                pages.push((h.refresh.verified, peer));
            } else {
                h.preview_only();
            }
        }
        if pages.len() > LIMIT {
            pages.sort_unstable_by_key(|(verified, _)| Reverse(*verified));
            for (_, peer) in &pages[LIMIT..] {
                if let Some(h) = self.epic_recent.get_mut(peer) {
                    h.preview_only();
                }
            }
        }
    }
}
