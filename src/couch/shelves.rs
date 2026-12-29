//! Store preview and full-screen browsing share the exact same listings.
//! Keep the flat row index used by search, product cards and stale-click checks.
use super::*;
use crate::view::browse::{self, CatalogRow};

const DEALS: &str = "Большие скидки";

fn personal_title(title: &str) -> bool {
    matches!(title, "Стоит попробовать" | "Для вас")
}

pub(crate) struct StoreShelf {
    pub title: &'static str,
    pub banners: bool,
    pub start: usize,
    pub items: Vec<Rc<Listing>>,
    pub selected: usize,
}

// Only an explicit jump from the section bar or filter sheet creates a
// return point. Ordinary movement between adjacent shelves stays linear.
pub(super) struct SectionReturn {
    title: &'static str,
    item: Rc<Listing>,
    column: usize,
}

impl StoreShelf {
    pub(crate) fn deal_stack(&self) -> bool {
        self.title == DEALS && self.items.len() > 1
    }

    pub(crate) fn suggestions(&self) -> bool {
        personal_title(self.title)
    }
}

// Both directions paint the same Home rail and shelves. Only the small Home
// rail is retained while it moves offscreen. The catalog always stays live.
pub(crate) struct StoreSlide {
    pub home: Vec<Entry>,
    pub offset: f32,
    pub open: f32,
    pub returning: Option<(usize, usize)>,
    start: f32,
    #[cfg(feature = "previews")]
    hold: Option<f32>,
}

impl State {
    pub(super) fn start_store_slide(&mut self, tab: Tab) {
        let entering = self.store_preview() && tab == Tab::Store;
        let returning = self.tab == Tab::Store
            && self.from_shortcut
            && tab == Tab::Home
            && self.filter() == 0
            && !self.filtered();
        if !entering && !returning {
            self.store_slide = None;
            return;
        }
        let start = self
            .store_slide
            .as_ref()
            .map_or(if entering { 0. } else { 1. }, |s| s.open);
        self.store_slide = Some(StoreSlide {
            home: if entering {
                self.rows.clone()
            } else {
                Vec::new()
            },
            offset: if entering { self.scroll_row } else { 0. },
            open: start,
            returning: self.shelf(),
            start,
            #[cfg(feature = "previews")]
            hold: None,
        });
        if entering {
            self.shelf_scroll = 0.;
            self.shelf_col = 0.;
        }
    }

    pub(super) fn advance_tab(&mut self, animate: bool) {
        let elapsed = self
            .tab_changed
            .filter(|_| animate)
            .map_or(1., |time| time.elapsed().as_secs_f32());
        self.advance_tab_at(elapsed);
    }

    fn advance_tab_at(&mut self, elapsed: f32) {
        let Some(slide) = self.store_slide.as_mut() else {
            self.tab_progress = ease_out(elapsed, 0.32);
            return;
        };
        let target = if self.tab == Tab::Store { 1. } else { 0. };
        // Retarget from the last painted position when Up interrupts Down.
        let duration = 0.46 * (target - slide.start).abs().sqrt().max(0.35);
        let t = (elapsed / duration).min(1.);
        self.tab_progress = t * t * (3. - 2. * t);
        slide.open = slide.start + (target - slide.start) * self.tab_progress;
        #[cfg(feature = "previews")]
        if let Some(hold) = slide.hold {
            slide.open = hold;
            self.tab_progress = 1.;
            return;
        }
        if t >= 1. {
            self.store_slide = None;
        }
    }

    pub(crate) fn deep_store_return(&self) -> bool {
        self.store_slide
            .as_ref()
            .and_then(|slide| slide.returning)
            .is_some_and(|(row, _)| row != 0 || self.shelf_scroll > 0. || self.shelf_col > 2.)
    }

    pub(crate) fn store_preview(&self) -> bool {
        self.tab == Tab::Home && matches!(self.focused(), Some(Entry::Shortcut(Tab::Store)))
    }

    pub fn shelf(&self) -> Option<(usize, usize)> {
        if self.tab != Tab::Store
            || self.filter() != 0
            || !self.live_query().is_empty()
            || self.search.edit.is_some()
        {
            return None;
        }
        let index = self.index();
        let row = self
            .shelves
            .partition_point(|s| s.start <= index)
            .checked_sub(1)?;
        let col = index - self.shelves[row].start;
        (col < self.shelves[row].items.len()).then_some((row, col))
    }

    pub(super) fn step_shelf(&mut self, row: usize, col: usize, button: Pad) {
        let page = self.cols.max(1);
        let last = self.shelves[row].items.len() - 1;
        let stack = col > 0 && self.shelves[row].deal_stack();
        let (next, x) = match button {
            // The first item is the fixed lead. Right still walks every
            // offer, and the column can also be browsed with Up and Down.
            Pad::Left if stack => (row, 0),
            Pad::Down if stack && col < last => (row, col + 1),
            Pad::Up if stack && col > 1 => (row, col - 1),
            Pad::Left => (row, col.saturating_sub(1)),
            Pad::Right => (row, (col + 1).min(last)),
            Pad::LT => (row, col.saturating_sub(page)),
            Pad::RT => (row, (col + page).min(last)),
            Pad::Down if row + 1 < self.shelves.len() => (row + 1, self.shelves[row + 1].selected),
            Pad::Up if row > 0 => (row - 1, self.shelves[row - 1].selected),
            _ => return,
        };
        if (next, x) != (row, col) {
            self.select(self.shelves[next].start + x, true);
            if next != row {
                self.shelf_from = Some((self.shelf_scroll, x as f32));
            }
        }
    }

    fn jump_to_shelf(&mut self, row: usize, col: usize) {
        self.select(self.shelves[row].start + col, true);
        self.shelf_from = Some((
            self.shelf_scroll.clamp(row as f32 - 1., row as f32 + 1.),
            col as f32,
        ));
    }
}

fn ranked(rows: &[CatalogRow], rank: impl Fn(&CatalogRow) -> Option<usize>) -> Vec<usize> {
    let mut order: Vec<_> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, row)| Some((rank(row)?, i)))
        .collect();
    order.sort_unstable();
    order.into_iter().map(|(_, i)| i).collect()
}

impl Launcher {
    pub(super) fn couch_offer_pool(&self, filter: usize) -> (Vec<Rc<Listing>>, Vec<StoreShelf>) {
        let Some(shop) = self.rt.shop.as_ref().filter(|p| p.region == self.region) else {
            return Default::default();
        };
        let store = store_filter(filter).or(self.region.single());
        if store.is_some_and(|s| !self.region.includes(s)) {
            return Default::default();
        }
        let hidden = self.hidden_apps();
        let mut rows = browse::catalog(shop, store, &hidden, |id, title| self.blocked(id, title));
        let mut listings = Vec::with_capacity(rows.len());
        rows.retain(|row| {
            if row.offer.name.trim().is_empty() {
                return false;
            }
            if let Some(item) = Listing::from_shop(row.offer.clone(), row.product, shop) {
                listings.push(Rc::new(item));
                true
            } else {
                false
            }
        });
        // The extra Steam pages come after the cross-provider catalog.
        if store != Some(Store::Epic) && !shop.extra.is_empty() {
            let mut keys: std::collections::HashSet<_> =
                listings.iter().map(|l| normalize(&l.offer.name)).collect();
            for o in &shop.extra {
                if o.id == 0 || hidden.contains(&o.id) || self.blocked(o.id, &o.name) {
                    continue;
                }
                let key = normalize(&o.name);
                if key.is_empty() || !keys.insert(key) {
                    continue;
                }
                if let Some(item) = Listing::from_shop(o.clone(), Product::Steam(o.id), shop) {
                    listings.push(Rc::new(item));
                }
            }
        }
        if filter == 1 {
            listings.retain(|r| r.sale(self) > 0);
            listings.sort_by_cached_key(|r| std::cmp::Reverse(r.sale(self)));
        }
        let mut shelves = Vec::new();
        if filter != 0 || listings.is_empty() {
            return (listings, shelves);
        }
        // A listing appears on only one shelf. Retain the desktop's rankings,
        // including both stores' ranks when one route won on price.
        let mut used = vec![false; listings.len()];
        let mut push = |title: &'static str, order: Vec<usize>, limit: usize, banners| {
            let ids: Vec<_> = order
                .into_iter()
                .filter(|&i| !used[i])
                .take(limit)
                .collect();
            if ids.is_empty() || (ids.len() < 3 && !personal_title(title)) {
                return;
            }
            let mut items = Vec::with_capacity(ids.len());
            for i in ids {
                used[i] = true;
                items.push(listings[i].clone());
            }
            shelves.push(StoreShelf {
                title,
                banners,
                start: 0,
                items,
                selected: 0,
            });
        };
        let count = listings.len();
        // Leave room for genre rows even on a small regional catalog. The
        // discovery and chart feeds frequently contain the same games.
        let limit = (count / 9).clamp(4, 16);
        let personal = self.personal_order(shop, &rows);
        #[cfg(feature = "previews")]
        let personal = {
            let mut selected = personal;
            self.preview_personal_order(&rows, &mut selected);
            selected
        };
        let heading = personal.first().filter(|_| count > 2 || personal.len() == count)
            .map(|&i| rows[i].personal_heading());
        if let Some(title) = heading.filter(|_| count > 2) {
            push(title, personal, limit, true);
        }
        // Give the sale a place before the charts consume the same listings.
        // Keep the remaining offers in their original cross-store order.
        let mut deals: Vec<_> = (0..count).filter(|&i| listings[i].sale(self) > 0).collect();
        deals.sort_by_cached_key(|&i| std::cmp::Reverse(listings[i].sale(self)));
        push(DEALS, deals, limit, true);
        push("Новинки", ranked(&rows, |r| r.ranks[2]), limit, true);
        push(
            "Бесплатно",
            ranked(&rows, |r| r.free_rank(shop)),
            limit,
            false,
        );
        push("Лидеры продаж", ranked(&rows, |r| r.ranks[0]), limit, false);
        push(
            "Популярные игры",
            ranked(&rows, |r| r.played_rank(shop)),
            limit,
            false,
        );
        push("Скоро выйдут", ranked(&rows, |r| r.ranks[1]), limit, true);
        // 0 and 1 are the desktop's sales charts, already included above.
        for &(tag, title) in browse::TOPICS.iter().filter(|(tag, _)| *tag > 1) {
            push(
                title,
                (0..count)
                    .filter(|&i| listings[i].offer.tags.contains(&tag))
                    .collect(),
                limit,
                false,
            );
        }
        // Surface a couple of genre shortcuts immediately without consuming
        // the chart entries or duplicating games across the catalog.
        let genre = shelves.iter().position(|row| {
            browse::TOPICS
                .iter()
                .any(|&(tag, name)| tag > 1 && name == row.title)
        });
        if let Some(first) = genre.filter(|&i| i > 3) {
            let count = (shelves.len() - first).min(2);
            shelves[3..first + count].rotate_right(count);
        }
        let items: Vec<_> = listings
            .iter()
            .zip(used)
            .filter(|(_, seen)| !seen)
            .map(|(l, _)| l.clone())
            .collect();
        if !items.is_empty() {
            let title = if shelves.is_empty() {
                heading.filter(|_| count <= 2).unwrap_or("В центре внимания")
            } else {
                "Ещё игры"
            };
            shelves.push(StoreShelf {
                title,
                banners: false,
                start: 0,
                items,
                selected: 0,
            });
        }
        // Keep small sets intact as a single large game or a pair. The
        // first deck still opens with the sale when one is available.
        if shelves.len() > 1 && shelves[0].suggestions()
            && (shelves[1].deal_stack() || shelves[0].items.len() == 1)
        {
            shelves.swap(0, 1);
        }
        let mut start = 0;
        for shelf in &mut shelves {
            shelf.start = start;
            start += shelf.items.len();
        }
        (listings, shelves)
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_couch_store_motion(&mut self, cx: &mut Cx) {
        self.region = library::Region::default();
        self.preview_storefront();
        self.toggle_couch(cx);
        self.rt.couch.select(0, false);
        self.prepare_couch_store_preview(cx);
        self.couch_input(Pad::Down, cx);
        let state = &mut self.rt.couch;
        state.advance_tab(false);
        let scene = self.snapshot.as_deref().unwrap_or_default();
        if scene.ends_with("-deals") {
            let last = std::env::var("DASH_PREVIEW_STORE_EDGE").as_deref() == Ok("1");
            let focus = state
                .shelves
                .iter()
                .skip(usize::from(last))
                .find(|row| row.banners)
                .map_or(0, |row| {
                    let end = row.items.len().saturating_sub(1);
                    row.start + if last { end } else { end.min(4) }
                });
            state.select(focus, false);
            state.keyboard = true;
            return;
        }
        let back = scene.ends_with("-return");
        self.couch_input(Pad::Up, cx);
        if !back {
            self.rt.couch.advance_tab(false);
            self.couch_input(Pad::Down, cx);
        }
        if let Some(slide) = self.rt.couch.store_slide.as_mut() {
            slide.hold = Some(if back { 0.18 } else { 0.57 });
        }
    }

    pub(super) fn prepare_couch_store_preview(&mut self, cx: &mut Cx) {
        if !self.rt.couch.store_preview() {
            return;
        }
        if !self.rt.couch.requested && !self.rt.loading {
            self.rt.couch.requested = true;
            self.update_page(cx);
        }
        if let Some(revision) = self.rt.couch.revision.clone() {
            self.ensure_couch_catalog(0, &revision);
        }
    }

    pub(crate) fn couch_store_section(&mut self, title: &'static str, cx: &mut Cx) {
        let state = &mut self.rt.couch;
        if !state.active
            || self.popup != D::None
            || self.rt.video.couch.is_some()
            || state.sheet.is_some()
            || state.card.is_some()
            || state.wishes.is_some()
            || state.chat.is_some()
            || state.addons.is_some()
            || state.awards.is_some()
            || state.photos.is_some()
        {
            return;
        }
        let Some((origin, column)) = state.shelf() else { return };
        // Resolve by title after a feed refresh, retaining the last column
        // visited in this section and travelling at most one row on a jump.
        let Some(row) = state.shelves.iter().position(|s| s.title == title) else {
            return;
        };
        let shelf = &state.shelves[row];
        let col = shelf.selected;
        let next = shelf.start + col;
        if next == state.index() || next >= state.rows.len() {
            return;
        }
        let source = &state.shelves[origin];
        // A section can be revisited indefinitely. Keep just its most
        // recent departure, including the actual offer before any reorder.
        state.store_returns.retain(|point| point.title != source.title);
        state.store_returns.push(SectionReturn {
            title: source.title,
            item: source.items[column].clone(),
            column,
        });
        state.jump_to_shelf(row, col);
        self.bind_couch_action();
        cx.notify();
    }

    pub(super) fn back_couch_store_section(&mut self) -> bool {
        if self.rt.couch.store_returns.is_empty() {
            return false;
        }
        // Rebuild first if the catalog or signed-in player changed since
        // the last paint. Never select an old numeric index in a new feed.
        self.couch_refresh();
        let state = &mut self.rt.couch;
        if state.shelf().is_none() {
            return false;
        }
        while let Some(point) = state.store_returns.pop() {
            let Some(row) = state.shelves.iter().position(|s| s.title == point.title) else {
                continue;
            };
            let shelf = &state.shelves[row];
            let keep = point.item.focus_match(self.rt.shop.as_ref());
            let col = shelf.items.iter().position(|item| keep(item))
                .unwrap_or_else(|| point.column.min(shelf.items.len() - 1));
            if shelf.start + col != state.index() {
                state.jump_to_shelf(row, col);
                self.bind_couch_action();
                return true;
            }
        }
        false
    }

    pub(crate) fn couch_open_shelf(
        &mut self,
        row: usize,
        col: usize,
        listing: &Listing,
        cx: &mut Cx,
    ) {
        let state = &self.rt.couch;
        if !state.active
            || self.popup != D::None
            || state.sheet.is_some()
            || state.card.is_some()
            || state.search.edit.is_some()
            || state.wishes.is_some()
            || state.chat.is_some()
            || state.awards.is_some()
            || state.photos.is_some()
            || listing.resolve(self).is_none()
            || state
                .shelves
                .get(row)
                .and_then(|s| s.items.get(col))
                .is_none_or(|l| !l.same(listing))
        {
            return;
        }
        if state.store_preview() {
            self.couch_activate(false, cx);
        }
        let state = &self.rt.couch;
        if state.shelf().is_none() {
            return;
        }
        let Some(shelf) = state.shelves.get(row) else {
            return;
        };
        let i = shelf.start + col;
        if matches!(state.rows.get(i), Some(Entry::Offer(l)) if l.same(listing)) {
            self.rt.couch.select(i, true);
            self.couch_input(Pad::A, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;

    fn preview_store(a: &mut Launcher, cx: &mut Cx) {
        a.region = library::Region::default();
        a.preview_storefront();
        a.begin_couch(cx);
        for _ in 0..a.rt.couch.index() {
            a.couch_input(Pad::Left, cx);
        }
        assert!(a.rt.couch.store_preview());
    }

    // At the second offer a horizontal shelf can move directly down to the
    // next collection. A sale must first traverse the remaining column.
    fn first_shelf_exit(a: &mut Launcher, cx: &mut Cx) -> usize {
        assert_eq!(a.rt.couch.shelf(), Some((0, 1)));
        let shelf = &a.rt.couch.shelves[0];
        let exit = if shelf.deal_stack() {
            shelf.items.len() - 1
        } else {
            1
        };
        for col in 2..=exit {
            a.couch_input(Pad::Down, cx);
            assert_eq!(a.rt.couch.shelf(), Some((0, col)));
        }
        exit
    }

    #[gpui::test]
    fn preview_and_shelves_share_focus_and_return_to_the_store_tile(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            preview_store(a, cx);
            assert!(!Tab::NAV.contains(&Tab::Store));
            assert!(a.rt.couch.shelves.len() >= 3);
            let first = a.rt.couch.shelves[0].items[0].clone();
            let second = a.rt.couch.shelves[0].items[1].clone();
            // A delayed pointer event must never open the replacement offer.
            a.couch_open_shelf(0, 0, &second, cx);
            assert!(a.rt.couch.store_preview() && a.rt.couch.card.is_none());
            a.couch_input(Pad::Down, cx);
            assert_eq!(a.rt.couch.shelf(), Some((0, 0)));
            assert!(matches!(a.rt.couch.focused(), Some(Entry::Offer(l)) if l.same(&first)));
            let mut cursor = 0;
            for shelf in &a.rt.couch.shelves {
                assert_eq!(cursor, shelf.start);
                cursor += shelf.items.len();
            }
            assert_eq!(cursor, a.rt.couch.rows.len());
            a.couch_input(Pad::Right, cx);
            let exit = first_shelf_exit(a, cx);
            let selected = a.rt.couch.shelves[0].items[exit].clone();
            a.couch_input(Pad::Down, cx);
            assert_eq!(a.rt.couch.shelf(), Some((1, 0)));
            a.couch_input(Pad::Left, cx);
            assert_eq!(a.rt.couch.shelf(), Some((1, 0)));
            a.couch_input(Pad::Up, cx);
            assert_eq!(a.rt.couch.shelf(), Some((0, exit)));
            assert!(matches!(a.rt.couch.focused(), Some(Entry::Offer(l)) if l.same(&selected)));
            for col in (1..exit).rev() {
                a.couch_input(Pad::Up, cx);
                assert_eq!(a.rt.couch.shelf(), Some((0, col)));
            }
            assert_eq!(a.rt.couch.shelf(), Some((0, 1)));
            assert!(matches!(a.rt.couch.focused(), Some(Entry::Offer(l)) if l.same(&second)));
            a.couch_input(Pad::Up, cx);
            assert!(a.rt.couch.store_preview());
            assert!(a.history.is_empty() && a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn suggestions_survive_short_catalogs_without_repeating_an_offer(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.region = library::Region::for_store(Store::Steam);
            a.preview_storefront();
            let offers = a.rt.shop.take().unwrap().offers;
            a.games.clear();
            for count in 1..=3 {
                a.rt.shop = Some(library::network::Storefront {
                    region: a.region,
                    offers: offers[..count].to_vec(),
                    coming: offers[3..6].to_vec(),
                    ..Default::default()
                });
                let (all, shelves) = a.couch_offer_pool(0);
                let suggested = shelves.iter().find(|row| row.suggestions()).unwrap();
                assert_eq!(suggested.items.len(), count);
                for listing in &all {
                    assert_eq!(
                        shelves.iter().flat_map(|row| &row.items)
                            .filter(|item| Rc::ptr_eq(listing, item)).count(),
                        1
                    );
                }
            }
        });
    }

    #[gpui::test]
    fn deal_column_walks_vertically_and_left_returns_to_the_lead(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            preview_store(a, cx);
            a.couch_input(Pad::Down, cx);
            // A small catalog can start directly with the sale. Up must
            // still reach the preceding deal before it can return to Home.
            a.rt.couch.shelves[0].title = DEALS;
            let last = a.rt.couch.shelves[0].items.len() - 1;
            assert!(last >= 2);
            a.couch_input(Pad::Right, cx);
            a.couch_input(Pad::Down, cx);
            assert_eq!(a.rt.couch.shelf(), Some((0, 2)));
            a.couch_input(Pad::Up, cx);
            assert_eq!(a.rt.couch.shelf(), Some((0, 1)));
            a.couch_input(Pad::Down, cx);
            a.couch_input(Pad::Left, cx);
            assert_eq!(a.rt.couch.shelf(), Some((0, 0)));
            a.couch_input(Pad::Right, cx);
            for col in 2..=last {
                a.couch_input(Pad::Down, cx);
                assert_eq!(a.rt.couch.shelf(), Some((0, col)));
            }
            a.couch_input(Pad::Down, cx);
            assert_eq!(a.rt.couch.shelf(), Some((1, 0)));
            a.couch_input(Pad::Up, cx);
            assert_eq!(a.rt.couch.shelf(), Some((0, last)));
            assert!(a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn refreshing_the_catalog_keeps_other_shelves_selections(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            preview_store(a, cx);
            a.couch_input(Pad::Down, cx);
            a.couch_input(Pad::Right, cx);
            let exit = first_shelf_exit(a, cx);
            let first = a.rt.couch.focused().unwrap().clone();
            a.couch_input(Pad::Down, cx);
            assert_eq!(a.rt.couch.shelf(), Some((1, 0)));
            let second = a.rt.couch.focused().unwrap().clone();
            a.rt.shop_revision += 1;
            a.couch_refresh();
            assert!(a.rt.couch.focused().unwrap().same(&second));
            a.couch_input(Pad::Up, cx);
            assert_eq!(a.rt.couch.shelf(), Some((0, exit)));
            assert!(a.rt.couch.focused().unwrap().same(&first));
        });
    }

    #[gpui::test]
    fn controller_filter_sheet_reaches_every_store_section_and_restores_column(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            preview_store(a, cx);
            a.couch_input(Pad::Down, cx);
            a.rt.couch.advance_tab(false);
            a.couch_input(Pad::Right, cx);
            let first = a.rt.couch.shelves[0].title;
            let last = a.rt.couch.shelves.len() - 1;
            a.couch_input(Pad::Y, cx);
            let sheet = a.rt.couch.sheet.as_ref().unwrap();
            let targets = sheet
                .choices
                .iter()
                .filter_map(|choice| match choice.2 {
                    Order::StoreSection(title) => Some(title),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                targets,
                a.rt.couch
                    .shelves
                    .iter()
                    .map(|s| s.title)
                    .collect::<Vec<_>>()
            );
            for _ in 1..sheet.choices.len() {
                a.couch_input(Pad::Down, cx);
            }
            a.rt.couch.sheet.as_ref().unwrap().simulate_paint();
            a.couch_input(Pad::A, cx);
            assert_eq!(a.rt.couch.shelf(), Some((last, 0)));
            a.couch_store_section("Недоступный раздел", cx);
            assert_eq!(a.rt.couch.shelf(), Some((last, 0)));
            a.couch_store_section(first, cx);
            assert_eq!(a.rt.couch.shelf(), Some((0, 1)));
            // F1/View is still an explicit search. Cancel returns to the
            // selected shelf without consuming either section jump.
            a.couch_input(Pad::Back, cx);
            assert!(a.rt.couch.search.edit.is_some());
            a.couch_input(Pad::B, cx);
            assert_eq!(a.rt.couch.shelf(), Some((0, 1)));
            a.rt.shop_revision += 1;
            a.couch_input(Pad::B, cx);
            assert_eq!(a.rt.couch.shelf(), Some((last, 0)));
            a.couch_input(Pad::B, cx);
            assert_eq!(a.rt.couch.shelf(), Some((0, 1)));
            a.couch_input(Pad::B, cx);
            assert!(a.rt.couch.store_preview());
        });
    }

    #[gpui::test]
    fn store_section_back_follows_the_offer_but_never_another_session(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            preview_store(a, cx);
            a.couch_input(Pad::Down, cx);
            a.couch_input(Pad::Right, cx);
            let source = a.rt.couch.focused().unwrap().clone();
            let title = a.rt.couch.shelves.last().unwrap().title;
            a.couch_store_section(title, cx);
            assert!(a.rt.couch.search.edit.is_none());
            a.rt.couch.shelves[0].items.swap(0, 1);
            a.rt.couch.rows.swap(0, 1);
            a.couch_input(Pad::B, cx);
            assert_eq!(a.rt.couch.shelf(), Some((0, 0)));
            assert!(a.rt.couch.focused().unwrap().same(&source));
            a.couch_store_section(title, cx);
            a.rt.session += 1;
            a.couch_input(Pad::B, cx);
            assert!(a.rt.couch.store_preview() && a.rt.couch.store_returns.is_empty());
        });
    }

    #[gpui::test]
    fn store_slide_reverses_from_the_last_frame_and_respects_disabled_motion(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            preview_store(a, cx);
            let rail = a.rt.couch.rows.len();
            a.couch_input(Pad::Down, cx);
            a.rt.couch.advance_tab_at(0.23);
            let slide = a.rt.couch.store_slide.as_ref().unwrap();
            assert_eq!(slide.home.len(), rail);
            assert_eq!(slide.open, 0.5);
            a.couch_input(Pad::Up, cx);
            a.rt.couch.advance_tab_at(0.);
            assert_eq!(a.rt.couch.store_slide.as_ref().unwrap().open, 0.5);
            a.rt.couch.advance_tab_at(0.1);
            assert!((0.01..0.5).contains(&a.rt.couch.store_slide.as_ref().unwrap().open));
            a.rt.couch.advance_tab(false);
            assert!(a.rt.couch.store_slide.is_none() && a.rt.couch.store_preview());
            a.couch_input(Pad::A, cx);
            a.rt.couch.advance_tab(false);
            assert!(a.rt.couch.store_slide.is_none());
            a.couch_input(Pad::Down, cx);
            a.couch_input(Pad::B, cx);
            assert!(a.rt.couch.deep_store_return());
            a.rt.couch.advance_tab_at(1.);
            assert!(a.rt.couch.store_preview() && !a.rt.couch.deep_store_return());
        });
    }

    #[gpui::test]
    fn preview_drops_old_prices_when_the_region_changes(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            preview_store(a, cx);
            let old = a.rt.couch.shelves[0].items[0].clone();
            a.region = library::Region::for_store(Store::Epic);
            a.couch_refresh();
            a.prepare_couch_store_preview(cx);
            assert!(a.rt.couch.shelves.is_empty());
            a.couch_open_shelf(0, 0, &old, cx);
            assert!(a.rt.couch.store_preview() && a.rt.couch.card.is_none());
        });
    }
}
