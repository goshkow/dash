//! Epic writes are scoped to a single edition and the exact book that
//! supplied membership. A renewal, refresh or account switch invalidates
//! rendered commands without redirecting a write to the new account.
use super::{accounts, epic, next_epoch, Cx, Key, Launcher, Store};
use crate::{wishlist::Action, D, P};
use std::{
    hash::{Hash, Hasher},
    time::Instant,
};

type Control = (&'static str, bool, Action);

pub(super) struct InFlight(tokio::task::AbortHandle);
impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Clone, Copy)]
struct Offer<'a> {
    namespace: &'a str,
    id: &'a str,
}
impl Offer<'_> {
    fn stamp(&self, user: u64, game: &str, slug: &str) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (user, game, slug, self.namespace, self.id).hash(&mut h);
        h.finish()
    }
    fn target(&self) -> (String, String) {
        (self.namespace.to_owned(), self.id.to_owned())
    }
}

impl Launcher {
    fn epic_product_wish_target(&self, i: usize) -> Option<Offer<'_>> {
        let game = self.games.get(i)?;
        if game.owned || self.hidden(game) || !self.stores(i).1 {
            return None;
        }
        let slug = self.epic_product_slug(i);
        let facts = self
            .rt
            .epic_products
            .get(&self.epic_cache_key(i))?
            .epic_facts
            .as_ref()?;
        let (namespace, id) = facts.prices.wishlist_offer(slug, self.region.epic())?;
        Some(Offer { namespace, id })
    }

    fn epic_row_target(&self, key: Key) -> Option<Offer<'_>> {
        let book = self.epic_wish_book()?;
        // Match exactly the Epic row whose price the user saw. If an
        // edition has disappeared, never edit a neighbouring edition.
        let actual = if matches!(key, Key::Epic(_)) {
            key
        } else {
            let game = match key {
                Key::Local(_) => self.local_wish(key)?,
                Key::Steam(id) if self.rt.wishlist.membership.contains(&id) => {
                    &self.rt.wishlist.details.get(&id)?.game
                }
                _ => return None,
            };
            self.counterpart(book, key, game)?
        };
        let row = self.verified_epic_wish(actual)?;
        Some(Offer {
            namespace: &row.namespace,
            id: &row.offer_id,
        })
    }

    pub(in crate::wishlist) fn epic_list_control(&self, key: Key) -> Option<Action> {
        let book = self.epic_wish_book()?;
        let row = self.epic_row_target(key)?;
        if book.busy {
            return Some(Action::Wait);
        }
        if book.failed || !book.loaded {
            return Some(Action::Retry);
        }
        if !book.ids.contains(&row.target()) {
            return None;
        }
        Some(Action::Epic {
            game: None,
            key,
            revision: book.ticket,
            offer: row.stamp(self.rt.wishlist.epoch, "", ""),
            add: false,
        })
    }

    pub(crate) fn wish_secondary_drop(&self, key: Key) -> Option<Action> {
        if matches!(key, Key::Epic(_)) {
            return None;
        }
        self.epic_list_control(key)
    }

    pub(in crate::wishlist) fn epic_product_control(&self, i: usize) -> Option<Control> {
        let target = self.epic_product_wish_target(i)?;
        let book = self.epic_wish_book()?;
        let saved = book.ids.contains(&target.target());
        if book.busy {
            return Some(("Синхронизация", saved, Action::Wait));
        }
        if book.failed {
            return Some(("Повторить", saved, Action::Retry));
        }
        if !book.loaded {
            return Some(("Синхронизация", false, Action::Wait));
        }
        let offer = target.stamp(
            self.rt.wishlist.epoch,
            &self.games[i].uid,
            self.epic_product_slug(i),
        );
        Some((
            if saved {
                "В списке Epic"
            } else {
                "В желаемое Epic"
            },
            saved,
            Action::Epic {
                game: Some(i),
                key: Key::Epic(offer),
                revision: book.ticket,
                offer,
                add: !saved,
            },
        ))
    }

    pub(crate) fn wish_primary_store(&self, i: usize) -> Option<Store> {
        let game = self.games.get(i)?;
        let id = self.stores(i).0;
        let local = self
            .rt
            .prefs
            .wishlist
            .iter()
            .any(|b| b.matches(id, &game.title, &game.epic_slug));
        let state = &self.rt.wishlist;
        if id != 0
            && self.wish_session().is_some()
            && (!local
                || state.busy
                || state.failed
                || !state.loaded
                || state.membership.contains(&id))
        {
            return Some(Store::Steam);
        }
        if local {
            return None;
        }
        self.epic_product_control(i).map(|_| Store::Epic)
    }

    pub(crate) fn wish_secondary(&self, i: usize) -> Option<Control> {
        if self.rt.loading
            || !self.current_wishes()
            || self.wish_primary_store(i) == Some(Store::Epic)
        {
            return None;
        }
        self.epic_product_control(i)
    }

    pub(crate) fn epic_wish_message(&self) -> Option<(&'static str, bool)> {
        let book = self.epic_wish_book()?;
        if book.update.is_some() {
            Some(("Обновляем список Epic Games…", false))
        } else if book.failed {
            Some((
                "Не удалось сверить желаемое Epic Games. Обновите список.",
                true,
            ))
        } else {
            None
        }
    }

    pub(in crate::wishlist) fn wish_list_visible(&self, key: Key) -> bool {
        if self.rt.couch.active {
            return self.couch_wish_target(key);
        }
        self.page == P::Wishlist && self.wish_keys().0.contains(&key)
    }

    fn epic_edit_target(&self, action: Action) -> Option<(String, String, bool)> {
        let Action::Epic { game, key, add, .. } = action else {
            return None;
        };
        if self.rt.loading || !self.current_wishes() {
            return None;
        }
        let offer = if let Some(i) = game {
            let visible = if self.rt.couch.active {
                self.rt.couch.card.as_ref().is_some_and(|c| c.index == i)
            } else {
                self.page == P::Game(i) && self.on_store_product(i)
            };
            if !visible || self.epic_product_control(i)?.2 != action {
                return None;
            }
            self.epic_product_wish_target(i)?
        } else {
            if add
                || !self.wish_list_visible(key)
                || self.wish_entry(key).is_none()
                || self.epic_list_control(key)? != action
            {
                return None;
            }
            self.epic_row_target(key)?
        };
        let (ns, id) = offer.target();
        Some((ns, id, add))
    }

    pub(in crate::wishlist) fn commit_epic_wish(&mut self, action: Action, cx: &mut Cx) {
        let Some((namespace, id, add)) = self.epic_edit_target(action) else {
            return;
        };
        if self.demo {
            return;
        }
        let Some(api) = self.rt.egs.session.clone() else {
            return;
        };
        let user = self.rt.egs.id.clone();
        let country = self.region.epic().to_string();
        let Some(service) = accounts::service() else {
            self.notice("Не удалось подключиться к Epic Games. Обновите список желаемого.");
            return;
        };
        let book = &mut self.rt.wishlist.epic;
        let ticket = next_epoch();
        book.busy = true;
        book.ticket = ticket;
        book.requested = Some(Instant::now());
        let job = service
            .spawn(async move { epic::change(&api, &user, &country, &namespace, &id, add).await });
        book.update = Some(InFlight(job.abort_handle()));
        cx.notify();
        cx.spawn(async move|weak,cx|{
            let rows=job.await.unwrap_or(Err(()));
            let _=weak.update(cx,|app,cx|{
                if app.epic_wish_book().is_none_or(|b|b.ticket!=ticket || b.update.is_none()){return;}
                let failed=rows.is_err();
                app.rt.wishlist.epic.accept(ticket,rows);
                if failed && app.popup==D::None && !app.rt.couch.active && matches!(app.page,P::Game(_)|P::Wishlist) {
                    app.notice("Epic Games не подтвердил изменение. Обновите список желаемого перед следующей попыткой.");
                }
                app.load_wish_cards(cx);
                cx.notify();
            });
        }).detach();
    }
}

#[cfg(any(test, feature = "previews"))]
impl Launcher {
    pub(crate) fn preview_dual_wish(&mut self, cx: &mut Cx) -> usize {
        use crate::{epic_product::Facts, product_data::Details};
        use std::sync::Arc;
        self.preview_mixed_wishes(cx);
        let i = self.index("cyberpunk");
        let g = &mut self.games[i];
        g.owned = false;
        g.store = Store::Steam;
        g.sources.clear();
        g.epic_slug = "cyberpunk-2077".into();
        self.rt.egs.library = None;
        self.rt.accounts.invalidate_owners();
        let local = self.saved_game(i);
        self.rt.prefs.wishlist = vec![local];
        self.rt.wishlist.set(Vec::new());
        let book = &mut self.rt.wishlist.epic;
        book.busy = true;
        book.finish(book.ticket, Ok(Vec::new()));
        self.rt.epic_products.insert(
            self.epic_cache_key(i),
            Arc::new(Details {
                epic_price: Some("19,99 $".into()),
                epic_facts: Some(Facts {
                    account: Some("Epic Games".into()),
                    prices: Facts::sample_prices(self.region),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        );
        #[cfg(feature = "previews")]
        self.preview_product();
        #[cfg(not(feature = "previews"))]
        {
            self.goto(P::Shop);
            self.goto(P::Game(i));
        }
        i
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext;

    #[gpui::test]
    fn exact_product_is_bound_to_the_visible_edition_and_the_current_book(
        cx: &mut gpui::TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.preview_dual_wish(cx);
            let (_, saved, cmd) = a.wish_secondary(i).expect("Epic action");
            assert!(!saved);
            assert!(matches!(cmd, Action::Epic { add: true, .. }));
            assert_eq!(
                a.epic_edit_target(cmd),
                Some(("example".into(), "base".into(), true))
            );
            assert_eq!(a.wish_primary_store(i), None);
            assert!(matches!(
                a.wish_control(i).2,
                Action::Change {
                    key: Key::Local(_),
                    ..
                }
            ));
            a.rt.prefs.wishlist.clear();
            assert!(a.wish_secondary(i).is_none());
            assert_eq!(a.wish_control(i).2, cmd);
            let slug = a.games[i].epic_slug.clone();
            a.games[i].epic_slug = slug.clone() + "--ultimate";
            assert!(a.epic_edit_target(cmd).is_none());
            a.games[i].epic_slug = slug;
            a.rt.wishlist.epic.busy = true;
            assert!(a.epic_edit_target(cmd).is_none());
            a.rt.wishlist.epic.busy = false;
            a.rt.wishlist
                .epic
                .ids
                .insert(("example".into(), "base".into()));
            assert!(a.epic_edit_target(cmd).is_none());
            let remove = a.wish_control(i).2;
            assert_eq!(
                a.epic_edit_target(remove),
                Some(("example".into(), "base".into(), false))
            );
            a.rt.wishlist.epic.ticket += 1;
            assert!(a.epic_edit_target(remove).is_none());
            let remove = a.wish_control(i).2;
            a.rt.egs.generation += 1;
            assert!(a.epic_edit_target(remove).is_none());
        });
    }

    #[gpui::test]
    fn disconnect_aborts_the_old_profiles_pending_wishlist_update(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let job = runtime.spawn(std::future::pending::<()>());
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.preview_dual_wish(cx);
            let cmd = a.wish_secondary(i).unwrap().2;
            a.rt.wishlist.epic.update = Some(InFlight(job.abort_handle()));
            a.reset_epic_contacts();
            assert!(a.epic_edit_target(cmd).is_none());
        });
        assert!(runtime.block_on(job).unwrap_err().is_cancelled());
    }

    #[gpui::test]
    fn merged_list_buttons_never_remove_the_other_platform(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.preview_mixed_wishes(cx);
            let (key, cmd) = a
                .wish_keys()
                .0
                .into_iter()
                .find_map(|k| a.wish_secondary_drop(k).map(|act| (k, act)))
                .expect("merged row");
            let (ns, id, add) = a.epic_edit_target(cmd).expect("only Epic");
            assert!(!add);
            assert_eq!(ns, "example");
            assert!(id.starts_with("game-"));
            assert!(a.epic_edit_target(a.wish_drop(key)).is_none());
            a.rt.wishlist.epic.failed = true;
            assert!(a.epic_edit_target(cmd).is_none());
            assert_eq!(a.wish_secondary_drop(key), Some(Action::Retry));
            a.rt.wishlist.epic.failed = false;
            a.goto(P::Shop);
            assert!(a.epic_edit_target(cmd).is_none());
        });
    }

    #[gpui::test]
    fn ambiguous_store_pair_keeps_both_cards_and_disables_old_removal(
        cx: &mut gpui::TestAppContext,
    ) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            a.preview_mixed_wishes(cx);
            let (id, cmd) = a
                .wish_keys()
                .0
                .into_iter()
                .find_map(|k| match k {
                    Key::Steam(id) => a.wish_secondary_drop(k).map(|cmd| (id, cmd)),
                    _ => None,
                })
                .expect("one merged game");
            let count = a.wish_keys().0.len();
            let index = a.games.iter().position(|g| g.steam == id).unwrap();
            a.games[index].epic_slug = "other-store-edition".into();
            assert!(a.wish_secondary_drop(Key::Steam(id)).is_none());
            assert!(a.epic_edit_target(cmd).is_none());
            assert_eq!(a.wish_keys().0.len(), count + 1);
            a.reset_epic_contacts();
            assert!(!a.rt.wishlist.epic.loaded);
            assert!(a.epic_edit_target(cmd).is_none());
        });
    }
}
