//! Prefer unseen games, then revisit the oldest. Only visible cards enter history.
use super::{library, Instant, Launcher, Page, P};
use std::collections::{hash_map::RandomState, HashMap, HashSet};
use std::hash::{BuildHasher, DefaultHasher, Hash, Hasher};
const LIMIT: usize = 4096;
const WEEK: u64 = 7 * 86400;
pub type Seen = (String, u64, u64);
#[derive(Default)]
pub struct Curation {
    rows: Vec<Selection>,
    pub dirty: bool,
    pub animating: bool,
    pub history: Vec<Seen>,
}
struct Selection {
    page: Page,
    genre: usize,
    version: usize,
    personal: bool,
    keys: Vec<String>,
    pool_len: usize,
    columns: usize,
    order: Vec<u64>,
    start: Instant,
}

// Only the shop's personal row receives a ranked feed. Other suggestions
// change order as friends go online, which must not advance their history.
fn feed_order(page: Page, personal: bool, items: &[(String, u64)]) -> Vec<u64> {
    if page != P::Shop || !personal {
        return Vec::new();
    }
    items
        .iter()
        .map(|item| {
            let mut h = DefaultHasher::new();
            item.hash(&mut h);
            h.finish()
        })
        .collect()
}

impl Selection {
    fn same_feed(&self, order: &[u64]) -> bool {
        if order.len() >= self.order.len() {
            return self.order == order;
        }
        // Earlier sections may reserve a few cards as the viewport changes.
        // Keep the original ranking so restoring those cards is also stable.
        let mut previous = self.order.iter();
        order.iter().all(|id| previous.any(|v| v == id))
    }
}
impl Curation {
    pub fn is_presented(&self, page: Page, id: &str) -> bool {
        self.rows
            .iter()
            .any(|r| r.page == page && r.personal && r.keys.iter().any(|key| key == id))
    }
    pub fn reset(&mut self, history: Vec<Seen>) {
        *self = Self {
            history,
            ..Default::default()
        };
    }
    pub fn choose(
        &mut self,
        page: Page,
        genre: usize,
        version: usize,
        personal: bool,
        items: &[(String, u64)],
        cols: usize,
        animated: bool,
    ) -> Vec<(usize, f32)> {
        if cols == 0 {
            return vec![];
        }
        let now = library::now();
        let index = self
            .rows
            .iter()
            .position(|row| row.page == page && row.personal == personal && row.genre == genre);
        let order = feed_order(page, personal, items);
        let previous = index
            .map(|n| &self.rows[n])
            .filter(|r| r.version == version && r.start.elapsed().as_secs() < 7200);
        let same_feed = previous.is_some_and(|r| r.same_feed(&order));
        let same = previous.is_some_and(|r| {
            same_feed
                && r.columns == cols
                && (r.keys.len() >= cols || r.pool_len == items.len())
                && r.keys.iter().all(|k| items.iter().any(|i| &i.0 == k))
        });
        if !same {
            let keep = previous.is_some_and(|r| same_feed || r.columns != cols);
            let mut previous = index.map(|n| self.rows.remove(n));
            let mut keys = Vec::new();
            let mut start = Instant::now();
            let mut order = order;
            if let Some(row) = previous.as_mut().filter(|_| keep) {
                keys = std::mem::take(&mut row.keys);
                keys.retain(|key| items.iter().any(|i| i.0 == *key));
                start = row.start;
                if same_feed {
                    order = std::mem::take(&mut row.order);
                }
            }
            self.history
                .retain(|(_, _, stamp)| now.saturating_sub(*stamp) < WEEK);
            // History order also distinguishes successive requests within one second.
            let seen: HashMap<_, _> = self
                .history
                .iter()
                .enumerate()
                .map(|(position, (key, build, _))| (key.as_str(), (position, *build)))
                .collect();
            let mut used: HashSet<_> = keys.iter().map(String::as_str).collect();
            let state = RandomState::new();
            let jitter = match page {
                Page::Game(_) => 160,
                Page::Home => cols * 80,
                _ => cols * 240,
            };
            let mut pool: Vec<_> = items
                .iter()
                .enumerate()
                .filter(|(_, (key, _))| used.insert(key.as_str()))
                .map(|(rank, (key, build))| {
                    let last = seen
                        .get(key.as_str())
                        .filter(|(_, old)| build <= old)
                        .map(|&(position, _)| position);
                    let score = rank * 100 + state.hash_one(key) as usize % jitter;
                    (last, score, key, build)
                })
                .collect();
            pool.sort_unstable_by_key(|&(last, score, ..)| (last, score));
            // A small library fits on one row. Give another game the lead on shuffle.
            if keys.is_empty()
                && pool.len() > 1
                && pool.len() <= cols
                && pool[0].0.is_some()
                && previous.as_ref().and_then(|row| row.keys.first()) == Some(pool[0].2)
            {
                pool.rotate_left(1);
            }
            for (_, _, key, revision) in pool.into_iter().take(cols.saturating_sub(keys.len())) {
                keys.push(key.clone());
                self.history.retain(|v| &v.0 != key);
                self.history.push((key.clone(), *revision, now));
                self.dirty = true;
            }
            if self.history.len() > LIMIT {
                self.history.drain(..self.history.len() - LIMIT);
            }
            if self.rows.len() >= 24 {
                self.rows.remove(0);
            }
            self.rows.push(Selection {
                page,
                genre,
                version,
                personal,
                keys,
                pool_len: items.len(),
                columns: cols,
                order,
                start,
            });
        }
        let row = &self.rows[if same {
            index.unwrap()
        } else {
            self.rows.len() - 1
        }];
        let time = row.start.elapsed().as_secs_f32();
        let mut out = vec![];
        for (slot, key) in row.keys.iter().take(cols).enumerate() {
            let Some(pos) = items.iter().position(|o| &o.0 == key) else {
                continue;
            };
            let linear = if animated {
                ((time - slot as f32 * 0.026) / 0.28).clamp(0., 1.)
            } else {
                1.
            };
            self.animating |= linear < 1.;
            out.push((pos, 1. - (1. - linear).powi(4)));
        }
        out
    }
}
impl Launcher {
    pub fn draw_suggestions(
        &self,
        items: &[(String, u64)],
        cols: usize,
        personal: bool,
    ) -> Vec<(usize, f32)> {
        let version = if personal {
            self.studio.market
        } else {
            self.suggestion
        };
        let genre = if self.page == P::Shop && !personal {
            self.studio.genre
        } else {
            0
        };
        self.rt.curation.borrow_mut().choose(
            self.page,
            genre,
            version,
            personal,
            items,
            cols,
            self.motion,
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn catalog(len: usize) -> Vec<(String, u64)> {
        (0..len).map(|id| (format!("steam:{id}"), 0)).collect()
    }

    fn cards(deck: &mut Curation, items: &[(String, u64)], cols: usize) -> Vec<String> {
        deck.choose(P::Shop, 0, 0, true, items, cols, false)
            .into_iter()
            .map(|(i, _)| items[i].0.clone())
            .collect()
    }

    #[test]
    fn resizing_adds_only_unseen_titles_and_restores_the_same_row() {
        let mut deck = Curation::default();
        let pool = catalog(16);
        let initial = cards(&mut deck, &pool, 3);
        let first_view = deck.history.clone();
        let wider = cards(&mut deck, &pool, 5);
        assert_eq!(&wider[..3], initial);
        assert_eq!(wider.iter().collect::<HashSet<_>>().len(), 5);
        assert_eq!(&deck.history[..3], first_view);
        let history = deck.history.clone();
        deck.dirty = false;
        for _ in 0..3 {
            assert_eq!(cards(&mut deck, &pool, 3), initial);
            assert_eq!(cards(&mut deck, &pool, 5), wider);
        }
        assert!(!deck.dirty);
        assert_eq!(deck.history, history);
    }

    #[test]
    fn catalog_reorders_and_replacements_advance_once_without_repainting() {
        let mut deck = Curation::default();
        let mut pool = catalog(4);
        let first = cards(&mut deck, &pool, 2);
        pool.reverse();
        let second = cards(&mut deck, &pool, 2);
        assert_eq!(second.len(), 2);
        assert!(second.iter().all(|key| !first.contains(key)));
        assert_eq!(deck.history.len(), 4);
        let replace = pool.iter_mut().find(|row| row.0 == first[0]).unwrap();
        replace.0 = "epic:new".into();
        let third = cards(&mut deck, &pool, 2);
        assert!(third.iter().any(|key| key == "epic:new"));
        assert_eq!(third.len(), 2);
        assert_eq!(deck.history.len(), 5);
        deck.dirty = false;
        assert_eq!(cards(&mut deck, &pool, 2), third);
        assert!(!deck.dirty);
    }

    #[test]
    fn reserved_catalog_cards_do_not_reroll_the_other_slots() {
        let mut deck = Curation::default();
        let pool = catalog(15);
        let shown = cards(&mut deck, &pool, 3);
        let mut filtered = pool.clone();
        filtered.retain(|row| row.0 != shown[0]);
        let replacement = cards(&mut deck, &filtered, 3);
        assert_eq!(&replacement[..2], &shown[1..]);
        assert_eq!(deck.history.len(), 4);
        deck.dirty = false;
        for _ in 0..3 {
            assert_eq!(cards(&mut deck, &filtered, 3), replacement);
            assert_eq!(cards(&mut deck, &pool, 3), replacement);
        }
        assert!(!deck.dirty);
        filtered.retain(|row| replacement[..2].contains(&row.0));
        assert_eq!(cards(&mut deck, &filtered, 3), replacement[..2]);
        let restored = cards(&mut deck, &pool, 3);
        assert_eq!(&restored[..2], &replacement[..2]);
        assert_eq!(restored.len(), 3);
        assert_eq!(deck.history.len(), 5);
    }

    #[test]
    fn a_new_revision_takes_precedence_over_previously_seen_games() {
        let mut deck = Curation::default();
        let mut pool = catalog(2);
        deck.history.push(("steam:1".into(), 1, library::now()));
        deck.history.push(("steam:0".into(), 1, library::now()));
        pool[0].1 = 2;
        assert_eq!(cards(&mut deck, &pool, 1), ["steam:0"]);
        assert_eq!(deck.history.len(), 2);
        assert_eq!(deck.history[1].1, 2);
        deck.dirty = false;
        assert_eq!(cards(&mut deck, &pool, 1), ["steam:0"]);
        assert!(!deck.dirty);
    }

    #[test]
    fn no_repeats_between_sections_or_restarts() {
        let mut deck = Curation::default();
        let pool: Vec<_> = (0..135).map(|n| (n.to_string(), 0)).collect();
        let mut shown = HashSet::new();
        for n in 0..20 {
            for (i, t) in deck.choose(P::Shop, 0, n, n % 2 == 0, &pool, 5, false) {
                assert!(shown.insert(i));
                assert_eq!(t, 1.);
            }
        }
        assert_eq!(shown.len(), 100);
        deck.reset(deck.history.clone());
        let next = deck.choose(P::Home, 0, 0, false, &pool, 5, false);
        assert!(next.iter().all(|(i, _)| !shown.contains(i)));
        assert_eq!(deck.history.len(), 105);
    }

    #[test]
    fn long_rotation_fills_partial_pages_and_survives_restarts() {
        for (page, personal) in [(P::Home, false), (P::Shop, true)] {
            let mut deck = Curation::default();
            let mut pool = catalog(137);
            pool.push(pool[2].clone());
            let mut shown = vec![];
            for version in 0..50 {
                if version == 19 {
                    deck.reset(deck.history.clone());
                }
                let row = deck.choose(page, 0, version, personal, &pool, 7, false);
                assert_eq!(row.len(), 7);
                for (id, _) in row {
                    assert!(!shown.iter().rev().take(136).any(|&old| old == id));
                    shown.push(id);
                }
            }
            assert_eq!(deck.history.len(), 137);
        }
    }

    #[test]
    fn small_library_rotates_the_lead_without_repeats_on_repaint() {
        let mut d = Curation::default();
        let rows = catalog(3);
        let first = d.choose(P::Home, 0, 0, false, &rows, 6, false);
        assert_eq!(first.len(), 3);
        d.dirty = false;
        for _ in 0..3 {
            assert_eq!(d.choose(P::Home, 0, 0, false, &rows, 6, false), first);
        }
        assert!(!d.dirty);
        for version in 1..=6 {
            let row = d.choose(P::Home, 0, version, false, &rows, 6, false);
            assert_eq!(row.len(), 3);
            assert_eq!(row[0], first[version % 3]);
        }
        assert_eq!(d.history.len(), 3);
        assert_eq!(
            d.choose(P::Home, 0, 7, false, &rows[..1], 6, false).len(),
            1
        );
        assert_eq!(
            d.choose(P::Home, 0, 8, false, &rows[..1], 6, false).len(),
            1
        );
        assert!(d.choose(P::Home, 0, 9, false, &[], 6, false).is_empty());
    }
}
