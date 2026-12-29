//! A collection is a view of the current store, distinct from typing a query.
//! Global history still owns the route and artwork anchor used by game pages.
use crate::{view::browse::SearchFilters, Cx, Launcher, P};

#[derive(Default)]
struct StoreView {
    tag: Option<usize>,
    page: usize,
    offset: f32,
    search: bool,
    editing: bool,
    select_all: bool,
    query: String,
    filters: SearchFilters,
}

#[derive(Default)]
pub(crate) struct StoreHistory {
    parents: Vec<StoreView>,
    search: bool,
    select_all: bool,
}

impl Launcher {
    pub(crate) fn in_store_search(&self) -> bool {
        self.studio.explore.is_none()
            && (self.studio.store_history.search
                || !self.store_query.is_empty()
                || self.editing
                || (self.studio.flight.is_some() && self.studio.from_search))
    }

    pub(crate) fn clear_store_history(&mut self) {
        self.studio.store_history = Default::default();
        self.studio.explore = None;
        self.studio.explore_page = 0;
        self.studio.from_search = false;
    }

    pub(crate) fn remember_store_focus(&mut self, next: P) {
        if next == P::Shop {
            // Switching tabs ends the collection trail. The store's own
            // query and filters survive until cleared or the profile changes.
            self.clear_store_history();
        } else if self.page == P::Shop {
            self.studio.from_search = self.editing && self.studio.explore.is_none();
            self.studio.store_history.select_all = self.select_all;
        }
    }

    pub(crate) fn restore_store_focus(&mut self) {
        self.editing = self.studio.explore.is_none() && self.studio.from_search;
        self.select_all = self.editing && self.studio.store_history.select_all;
        self.studio.from_search = false;
    }

    fn remember_store_view(&mut self) {
        let current = StoreView {
            tag: self.studio.explore,
            page: self.studio.explore_page,
            offset: self.scroll,
            search: self.in_store_search(),
            editing: self.editing,
            select_all: self.select_all,
            query: self.store_query.clone(),
            filters: self.studio.search_filters,
        };
        let parents = &mut self.studio.store_history.parents;
        if parents.len() >= 32 {
            parents.remove(0);
        }
        parents.push(current);
    }

    fn show_store_view(&mut self, view: StoreView, cx: &mut Cx) {
        // A second Back can arrive while a poster is still landing. It must
        // never keep drawing the previous collection over the storefront.
        self.studio.cancel_motion();
        self.studio.from_search = false;
        self.studio.explore = view.tag;
        self.studio.explore_page = view.page;
        self.studio.store_history.search = view.search;
        self.editing = view.editing;
        self.select_all = view.select_all;
        if self.store_query != view.query {
            self.store_query = view.query;
            self.lookup(cx);
        }
        self.studio.search_filters = view.filters;
        // Restore the last painted position. Inertia from the old list
        // should not scroll the new one on the first frame.
        self.scroll = view.offset;
        self.target = view.offset;
        self.studio.tab_enter = if self.motion { 0. } else { 1. };
    }

    pub(crate) fn focus_store_search(&mut self, cx: &mut Cx) {
        if !self.in_store_search() {
            self.remember_store_view();
            self.show_store_view(
                StoreView {
                    search: true,
                    editing: true,
                    ..Default::default()
                },
                cx,
            );
        }
    }

    pub(crate) fn open_store_section(&mut self, tag: Option<usize>, cx: &mut Cx) {
        if self.page != P::Shop {
            return;
        }
        if tag.is_none() {
            if self.studio.explore.is_some()
                && self
                    .studio
                    .store_history
                    .parents
                    .last()
                    .is_some_and(|s| s.search)
            {
                self.back_store_view(cx);
            } else {
                self.focus_store_search(cx);
            }
            return;
        }
        if self.studio.explore == tag {
            return;
        }
        self.remember_store_view();
        self.show_store_view(
            StoreView {
                tag,
                ..Default::default()
            },
            cx,
        );
    }

    pub(crate) fn adjacent_store_page(&self, forward: bool) -> Option<usize> {
        // A refresh can shrink the catalog while a game is open. Start from
        // the page actually shown by collection_page, even with a stale index.
        let last = self.explore_pages(self.studio.explore?).saturating_sub(1);
        let current = self.studio.explore_page.min(last);
        if forward {
            (current < last).then_some(current + 1)
        } else {
            current.checked_sub(1)
        }
    }

    pub(crate) fn change_store_section_page(&mut self, page: usize) {
        let Some(tag) = self.studio.explore else {
            return;
        };
        if self.page != P::Shop
            || page == self.studio.explore_page
            || page >= self.explore_pages(tag)
        {
            return;
        }
        self.studio.cancel_motion();
        self.studio.explore_page = page;
        self.studio.tab_enter = if self.motion { 0. } else { 1. };
        self.scroll = 0.;
        self.target = 0.;
    }

    pub(crate) fn back_store_view(&mut self, cx: &mut Cx) -> bool {
        if self.studio.explore.is_none() && !self.in_store_search() {
            return false;
        }
        let parent = self.studio.store_history.parents.pop().unwrap_or_default();
        self.show_store_view(parent, cx);
        true
    }
}

#[cfg(test)]
mod tests {
    use crate::{Cmd, Instant, Launcher, A, P};
    use gpui::{AppContext, TestAppContext};

    #[gpui::test]
    fn collection_and_game_restore_each_scroll_position_without_search_focus(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.goto(P::Shop);
            a.preview_storefront();
            let game = a.index("cyberpunk");
            let depth = a.history.len();
            for (motion, via_tab) in [(false, false), (true, false), (false, true), (true, true)] {
                a.motion = motion;
                a.scroll = 938.25;
                a.target = 1070.;
                a.studio.scroll_velocity = 107.;
                a.act(A::Ui(Cmd::Explore(Some(122))), cx);
                assert_eq!(a.studio.explore, Some(122));
                assert!(!a.editing && !a.in_store_search());
                assert_eq!((a.scroll, a.target, a.studio.scroll_velocity), (0., 0., 0.));
                assert_eq!(a.history.len(), depth);
                a.scroll = 253.5;
                a.target = 347.;
                let anchor = [28., 103., 184., 276.];
                a.open_game(game, anchor);
                assert!(a.page == P::Game(game));
                a.studio.progress = 0.85;
                a.act(if via_tab { A::Go(P::Shop) } else { A::Back }, cx);
                assert!(a.page == P::Shop && !a.editing && !a.in_store_search());
                assert_eq!(a.studio.explore, Some(122));
                assert_eq!((a.scroll, a.target), (253.5, 253.5));
                if motion {
                    assert!(a
                        .studio
                        .flight
                        .is_some_and(|f| f.closing && f.from == anchor));
                }
                a.act(A::Back, cx);
                assert!(a.page == P::Shop && !a.editing && !a.in_store_search());
                assert!(a.studio.explore.is_none() && a.studio.flight.is_none());
                assert_eq!((a.scroll, a.target), (938.25, 938.25));
                assert_eq!(a.history.len(), depth);
            }
        });
    }

    #[gpui::test]
    fn keyboard_paging_then_card_click_returns_to_the_same_collection_page(
        cx: &mut TestAppContext,
    ) {
        use crate::view::{browse::ALL_GAMES, TOP_NAV};
        use gpui::{point, px, size};
        let tag = ALL_GAMES as usize;
        let (app, ui) = cx.add_window_view(|window, cx| {
            let mut a = Launcher::new(cx.focus_handle(), Instant::now());
            window.focus(&a.focus, cx);
            a.rt = crate::runtime::Runtime::preview();
            a.rt.prefs.top_nav = true;
            a.motion = false;
            a.goto(P::Shop);
            a.preview_storefront();
            a
        });
        ui.simulate_resize(size(px(1200.), px(720.)));
        ui.run_until_parked();
        app.update(ui, |a, cx| {
            assert!(a.explore_pages(tag) >= 2 && a.limit > 470.);
            a.scroll = 470.;
            a.act(A::Ui(Cmd::Explore(Some(tag))), cx);
        });
        ui.run_until_parked();
        ui.simulate_keystrokes("right");
        ui.run_until_parked();
        let offset = app.update(ui, |a, cx| {
            assert_eq!(a.studio.explore_page, 1);
            assert_eq!((a.scroll, a.target), (0., 0.));
            a.scroll = a.limit.min(57.);
            a.target = a.scroll;
            cx.notify();
            a.scroll
        });
        ui.run_until_parked();
        ui.simulate_click(point(px(220.), px(TOP_NAV + 230.)), Default::default());
        ui.run_until_parked();
        assert!(app.read_with(ui, |a, _| matches!(a.page, P::Game(_))));
        ui.simulate_keystrokes("escape");
        ui.run_until_parked();
        app.read_with(ui, |a, _| {
            assert!(a.page == P::Shop && !a.editing);
            assert_eq!((a.studio.explore, a.studio.explore_page), (Some(tag), 1));
            assert_eq!((a.scroll, a.target), (offset, offset));
        });
        ui.simulate_keystrokes("backspace");
        ui.run_until_parked();
        app.read_with(ui, |a, _| {
            assert!(a.page == P::Shop && !a.in_store_search());
            assert_eq!(a.studio.explore, None);
            assert_eq!((a.scroll, a.target), (470., 470.));
        });
        app.update(ui, |a, cx| {
            a.act(A::Ui(Cmd::Explore(Some(tag))), cx);
            // Simulate an index retained from a longer catalog.
            a.studio.explore_page = a.explore_pages(tag) + 3;
        });
        ui.run_until_parked();
        ui.simulate_keystrokes("left");
        ui.run_until_parked();
        app.read_with(ui, |a, _| {
            assert_eq!(a.studio.explore_page, a.explore_pages(tag) - 2);
            assert_eq!((a.scroll, a.target), (0., 0.));
        });
    }

    #[gpui::test]
    fn search_and_collection_preserve_their_actual_parent_and_input(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.goto(P::Shop);
            a.preview_storefront();
            a.scroll = 644.;
            a.act(A::Search, cx);
            a.scroll = 241.;
            a.store_query = "Я".into();
            a.select_all = false;
            a.act(A::Ui(Cmd::Explore(Some(122))), cx);
            assert!(a.store_query.is_empty() && !a.editing);
            a.scroll = 121.;
            a.act(A::Search, cx);
            assert!(a.in_store_search() && a.editing);
            a.act(A::Back, cx);
            assert!(a.studio.explore == Some(122) && !a.editing);
            assert_eq!(a.scroll, 121.);
            a.act(A::Back, cx);
            assert!(a.in_store_search() && a.editing && !a.select_all);
            assert_eq!(a.store_query, "Я");
            assert_eq!((a.scroll, a.target), (241., 241.));
            a.act(A::Back, cx);
            assert!(!a.in_store_search() && a.store_query.is_empty());
            assert_eq!((a.scroll, a.target), (644., 644.));
            a.act(A::Ui(Cmd::Tag(122)), cx);
            assert_eq!(a.studio.explore, Some(122));
            a.act(A::Ui(Cmd::ExplorePage(usize::MAX)), cx);
            assert_eq!(a.studio.explore_page, 0);
            a.go_back();
            a.goto(P::Shop);
            assert!(a.studio.explore.is_none() && !a.in_store_search());
            assert!(a.studio.store_history.parents.is_empty());
        });
    }
}
