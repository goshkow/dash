//! Both the card and the controller resolve the same current, visible row.
use super::*;
use crate::library::network::Offer;

impl Launcher {
    // The full wishlist merges accounts and editions. Resolve it once on a
    // session/list change and leave the desktop page and selection untouched.
    pub(crate) fn cache_hub_wishes(&mut self) {
        let keys = self.all_wish_keys();
        self.rt.couch.hub.wish_count = keys.len();
        self.rt.couch.hub.wish = keys.into_iter().find_map(|key| self.wish_entry(key));
    }

    pub(crate) fn hub_wish(&self) -> Option<&crate::wishlist::Entry> {
        self.rt.couch.hub.wish.as_ref().filter(|row| {
            !self.blocked(row.game.steam, &row.game.title)
                && ((row.game.epic && self.region.includes(Store::Epic))
                    || (row.game.steam != 0 && self.region.includes(Store::Steam)))
        })
    }

    pub(crate) fn hub_gallery(&self) -> Option<&crate::captures::Batch> {
        self.rt
            .couch
            .hub
            .gallery
            .as_ref()
            .filter(|batch| !batch.rows.is_empty())
    }

    // Avoid sorting or allocating the full library while the hub animates.
    // Test the more expensive visibility / account predicates only on games
    // that would actually improve the current selection.
    fn hub_last_matching(&self, eligible: impl Fn(usize, bool) -> bool) -> Option<usize> {
        let mut best = None;
        let mut rank = (false, 0, 0);
        let running = self.rt.steam_game != 0
            || !self.rt.playing.is_empty()
            || !self.rt.external_games.is_empty();
        for (i, game) in self.games.iter().enumerate() {
            if !game.owned {
                continue;
            }
            let playing = running && self.is_playing(game);
            let key = (playing, game.stamp, game.time);
            if (best.is_none() || key > rank) && eligible(i, playing) && self.public_game(game) {
                rank = key;
                best = Some(i);
            }
        }
        best
    }

    pub(crate) fn hub_recent_game(&self) -> Option<usize> {
        self.hub_last_matching(|i, playing| {
            let game = &self.games[i];
            game.stamp > 0 || game.time > 0 || playing
        })
    }

    pub(crate) fn hub_awards_game(&self) -> Option<usize> {
        self.hub_last_matching(|i, _| {
            let game = &self.games[i];
            if game.trophies.is_none() && game.awards.is_empty() && !self.epic_awards_selected(i) {
                return false;
            }
            self.active_trophies(i)
                .is_some_and(|(got, total)| total != 0 && got <= total)
                || !self.active_awards(i).is_empty()
        })
    }

    pub(crate) fn hub_story_game(&self) -> Option<usize> {
        if self.rt.feed.is_empty() || self.rt.prefs.hide_library_news {
            return None;
        }
        self.games
            .iter()
            .enumerate()
            .filter_map(|(i, game)| {
                let story = self.rt.feed.get(&game.uid)?;
                (!story.title.trim().is_empty() && self.public_game(game))
                    .then_some((i, story.timestamp))
            })
            .max_by_key(|&(_, stamp)| stamp)
            .map(|(i, _)| i)
    }

    pub(crate) fn hub_transfer_index(&self) -> Option<usize> {
        self.couch_download_sections()
            .min_by_key(|&(_, section)| section)
            .map(|(i, _)| i)
    }

    pub(crate) fn hub_deal(&self) -> Option<(Store, &Offer)> {
        let shop = self.rt.shop.as_ref().filter(|p| p.region == self.region)?;
        // Compare the leading live offer of each store. A stale percentage must
        // never be attached to a newer catalog / product page price.
        let priced = |offer: &Offer, id| {
            (1..100).contains(&offer.sale)
                && crate::product::paid_label(&offer.cost)
                && !self.blocked(id, &offer.name)
        };
        let steam = self
            .region
            .includes(Store::Steam)
            .then(|| {
                shop.sale.iter().chain(&shop.offers).find(|o| {
                    o.id != 0 && priced(o, o.id) && self.steam_price(o.id, Some(&o.cost)) == o.cost
                })
            })
            .flatten();
        let epic = self
            .region
            .includes(Store::Epic)
            .then(|| {
                shop.epic_sales.iter().find(|row| {
                    let o = &row.offer;
                    priced(o, row.steam.unwrap_or_default())
                        && self.epic_listing_price(&o.name, &row.slug, Some(&o.cost))
                            == Some(o.cost.as_str())
                })
            })
            .flatten();
        match (steam, epic) {
            (Some(s), Some(e)) if e.offer.sale > s.sale => Some((Store::Epic, &e.offer)),
            (Some(s), _) => Some((Store::Steam, s)),
            (None, Some(e)) => Some((Store::Epic, &e.offer)),
            (None, None) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{downloads::Transfer, network::Story};
    use ::core::prelude::v1::test;

    #[gpui::test]
    fn hub_only_shows_public_progress_and_visible_news(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, _| {
            a.games.truncate(3);
            a.rt.prefs.hide_library_news = false;
            for (i, game) in a.games.iter_mut().enumerate() {
                game.owned = true;
                game.uid = format!("hub-{i}");
                game.stamp = 100 + i as u64;
                game.trophies = Some((1, 2));
                a.rt.feed.insert(
                    game.uid.clone(),
                    Story {
                        featured: None,
                        timestamp: game.stamp,
                        title: format!("Story {i}"),
                        date: String::new(),
                        link: String::new(),
                        image: None,
                    },
                );
            }
            a.rt.prefs.private.insert(a.games[2].uid.clone());
            a.rt.prefs.hidden.insert(a.games[1].uid.clone());
            assert_eq!(a.hub_recent_game(), Some(0));
            assert_eq!(a.hub_awards_game(), Some(0));
            assert_eq!(a.hub_story_game(), Some(0));
            a.rt.prefs.hide_library_news = true;
            assert!(a.hub_story_game().is_none());
            a.games[0].owned = false;
            assert!(a.hub_recent_game().is_none() && a.hub_awards_game().is_none());
        });
    }

    #[gpui::test]
    fn hub_prefers_active_transfers_and_skips_blocked_rows(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, _| {
            let mut active = Transfer::pending(Target::Steam(123), "Active".into(), None);
            active.phase = Phase::Staging;
            a.rt.transfers = vec![
                Transfer::pending(Target::Steam(125), "Waiting".into(), None),
                active,
            ];
            assert_eq!(a.hub_transfer_index(), Some(1));
            a.rt.hidden_steam.insert(123);
            assert_eq!(a.hub_transfer_index(), Some(0));
            a.rt.hidden_steam.insert(125);
            assert!(a.hub_transfer_index().is_none());
        });
    }
}
