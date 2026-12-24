//! Draw without replacement. Only cards that reach the viewport enter history.
use super::{library, Instant, Launcher, Page, P};
use std::collections::{hash_map::RandomState, HashSet};
use std::hash::BuildHasher;
const LIMIT: usize = 100;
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
    start: Instant,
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
        let same = index.is_some_and(|n| {
            let r = &self.rows[n];
            r.version == version
                && r.start.elapsed().as_secs() < 7200
                && (!r.keys.is_empty() || r.pool_len == items.len())
                && r.keys.iter().all(|k| items.iter().any(|i| &i.0 == k))
        });
        if !same {
            if let Some(n) = index {
                self.rows.remove(n);
            }
            self.history
                .retain(|(_, _, stamp)| now.saturating_sub(*stamp) < WEEK);
            let mut seen: HashSet<&str> = self
                .history
                .iter()
                .filter(|(key, revision, _)| {
                    !items
                        .iter()
                        .any(|(id, build)| id == key && *build > *revision)
                })
                .map(|(key, _, _)| key.as_str())
                .collect();
            let mut pool: Vec<_> = items
                .iter()
                .enumerate()
                .filter(|(_, r)| seen.insert(&r.0))
                .collect();
            let state = RandomState::new();
            // Higher ranked candidates have better odds, without an identical fixed prefix.
            pool.sort_by_cached_key(|(rank, (key, _))| {
                rank * 100
                    + (state.hash_one(key) as usize
                        % if matches!(page, Page::Game(_)) {
                            160
                        } else {
                            cols * 240
                        })
            });
            let selected: Vec<_> = pool.iter().take(cols).map(|p| p.1.clone()).collect();
            let keys = selected.iter().map(|s| s.0.clone()).collect();
            for (key, revision) in selected {
                self.history.retain(|v| v.0 != key);
                self.history.push((key, revision, now));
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
                start: Instant::now(),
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
    // Keep an exhausted row compact when it scrolls offscreen. Measuring the
    // row must not pick new titles or mark unseen games as viewed.
    pub fn exhausted_selection(&self, items: &[(String, u64)], personal: bool) -> bool {
        if items.is_empty() {
            return true;
        }
        let genre = if self.page == P::Shop && !personal {
            self.studio.genre
        } else {
            0
        };
        let version = if personal {
            self.studio.market
        } else {
            self.suggestion
        };
        self.rt.curation.borrow().rows.iter().any(|row| {
            row.page == self.page
                && row.genre == genre
                && row.personal == personal
                && row.version == version
                && row.keys.is_empty()
        })
    }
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
        assert_eq!(deck.history.len(), 100);
    }
    #[test]
    fn old_or_updated_items_can_return_without_repeats_on_repaint() {
        let mut d = Curation::default();
        let rows = [("game".to_owned(), 0)];
        for _ in 0..3 {
            assert_eq!(d.choose(P::Home, 0, 0, false, &rows, 6, false).len(), 1);
        }
        assert_eq!(d.history.len(), 1);
        assert!(d.choose(P::Home, 0, 1, false, &rows, 6, false).is_empty());
        assert_eq!(
            d.choose(P::Home, 0, 2, false, &[("game".into(), 88)], 6, false)
                .len(),
            1
        );
        assert!(d
            .choose(P::Home, 0, 3, false, &[("game".into(), 88)], 6, false)
            .is_empty());
        d.history[0].2 -= WEEK;
        assert_eq!(d.choose(P::Home, 0, 4, false, &rows, 6, false).len(), 1);
    }
}
