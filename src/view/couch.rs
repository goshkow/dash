use super::*;
use crate::couch::{
    Addons, AwardBrowser, AwardPress, Backdrop, Chat, ChatCommand, CouchSearch, DlcPress, Entry, Listing,
    Order, PhotoAlbum, PhotoPress, ProductCard, SearchPress, Sheet, Shot, Tab, WishBrowser,
    WishPress, WishTile,
};
use crate::gamepad::Button as Pad;
use gpui::StyledImage;
use library::downloads::Phase;
mod addons;
mod awards;
mod basket;
mod chat;
mod editions;
mod folders;
mod hub;
mod launch;
mod personal;
mod photos;
mod preferences;
mod prompts;
mod shelf;
mod splash;
mod storefront;
mod trailer;
mod transfer;
mod transition;
mod wishes;
use crate::controls::Hints;
use prompts::controller_icon;

fn personal_icon(g: &Game) -> Option<(&'static str, art::Kind)> {
    let kind = AppIcon(g.steam);
    g.custom_art(kind).then(|| (g.library_art(kind), kind))
}

// Square application icons do not belong in the wide backdrop or logo
// slots. Keep independent user overrides through the whole crossfade.
fn library_backdrop(g: &Game) -> Option<Backdrop> {
    let mut art = Backdrop::library(g)?;
    if local_art_fallback(g, Hero) {
        art.hero = None;
    }
    if local_art_fallback(g, Logo) {
        art.logo = None;
    }
    (art.hero.is_some() || art.logo.is_some()).then_some(art)
}

fn original_backdrop(g: &Game) -> Option<Backdrop> {
    if !has_wide_art(g.key) {
        return None;
    }
    Backdrop::new(g.key, g.key)
}

fn has_wide_art(key: &str) -> bool {
    key != "custom" && !key.starts_with("xbox-")
}

fn game_glyph(source: Option<(&'static str, art::Kind)>, size: f32, color: u32) -> AnyElement {
    match source {
        Some((key, kind)) => picture(key, kind, size, size, size * 0.2)
            .object_fit(ObjectFit::Contain)
            .into_any_element(),
        None => icon("game", size, color).into_any_element(),
    }
}

impl Launcher {
    fn couch_hints(&self) -> Hints {
        let state = &self.rt.couch;
        self.rt
            .prefs
            .controls
            .hints(state.keyboard, state.playstation)
    }
}

pub(crate) fn pad_cap(key: Pad, hints: Hints, scale: f32, light: bool) -> Div {
    prompts::cap_for(
        key,
        hints == Hints::Keyboard,
        hints == Hints::PlayStation,
        scale,
        light,
    )
}

use pad_cap as cap;

const NIGHT: u32 = 0x101217;
const SILVER: u32 = 0xc3c8d1;
const ICE: u32 = 0xb9dbff;

fn play_time(minutes: u32) -> Option<String> {
    match minutes {
        0 => None,
        1..=59 => Some(format!("{minutes} мин")),
        _ => Some(duration(minutes)),
    }
}

#[derive(Clone, Copy)]
struct Layout {
    w: f32,
    h: f32,
    pad: f32,
    scale: f32,
    cols: usize,
    lines: usize,
    gap: f32,
    card: [f32; 2],
    top: f32,
}

impl Layout {
    const FOLDERS_TOP: f32 = 347.;
    fn new(w: f32, h: f32, tab: Tab) -> Self {
        let w = w.max(1.);
        let h = h.max(1.);
        let scale = (w / 1380.).min(h / 800.).clamp(0.68, 3.);
        let pad = (w * 0.057).round();
        let gap = (18. * scale).round();
        let width = w - pad * 2.;
        // Fit complete rows between the focus halo and the controller hints.
        // Poster width is derived from height so the source is never letterboxed.
        let lines = match tab {
            Tab::Home => 1,
            Tab::Friends => 5,
            Tab::Downloads | Tab::Store | Tab::Library => 3,
        };
        let available = h - 110. * scale;
        let max_h = ((available + gap) / lines as f32 - gap).max(1.);
        let target = match tab {
            Tab::Home => h * 0.134,
            Tab::Store => max_h / 1.5,
            // Even before the folder strip collapses, fit two complete rows.
            // Keep the column count stable as the header slides out.
            Tab::Library => {
                max_h.min(((h - (Self::FOLDERS_TOP + 84.) * scale - gap) * 0.5).max(1.)) / 1.5
            }
            Tab::Friends => 436. * scale,
            Tab::Downloads => 333. * scale,
        };
        let cols = ((width + gap) / (target + gap)).ceil().clamp(3., 26.) as usize;
        let cw = ((width + gap) / cols as f32 - gap).max(1.);
        let ch = match tab {
            Tab::Home | Tab::Store | Tab::Library => cw * 1.5,
            Tab::Friends | Tab::Downloads => max_h,
        };
        let top = match tab {
            Tab::Home => 112. * scale,
            Tab::Friends => h * 0.4,
            _ => h * 0.425,
        };
        Self {
            w,
            h,
            pad,
            scale,
            cols,
            lines,
            gap,
            card: [cw, ch],
            top,
        }
    }
    // Cap the reading column in TV-scaled pixels, so 4K and 1080p keep
    // the same proportions. Keep the viewport, backdrop and grid unchanged.
    fn catalog_pad(self) -> f32 {
        (self.w * 0.08)
            .min(160. * self.scale)
            .round()
            .max((self.w - 1510. * self.scale) * 0.5)
            .max(self.pad)
    }

    fn product_column(self, home: bool) -> Self {
        if home {
            self
        } else {
            Self {
                pad: self.catalog_pad(),
                ..self
            }
        }
    }

    fn product_width(self) -> f32 {
        (self.w - 2. * self.pad).max(0.)
    }

    const BRAND_WIDTH: f32 = 95.;
    const BRAND_GAP: f32 = 21.;

    fn product_title_width(self) -> f32 {
        // The wordmark and spacing scale with the TV layout. The rule is 1 px.
        (self.product_width() - (Self::BRAND_WIDTH + 2. * Self::BRAND_GAP) * self.scale - 1.)
            .max(0.)
    }

    fn grid_top(self, collapse: f32) -> f32 {
        self.top + (26. * self.scale - self.top) * collapse
    }

    fn pitch(self) -> f32 {
        let height = self.h - 110. * self.scale;
        (height - self.card[1]) / self.lines.saturating_sub(1).max(1) as f32
    }

    fn grid_pitch(self, collapse: f32) -> f32 {
        let pitch = self.pitch();
        let initial = (self.h - self.top - 84. * self.scale - self.card[1])
            .clamp(self.card[1] + self.gap, pitch.max(self.card[1] + self.gap));
        initial + (pitch - initial) * collapse
    }

    fn home_growth(self) -> f32 {
        self.card[0] * 0.24
    }

    fn home_bottom(self) -> f32 {
        self.top + self.card[1] + self.home_growth() * 1.5
    }
}

#[derive(Clone)]
enum Press {
    Button(Pad),
    MainMenu,
    Product(u64, Pad, Option<usize>),
    Story(u64, Pad),
    Bound(Pad, Rc<crate::couch::ActionBinding>),
    Switch(Tab),
    Folder(Rc<crate::couch::folders::Folder>, bool),
    SortLibrary,
    Select(Tab, usize, Entry, Option<Rc<crate::couch::ActionBinding>>),
    Shelf(usize, usize, Rc<Listing>),
    Sheet(u64, Option<usize>),
    Preference(u64, crate::couch::settings::Press),
    Shot(u64, usize),
    Gallery(u64),
    WishCard(
        (u64, u64),
        crate::wishlist::Action,
        Option<crate::wishlist::Action>,
    ),
    Trailer(u64, Pad),
    Search(SearchPress),
    Chat(u64, ChatCommand),
    Addon(u64, DlcPress),
    Award(u64, AwardPress),
    Photo(u64, PhotoPress),
    Wish(u64, WishPress),
}

// GPUI keeps the pressed state by element ID until mouse-up. A new action
// in the same slot must not inherit the previous action's press.
fn press_key(press: &Press) -> Option<u64> {
    match press {
        Press::Bound(_, binding) | Press::Select(_, _, _, Some(binding)) => {
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut key = DefaultHasher::new();
            binding.hash(&mut key);
            Some(key.finish())
        }
        Press::Shelf(_, _, listing)
        | Press::Select(_, _, Entry::Offer(listing), None)
        | Press::Search(SearchPress::Result(_, Entry::Offer(listing))) => {
            Some(listing.control_key())
        }
        Press::Product(token, ..) => Some(*token),
        _ => None,
    }
}

fn control(id: impl Into<SharedString>, node: Div, press: Press, cx: &mut Cx) -> Button {
    let id = id.into();
    let id = match press_key(&press) {
        Some(key) => format!("{id}-{key}").into(),
        None => id,
    };
    node.id(ElementId::Name(id))
        .cursor_pointer()
        .hover(|style| style.opacity(0.88))
        .active(|style| style.opacity(0.72))
        .on_click(cx.listener(move |app, _, _, cx| {
            cx.stop_propagation();
            if !app.rt.couch.active || app.couch_splash_uid().is_some() {
                return;
            }
            let key = match &press {
                Press::Button(k)
                | Press::Bound(k, _)
                | Press::Product(_, k, _)
                | Press::Story(_, k)
                | Press::Trailer(_, k)
                | Press::Search(SearchPress::Pad(k))
                | Press::Chat(_, ChatCommand::Button(k))
                | Press::Addon(_, DlcPress::Button(k))
                | Press::Award(_, AwardPress::Button(k))
                | Press::Photo(_, PhotoPress::Button(k))
                | Press::Wish(_, WishPress::Button(k)) => Some(*k),
                Press::Sheet(_, None) => Some(Pad::B),
                Press::Select(_, n, _, Some(_)) if *n == app.rt.couch.index() => Some(Pad::A),
                Press::Sheet(_, Some(_))
                | Press::Gallery(_)
                | Press::WishCard(..)
                | Press::Shelf(..) => Some(Pad::A),
                _ => None,
            };
            app.couch_gesture(key, |app| match press.clone() {
                Press::Preference(id, action) => app.couch_setting_click(id, action, cx),
                Press::Sheet(id, choice) => app.couch_sheet_pick(id, choice, cx),
                _ if app.rt.couch.sheet.is_some() || app.popup != D::None => (),
                Press::Trailer(ticket, button) => {
                    if app.rt.video.couch == Some(ticket) {
                        app.couch_input(button, cx);
                    }
                }
                _ if app.rt.video.couch.is_some() => (),
                Press::Addon(ticket, command) => app.couch_addon_input(ticket, command, cx),
                _ if app.rt.couch.addons.is_some() => (),
                Press::Photo(ticket, command) => app.couch_photo_input(ticket, command, cx),
                _ if app.rt.couch.photos.is_some() => (),
                Press::Award(ticket, command) => app.couch_awards_command(ticket, command, cx),
                _ if app.rt.couch.awards.is_some() => (),
                Press::Wish(ticket, command) => app.couch_wish_input(ticket, command, cx),
                _ if app.couch_wishes_visible() => (),
                Press::MainMenu => {
                    app.couch_menu();
                    cx.notify();
                }
                Press::Button(button) => app.couch_input(button, cx),
                Press::Product(token, button, row) => {
                    app.couch_product_press(token, button, row, cx)
                }
                Press::Story(token, button) => app.couch_story_press(token, button, cx),
                Press::Bound(button, binding) => {
                    if app
                        .rt
                        .couch
                        .focused()
                        .is_some_and(|entry| app.couch_action_binding(entry) == *binding)
                    {
                        app.couch_input(button, cx);
                    }
                }
                Press::Switch(tab) => app.couch_tab(tab, cx),
                Press::Folder(folder, open) => app.pick_couch_folder(&folder, open, cx),
                Press::SortLibrary => {
                    app.couch_sort(None);
                    cx.notify();
                }
                Press::Select(tab, n, entry, binding) => {
                    // A click intended to move focus must never activate a newly selected game.
                    let current = match binding {
                        Some(binding) => app.couch_action_binding(&entry) == *binding,
                        None => app.rt.couch.index() != n || app.rt.couch.on_folder(),
                    };
                    if current {
                        app.couch_pick(tab, n, &entry, cx);
                    }
                }
                Press::Shelf(row, col, listing) => app.couch_open_shelf(row, col, &listing, cx),
                Press::Shot(ticket, n) => app.couch_select_shot(ticket, n, cx),
                Press::WishCard(stamp, command, secondary) => {
                    app.couch_card_wish(stamp, command, secondary, cx)
                }
                Press::Gallery(ticket) => {
                    if app
                        .rt
                        .couch
                        .card
                        .as_ref()
                        .is_some_and(|c| c.ticket == ticket && c.gallery_clickable())
                    {
                        app.couch_input(Pad::X, cx);
                    }
                }
                Press::Search(press) => app.couch_search_input(press, cx),
                Press::Chat(ticket, command) => app.couch_chat_command(ticket, command, cx),
            });
        }))
}

fn hint(key: Pad, text: &'static str, hints: Hints, s: f32, primary: bool, cx: &mut Cx) -> Button {
    let node = hint_node(key, text, hints, s, primary);
    control(format!("tv-hint-{key:?}"), node, Press::Button(key), cx)
}

fn hint_node(key: Pad, text: &'static str, hints: Hints, s: f32, primary: bool) -> Div {
    let text = if primary {
        text
    } else {
        prompts::caption(key, text, s)
    };
    let size = if primary {
        20. * s
    } else {
        (16.5 * s).max(12.)
    };
    row()
        .min_w_0()
        .gap(px(if primary { 10. * s } else { 8. * s }))
        .rounded_full()
        .when(primary, |r| {
            r.bg(rgb(WHITE))
                .h(px(52. * s))
                .pl(px(18. * s))
                .pr(px(26. * s))
        })
        .child(cap(key, hints, s, primary))
        .child(
            font(text, size, MED, if primary { NIGHT } else { WHITE })
                .min_w_0()
                .truncate(),
        )
}

fn letter_key(bounds: [f32; 4], s: f32, value: String, focus: bool) -> Div {
    let [x, y, w, h] = bounds;
    rect(x, y, w, h)
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(11. * s))
        .bg(if focus {
            rgba(0xf6faffff)
        } else {
            rgba(0xffffff16)
        })
        .when(focus, |r| {
            r.shadow(vec![BoxShadow {
                offset: point(px(0.), px(2. * s)),
                blur_radius: px(22. * s),
                spread_radius: px(0.),
                color: rgba(0x97cfff55).into(),
                inset: false,
            }])
        })
        .child(font(value, 23. * s, MED, if focus { NIGHT } else { WHITE }))
}

fn glow(w: f32, h: f32, radius: f32, scale: f32) -> Div {
    // GPU box shadows can end abruptly at the edge of a clipped scroller.
    // The alpha of this shared light falloff reaches zero before its bounds.
    static HALO: std::sync::LazyLock<std::sync::Arc<RenderImage>> =
        std::sync::LazyLock::new(|| {
            let mask = image::RgbaImage::from_fn(192, 248, |x, y| {
                let dx = ((x as f32 - 95.5).abs() - 47.).max(0.);
                let dy = ((y as f32 - 123.5).abs() - 75.).max(0.);
                let distance = (dx.hypot(dy) - 16.).max(0.);
                let light = (1. - distance / 32.).max(0.).powi(3);
                image::Rgba([156, 207, 255, (115. * light) as u8])
            });
            art::render_bitmap(mask.into())
        });
    let edge = 4. * scale;
    let blur = 30. * scale;
    rect(0., 0., w, h)
        .child(
            img(std::sync::Arc::clone(&HALO))
                .absolute()
                .left(px(-blur))
                .top(px(-blur))
                .w(px(w + blur * 2.))
                .h(px(h + blur * 2.))
                .object_fit(ObjectFit::Fill),
        )
        .child(
            rect(-edge, -edge, w + edge * 2., h + edge * 2.)
                .rounded(px(radius + edge))
                .bg(linear_gradient(
                    130.,
                    linear_color_stop(rgb(0xffffff), 0.1),
                    linear_color_stop(rgb(ICE), 1.),
                ))
                .child(
                    rect(edge * 0.52, edge * 0.52, w + edge * 0.96, h + edge * 0.96)
                        .rounded(px(radius + edge * 0.48))
                        .bg(rgb(NIGHT)),
                ),
        )
}

impl Launcher {
    fn select_entry(&self, n: usize, entry: &Entry) -> Press {
        let binding = ((self.rt.couch.index() == n && !self.rt.couch.on_folder())
            || matches!(entry, Entry::Shortcut(_)))
        .then(|| Rc::new(self.couch_action_binding(entry)));
        Press::Select(self.rt.couch.tab, n, entry.clone(), binding)
    }

    fn command_hint(
        &self,
        entry: &Entry,
        key: Pad,
        text: &'static str,
        s: f32,
        primary: bool,
        cx: &mut Cx,
    ) -> Button {
        let hints = self.couch_hints();
        if !matches!(
            entry,
            Entry::Game(..) | Entry::Download(..) | Entry::Offer(..)
        ) {
            return hint(key, text, hints, s, primary, cx);
        }
        let mut node = hint_node(key, text, hints, s, primary);
        if primary && self.couch_transfer(entry).is_some() {
            let symbol = self.couch_primary_icon(entry);
            if !symbol.is_empty() {
                node = node.child(icon(symbol, 18. * s, NIGHT));
            }
        }
        control(
            format!("tv-hint-{key:?}"),
            node,
            Press::Bound(key, Rc::new(self.couch_action_binding(entry))),
            cx,
        )
    }

    pub(crate) fn couch_grid(&self, w: f32, h: f32) -> (usize, usize) {
        let layout = Layout::new(w, h, self.rt.couch.tab);
        if let Some((row, _)) = self.rt.couch.shelf() {
            return (
                storefront::StoreLayout::new(layout).columns(row, &self.rt.couch.shelves[row]),
                2,
            );
        }
        (layout.cols, layout.lines)
    }

    pub(crate) fn couch_art(&self, entry: &Entry) -> Option<Backdrop> {
        let i = match entry {
            Entry::Shortcut(tab) => {
                if *tab == Tab::Store {
                    if let Some(first) = self.rt.couch.shelves.iter().find_map(|s| s.items.first())
                    {
                        let key = first.offer.poster.unwrap_or(first.offer.cover);
                        return Backdrop::new(key, key);
                    }
                }
                // Keep the Home banner while the shop preview is loading.
                return self.rt.couch.rows.iter().find_map(|row| match row {
                    Entry::Game(i, uid) => self
                        .games
                        .get(*i)
                        .filter(|g| g.uid == *uid && self.public_game(g))
                        .and_then(|g| {
                            if *tab == Tab::Store {
                                original_backdrop(g)
                            } else {
                                library_backdrop(g)
                            }
                        })
                        .filter(|art| art.hero.is_some()),
                    _ => None,
                });
            }
            Entry::Game(i, uid) => {
                let game = self.games.get(*i)?;
                if game.uid != *uid || self.rt.couch.tab == Tab::Home && !self.public_game(game) {
                    return None;
                }
                *i
            }
            Entry::Friend(i, ..) => {
                let f = self.rt.contacts.get(*i)?;
                if !f.playing() || self.blocked(f.app, &f.game) {
                    return None;
                }
                let g = self.games.get(self.contact_game(*i)?).filter(|g| !self.hidden(g))?;
                return original_backdrop(g);
            }
            Entry::Download(..) => self.download_game(self.couch_transfer(entry)?)?,
            Entry::Offer(listing) => {
                let key = listing.offer.poster.unwrap_or(listing.offer.cover);
                return Backdrop::new(key, key);
            }
        };
        self.games
            .get(i)
            .filter(|g| !self.hidden(g))
            .and_then(library_backdrop)
    }

    pub(crate) fn couch_view(&mut self, w: f32, h: f32, cx: &mut Cx) -> Div {
        self.rt.couch.painted_tile.set(None);
        if self.couch_splash_uid().is_some() {
            return self.couch_splash_view(Layout::new(w, h, self.rt.couch.tab), cx);
        }
        if self.quick_open() {
            // Keep the artwork, without a second set of controls behind the dock.
            let surface = self.couch_shelf_background(Layout::new(w, h, self.rt.couch.tab));
            self.refresh_quick_people();
            let download = self
                .couch_download_sections()
                .min_by_key(|&(_, section)| section)
                .map(|(i, _)| {
                    let t = &self.rt.transfers[i];
                    (t, self.couch_transfer_label(t), transfer::fraction(t))
                });
            // Siblings keep scroll gestures on the panel out of the grid underneath.
            return rect(0., 0., w, h)
                .child(surface)
                .child(self.quick_panel(w, h, download, cx));
        }
        self.couch_surface(w, h, cx)
    }

    fn couch_surface(&self, w: f32, h: f32, cx: &mut Cx) -> Div {
        let state = &self.rt.couch;
        let layout = Layout::new(w, h, state.tab);
        if let (Some(ticket), Some(card)) = (self.rt.video.couch, &state.card) {
            return self.couch_trailer_view(layout, card, ticket, cx);
        }
        let settings = state.sheet.as_ref().filter(|s| s.settings.is_some());
        let photos = state.photos.as_ref().filter(|_| self.couch_photos_valid());
        let dlc = state.addons.as_ref().filter(|a| a.current(self));
        let mut view = if let Some(panel) = dlc.filter(|a| a.reveal >= 1.) {
            self.couch_addons_view(layout, panel, cx)
        } else if let Some(album) = photos.filter(|a| a.reveal >= 1.) {
            self.couch_photos_view(layout, album, cx)
        } else if let Some(sheet) = settings {
            self.couch_sheet(layout, sheet, cx)
        } else if let Some(browser) = &state.awards {
            self.couch_awards_view(layout, browser, cx)
        } else if let Some(chat) = &state.chat {
            self.couch_chat_view(layout, chat, cx)
        } else if state.search.edit.is_some() {
            self.couch_search_view(layout, cx)
        } else if let Some(card) = state.card.as_ref() {
            self.couch_product_view(layout, card, cx)
        } else if let Some(list) = state.wishes.as_ref() {
            self.couch_wishes_view(layout, list, cx)
        } else {
            self.couch_shelf(layout, cx)
        };
        if let Some(album) = photos.filter(|a| a.reveal < 1.) {
            let t = album.reveal * album.reveal * (3. - 2. * album.reveal);
            view = view.child(
                self.couch_photos_view(layout, album, cx)
                    .top(px((1. - t) * layout.scale * 46.))
                    .opacity(t)
                    .occlude(),
            );
        }
        if let Some(panel) = dlc.filter(|a| a.reveal < 1.) {
            let t = panel.reveal * panel.reveal * (3. - 2. * panel.reveal);
            view = view.child(
                self.couch_addons_view(layout, panel, cx)
                    .top(px((1. - t) * layout.scale * 46.))
                    .opacity(t)
                    .occlude(),
            );
        }
        if let Some(sheet) = state.sheet.as_ref().filter(|_| settings.is_none()) {
            view = view.child(self.couch_sheet(layout, sheet, cx));
        }
        if state.chat.is_some() {
            return view;
        }
        view.on_scroll(cx.listener(|me, e: &ScrollEvent, _, cx| {
            let delta = e.delta.pixel_delta(px(36.));
            let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
            let horizontal = dx.abs() > dy.abs();
            let d = if horizontal { dx } else { dy };
            if d.abs() >= 4. {
                let (prev, next) = if me.rt.couch.sheet.is_some()
                    || me.rt.couch.awards.is_some()
                    || me.rt.couch.addons.is_some()
                    || me.couch_wishes_visible()
                {
                    (Pad::Up, Pad::Down)
                } else if let Some(album) = me.rt.couch.photos.as_ref() {
                    if album.gallery.selected.is_some() || horizontal {
                        (Pad::Left, Pad::Right)
                    } else {
                        (Pad::Up, Pad::Down)
                    }
                } else if me.rt.couch.search.edit.is_some() {
                    (Pad::LT, Pad::RT)
                } else if horizontal || me.rt.couch.card.as_ref().is_some_and(|c| c.zoom) {
                    (Pad::Left, Pad::Right)
                } else {
                    (Pad::Up, Pad::Down)
                };
                me.couch_input(if d > 0. { prev } else { next }, cx);
            }
        }))
    }

    fn couch_search_view(&self, l: Layout, cx: &mut Cx) -> Div {
        let state = &self.rt.couch;
        let search = &state.search;
        let Some(edit) = search.edit.as_ref() else {
            return self.couch_shelf(l, cx);
        };
        let hints = self.couch_hints();
        let s = l.scale;
        let width = l.w - l.pad * 2.;
        let gap = 58. * s;
        let left = (width - gap) * 0.59;
        let right = width - left - gap;
        let top = (l.h - 476. * s) * 0.5;
        let mut view = rect(0., 0., l.w, l.h).bg(rgb(NIGHT)).overflow_hidden();
        if let Some(key) = state.art.and_then(|a| a.hero) {
            view = view
                .child(
                    picture(key, Soft, l.w, l.h, 0.)
                        .absolute()
                        .top_0()
                        .left_0()
                        .opacity(0.20),
                )
                .child(fade(l.w, l.h, 90., 0x101217de, 0x10121710, 0.95));
        }
        let store = state.tab == Tab::Store;
        let title = if store {
            "Поиск в магазине"
        } else {
            "Поиск в библиотеке"
        };
        let mut scope = state.tab.filters()[state.filter()].to_owned();
        if store {
            let from = if state.filter() == 0 {
                self.region
                    .single()
                    .map_or("Steam и Epic Games", Store::label)
            } else {
                state.tab.filters()[state.filter()]
            };
            scope = format!("Загруженные предложения   ·   {from}");
        }
        let header = rect(l.pad, 34. * s, width, 48. * s)
            .flex()
            .items_center()
            .justify_between()
            .child(
                row()
                    .gap(px(21. * s))
                    .child(
                        svg()
                            .path("dash-srez.svg")
                            .w(px(95. * s))
                            .h(px(23. * s))
                            .text_color(rgb(WHITE)),
                    )
                    .child(div().w(px(1.)).h(px(22. * s)).bg(rgba(0xffffff4a)))
                    .child(font(title, 21. * s, MED, WHITE)),
            )
            .child(
                row()
                    .gap(px(10. * s))
                    .child(icon("filter", 18. * s, ICE))
                    .child(
                        font(scope, 17. * s, MED, SILVER)
                            .max_w(px(width * 0.53))
                            .truncate(),
                    ),
            );
        let mut board = rect(l.pad, top, left, 476. * s);
        let count = edit.text.chars().count();
        let visible = ((left - 170. * s) / (19. * s)).floor().max(4.) as usize;
        let value = if count == 0 {
            "Название игры".into()
        } else if count > visible {
            format!(
                "…{}",
                edit.text.chars().skip(count - visible).collect::<String>()
            )
        } else {
            edit.text.clone()
        };
        let field = rect(0., 0., left, 74. * s)
            .flex()
            .items_center()
            .gap(px(18. * s))
            .px(px(23. * s))
            .rounded(px(18. * s))
            .bg(rgba(0x04070c85))
            .border_1()
            .border_color(rgba(0xffffff45))
            .child(icon("search", 26. * s, ICE))
            .child(
                row()
                    .flex_1()
                    .min_w_0()
                    .gap(px(4. * s))
                    .child(
                        font(value, 29. * s, MED, if count == 0 { SILVER } else { WHITE })
                            .truncate(),
                    )
                    .when(count > 0, |r| {
                        r.child(div().flex_none().w(px(2. * s)).h(px(32. * s)).bg(rgb(ICE)))
                    }),
            )
            .child(font(
                if search.latin { "EN" } else { "РУ" },
                16. * s,
                BOLD,
                ICE,
            ));
        board = board.child(field);
        let gutter = 8. * s;
        let cols = CouchSearch::COLS;
        let kw = (left + gutter) / cols as f32 - gutter;
        for (n, c) in search.letters().chars().enumerate() {
            let x = (n % cols) as f32 * (kw + gutter);
            let y = (103. + (n / cols) as f32 * 72.) * s;
            let focus = !edit.results && edit.key == n;
            let key = letter_key([x, y, kw, 64. * s], s, c.to_uppercase().to_string(), focus);
            board = board.child(control(
                format!("tv-letter-{n}"),
                key,
                Press::Search(SearchPress::Letter(n)),
                cx,
            ));
        }
        let mut actions = rect(0., 410. * s, left, 52. * s)
            .flex()
            .justify_between()
            .items_center();
        for (button, shortcut, name) in [
            (
                Pad::LB,
                "Tab",
                if search.latin {
                    "Русский"
                } else {
                    "English"
                },
            ),
            (Pad::Y, "Space", "Пробел"),
            (Pad::X, "⌫", "Стереть"),
            (Pad::RB, "Del", "Очистить"),
        ] {
            let key = if hints == Hints::Keyboard {
                prompts::keycap(shortcut, s, false)
            } else {
                cap(button, hints, s, false)
            };
            let node = row()
                .gap(px(9. * s))
                .child(key)
                .child(font(name, 17. * s, MED, WHITE));
            actions = actions.child(control(
                format!("tv-input-{button:?}"),
                node,
                Press::Button(button),
                cx,
            ));
        }
        view = view
            .child(header)
            .child(board.child(actions))
            .child(self.couch_search_results(l.w - l.pad - right, top, right, s, cx));
        let mut submit = row().gap(px(36. * s));
        let choosing = edit.results && !state.rows.is_empty();
        let text = if choosing && store {
            "Открыть карточку"
        } else if choosing {
            "Выбрать"
        } else if store {
            "Показать предложения"
        } else {
            "Показать игры"
        };
        if hints == Hints::Keyboard {
            let action = row()
                .gap(px(10. * s))
                .h(px(52. * s))
                .rounded_full()
                .bg(rgb(WHITE))
                .pl(px(18. * s))
                .pr(px(26. * s))
                .child(cap(Pad::A, hints, s, true))
                .child(font(text, 20. * s, MED, NIGHT));
            submit = submit.child(control(
                "tv-input-accept",
                action,
                Press::Button(Pad::Start),
                cx,
            ));
        } else {
            submit = submit.child(hint(
                Pad::A,
                if choosing { text } else { "Ввод" },
                hints,
                s,
                true,
                cx,
            ));
            if !choosing {
                submit = submit.child(hint(Pad::Start, text, hints, s, false, cx));
            }
        }
        if choosing {
            submit = submit.child(hint(Pad::Left, "К вводу", hints, s, false, cx));
        }
        view.child(
            rect(l.pad, l.h - 104. * s, width, 56. * s)
                .flex()
                .justify_between()
                .items_center()
                .child(submit)
                .child(hint(Pad::B, "Назад", hints, s, false, cx)),
        )
    }

    fn couch_search_results(&self, x: f32, y: f32, w: f32, s: f32, cx: &mut Cx) -> Div {
        let state = &self.rt.couch;
        let total = state.rows.len();
        let index = state.index();
        let focus = state.search.edit.as_ref().is_some_and(|e| e.results);
        let mut pager = row().gap(px(14. * s));
        if total > 1 {
            pager = pager
                .child(control(
                    "tv-search-prev",
                    cap(Pad::LT, self.couch_hints(), s, false),
                    Press::Button(Pad::LT),
                    cx,
                ))
                .child(control(
                    "tv-search-next",
                    cap(Pad::RT, self.couch_hints(), s, false),
                    Press::Button(Pad::RT),
                    cx,
                ));
        }
        let header = rect(0., 0., w, 56. * s)
            .flex()
            .items_center()
            .justify_between()
            .child(font("Результаты", 24. * s, MED, WHITE))
            .child(pager);
        let mut rows = rect(x, y, w, 476. * s).child(header);
        if total == 0 {
            let empty_store = self.rt.shop.as_ref().is_none_or(|p| {
                p.region != self.region
                    || (p.listings().next().is_none() && p.epic_sales.is_empty())
            });
            let (msg, tip) = match state.tab {
                Tab::Store if self.rt.shop_refresh => ("Загружаем магазин…", ""),
                Tab::Store if empty_store => ("Каталог пока пуст", "Обновите магазин через меню"),
                Tab::Store if state.filter() != 0 => {
                    ("Нет совпадений", "Измените название или фильтр")
                }
                Tab::Store => ("Нет совпадений", "Ищем в загруженных предложениях"),
                _ if self.rt.loading => ("Загружаем библиотеку…", ""),
                _ => ("Нет совпадений", "Попробуйте другое название"),
            };
            return rows.child(
                rect(0., 64. * s, w, 395. * s)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .rounded(px(20. * s))
                    .bg(rgba(0xffffff06))
                    .gap(px(14. * s))
                    .child(icon("search", 38. * s, ICE))
                    .child(font(msg, 22. * s, MED, WHITE))
                    .when(!tip.is_empty(), |r| {
                        r.child(font(tip, 17. * s, MED, SILVER))
                    }),
            );
        }
        let first = CouchSearch::first(index, total);
        for (n, entry) in state
            .rows
            .iter()
            .enumerate()
            .skip(first)
            .take(CouchSearch::PAGE)
        {
            let selected = index == n;
            let bright = selected && focus;
            let (title, cover, kind, metadata) = match entry {
                Entry::Game(i, uid) => {
                    let Some(g) = self
                        .games
                        .get(*i)
                        .filter(|g| g.uid == *uid && self.visible(g))
                    else {
                        continue;
                    };
                    let status = if g.installed() {
                        "Установлена"
                    } else {
                        "В библиотеке"
                    };
                    (
                        &g.title,
                        g.library_art(Cover),
                        Cover,
                        font(
                            format!("{}   ·   {status}", g.store.label()),
                            15. * s,
                            MED,
                            if bright { 0x47566b } else { SILVER },
                        ).truncate(),
                    )
                }
                Entry::Offer(listing) if listing.available(self) => {
                    let offer = &listing.offer;
                    (
                        &offer.name,
                        offer.poster.unwrap_or(offer.cover),
                        if offer.poster.is_some() { Cover } else { Small },
                        storefront::quote_line(
                            self.tv_quote(listing),
                            Some(listing.store()),
                            w - 142. * s,
                            0.88 * s,
                            bright,
                            cx,
                        ),
                    )
                }
                _ => continue,
            };
            let py = (64. + (n - first) as f32 * 82.) * s;
            let width = if kind == Cover { 42. * s } else { 106. * s };
            let image = row().w(px(width)).h(px(63. * s)).rounded(px(7. * s));
            let local = match entry {
                Entry::Game(i, _) if local_art_fallback(&self.games[*i], Cover) => {
                    Some(&self.games[*i])
                }
                _ => None,
            };
            let thumb = if let Some(g) = local {
                image
                    .justify_center()
                    .bg(rgb(0x252c39))
                    .child(local_game_icon(g, 32. * s, 6. * s))
            } else if cover == "custom" {
                image
                    .justify_center()
                    .bg(rgb(0x252c39))
                    .child(icon("game", 24. * s, ICE))
            } else {
                image.child(picture(cover, kind, width, 63. * s, 7. * s))
            };
            let focus_shift = if n == index {
                state.progress
            } else if n == state.previous {
                1. - state.progress
            } else {
                0.
            };
            let line = rect(-5. * s * focus_shift, py, w, 74. * s)
                .flex()
                .items_center()
                .px(px(8. * s))
                .gap(px(16. * s))
                .bg(if bright {
                    rgba(0xf6faffff)
                } else if selected {
                    rgba(0xcfe8ff24)
                } else {
                    rgba(0xffffff09)
                })
                .rounded(px(14. * s))
                .border_1()
                .border_color(if selected {
                    rgba(0xc4e4ffb0)
                } else {
                    rgba(0xffffff00)
                })
                .child(thumb.flex_none())
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2. * s))
                        .child(
                            font(
                                title.clone(),
                                19. * s,
                                MED,
                                if bright { NIGHT } else { WHITE },
                            )
                            .truncate(),
                        )
                        .child(metadata),
                );
            rows = rows.child(control(
                format!("tv-result-{n}"),
                line,
                Press::Search(SearchPress::Result(n, entry.clone())),
                cx,
            ));
        }
        rows
    }

    fn couch_empty(&self, l: Layout, cx: &mut Cx) -> Div {
        let state = &self.rt.couch;
        let tab = state.tab;
        let (symbol, text) = match tab {
            Tab::Home | Tab::Library if self.rt.loading => ("library", "Загружаем библиотеку…"),
            Tab::Library if state.filtered() => ("search", "Игры не найдены"),
            Tab::Store if self.rt.shop_refresh && state.filtered() => ("bag", "Загружаем магазин…"),
            Tab::Store if state.filtered() => {
                ("search", "Нет совпадений в загруженных предложениях")
            }
            Tab::Friends if state.filter() == Tab::FRIEND_STARS => {
                ("star", "В избранном пока нет друзей")
            }
            Tab::Downloads => match state.filter() {
                1 => ("download", "Нет активных загрузок"),
                2 => ("download", "Нет доступных обновлений"),
                3 => ("clock", "В очереди нет загрузок"),
                4 => ("clock", "Нет запланированных загрузок"),
                5 => ("pause", "Нет загрузок на паузе"),
                _ => ("download", "Загрузок пока нет"),
            },
            _ if state.filter() != 0 => ("filter", "Нет результатов для этого фильтра"),
            Tab::Home | Tab::Library => ("library", "Здесь появятся ваши игры"),
            Tab::Store if self.rt.shop_refresh => ("bag", "Загружаем магазин…"),
            Tab::Store => ("bag", "Нет доступных предложений"),
            Tab::Friends => ("people", "Друзей пока нет"),
        };
        let s = l.scale;
        let mut body = rect(l.pad, l.h * 0.31, l.w - l.pad * 2., l.h * 0.38)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(20. * s))
            .child(icon(symbol, 62. * s, ICE))
            .child(font(text, 30. * s, MED, WHITE));
        if state.filtered() {
            body = body
                .child(
                    font(format!("«{}»", state.query()), 20. * s, MED, SILVER)
                        .max_w(px(l.w * 0.75))
                        .truncate(),
                )
                .child(hint(
                    Pad::A,
                    "Изменить поиск",
                    self.couch_hints(),
                    s,
                    true,
                    cx,
                ));
        } else if (tab == Tab::Friends && state.filter() == Tab::FRIEND_STARS)
            || (tab == Tab::Downloads && state.filter() != 0)
        {
            body = body.child(hint(Pad::A, "Фильтры", self.couch_hints(), s, true, cx));
        } else if state.filter() != 0 {
            body = body.child(font(
                state.tab.filters()[state.filter()],
                20. * s,
                MED,
                SILVER,
            ));
        } else {
            let action = match tab {
                Tab::Home | Tab::Downloads => Some("Открыть библиотеку"),
                Tab::Store if !self.rt.shop_refresh => Some("Обновить магазин"),
                Tab::Library | Tab::Friends if !self.rt.loading => Some("Аккаунты"),
                _ => None,
            };
            if let Some(title) = action {
                body = body.child(hint(Pad::A, title, self.couch_hints(), s, true, cx));
            }
        }
        body
    }

    fn couch_sheet(&self, l: Layout, sheet: &Sheet, cx: &mut Cx) -> Div {
        if let Some(settings) = sheet.settings.as_deref() {
            return self.couch_preferences(l, sheet, settings, cx);
        }
        if let Some(panel) = sheet.launch.as_deref().filter(|p| p.typing()) {
            return launch::keyboard(l, sheet, &panel.draft, self.couch_hints(), cx);
        }
        let s = l.scale;
        let hints = self.couch_hints();
        let purchase = sheet.basket.as_deref();
        let components = sheet.components.as_deref();
        let issue = components.and_then(|p| p.issue.as_deref());
        let launch = sheet.launch.as_ref().map(|p| &p.draft);
        let dropdown = sheet.game_dropdown();
        let w = (if dropdown {
            476.
        } else if purchase.is_some() || components.is_some() {
            820.
        } else if launch.is_some() {
            704.
        } else {
            610.
        } * s)
            .min(l.w - 2. * l.pad);
        let margin = if dropdown { 22. } else { 30. } * s;
        let inner = w - margin * 2.;
        let row_h = if dropdown { 52. } else if purchase.is_some() { 82. } else { 58. } * s;
        let mut note = sheet.note.clone();
        if let D::Friend(i) = self.popup {
            if let Some(id) = self.rt.contacts.get(i).and_then(|f| {
                if f.store == Store::Steam {
                    Some(f.id)
                } else {
                    f.linked_steam
                }
            }) {
                if let Some(level) = self.rt.decorations.get(id).and_then(|d| d.level) {
                    note.push_str(&format!("   ·   Уровень {level}"));
                }
                if let Some(profile) = self
                    .rt
                    .profiles
                    .get(&id)
                    .and_then(Option::as_ref)
                    .filter(|p| !p.member.is_empty())
                {
                    note.push_str(&format!("   ·   В Steam с {}", profile.member));
                }
            }
        }
        let closing = sheet.choices.iter().any(|row| matches!(row.2, Order::CloseGame));
        let game = sheet.controller_game(self).filter(|_| {
            !closing && purchase.is_none() && launch.is_none() && !sheet.wish_choices()
        });
        if let Some(i) = game.filter(|_| !sheet.product) {
            if let Some((won, total)) = self.active_trophies(i) {
                note.push_str(&format!("   ·   Достижения {won} / {total}"));
            }
        }
        let mut metrics = Vec::new();
        if let Some(p) = components.filter(|p| !p.summary.is_empty()) {
            metrics.push(p.summary.clone());
        }
        let mut prices = Vec::new();
        if let Some(i) = game.filter(|_| sheet.product) {
            prices = self.couch_offer_prices(i);
            if let Some(d) = self.product_details(i) {
                if !d.summary.is_empty() {
                    note.clone_from(&d.summary);
                }
                if let Some(rate) = d.steamdb_rating.filter(|v| v.is_finite()) {
                    metrics.push(format!("Рейтинг   {rate:.2}%").replace('.', ","));
                }
                if let Some(players) = d.players {
                    metrics.push(format!("Сейчас в игре   {}", product_page::count(players)));
                }
            }
        }
        let lines = if matches!(self.popup, D::Remove(..)) {
            let measured = note.lines()
                .map(|line| product_page::lines(line, inner, 17. * s, REG, cx).max(1))
                .sum();
            removal_lines(measured, l, sheet.choices.len())
        } else if dropdown || note.contains('\n') {
            product_page::lines(&note, inner, 17. * s, REG, cx).clamp(1, 4)
        } else {
            note.chars().count().div_ceil(53).clamp(1, 4)
        };
        let support = game.and_then(|i| self.couch_controller(i));
        let extra = usize::from(!metrics.is_empty()) + usize::from(issue.is_some());
        let base = (99. + lines as f32 * 25. + 34. * extra as f32) * s;
        let feature = purchase.and_then(|p| p.feature.as_ref());
        let args = launch
            .filter(|d| !d.picker)
            .map(|d| launch::arguments(d, margin, base, inner, s));
        let top = base
            + if feature.is_some() {
                96. * s
            } else {
                args.as_ref().map_or(0., |(_, h)| *h)
            };
        let account = purchase
            .map(|p| p.account.as_str())
            .filter(|a| !a.is_empty());
        let badge = if account.is_some() {
            (inner * 0.39).min(268. * s)
        } else {
            0.
        };
        let reserved = if dropdown { 189. } else { 125. } * s;
        let count = sheet
            .choices
            .len()
            .min((((l.h - top - reserved) / row_h).floor() as usize).max(1));
        let first = sheet.selected.saturating_sub(count.saturating_sub(1));
        let h = top + row_h * count as f32 + 74. * s;
        let (x, y) = if dropdown {
            (l.w - l.pad - w, (84. * s).min((l.h - h).max(0.)))
        } else {
            ((l.w - w) * 0.5, (l.h - h) * 0.5)
        };
        let mark = game.filter(|_| dropdown).and_then(|i| {
            let g = &self.games[i];
            if local_art_fallback(g, Cover) || local_art_fallback(g, Logo) {
                Some(local_game_icon(g, 34. * s, 7. * s))
            } else {
                personal_icon(g).map(|source| game_glyph(Some(source), 34. * s, WHITE))
            }
        });
        let indent = if mark.is_some() { 45. * s } else { 0. };
        let mut panel = rect(x, y, w, h)
            .rounded(px(24. * s))
            .bg(rgb(0x1b1e25))
            .border_1()
            .border_color(rgba(0xffffff29))
            .when_some(mark, |node, image| {
                node.child(rect(margin, 26. * s, 34. * s, 34. * s).child(image))
            })
            .child(label(
                margin + indent,
                43. * s,
                inner - indent - if support.is_some() { 42. * s } else { badge },
                sheet.title.clone(),
                28. * s,
                BOLD,
                WHITE,
            ))
            .child(
                rect(margin, 71. * s, inner, 25. * s * lines as f32)
                    .overflow_hidden()
                    .line_height(px(25. * s))
                    .text_size(px(17. * s))
                    .text_color(rgb(SILVER))
                    .line_clamp(lines)
                    .child(display_text(note)),
            );
        if self.popup == D::SteamSetup {
            if let Some(ratio) = self.rt.steam_setup_fraction {
                panel = panel.child(navigation_meter(margin, top - 15. * s, inner, ratio));
            }
        }
        if !metrics.is_empty() {
            panel = panel.child(label(
                margin,
                top - if issue.is_some() { 66. } else { 32. } * s,
                inner,
                metrics.join("      ·      "),
                17. * s,
                MED,
                WHITE,
            ));
        }
        if let Some(issue) = issue {
            panel = panel.child(label(
                margin,
                top - 32. * s,
                inner,
                issue.to_owned(),
                17. * s,
                MED,
                0xffc089,
            ));
        }
        if let Some(support) = support {
            panel = panel.child(
                rect(w - margin - 28. * s, 29. * s, 28. * s, 28. * s)
                    .child(controller_icon(support, 28. * s)),
            );
        }
        if let Some(text) = account {
            panel = panel.child(
                label(
                    margin + inner - badge + 8. * s,
                    43. * s,
                    badge - 8. * s,
                    text.to_owned(),
                    16. * s,
                    MED,
                    SILVER,
                )
                .text_right(),
            );
        }
        if let Some((title, details)) = feature {
            let item = rect(margin, base, inner, row_h - 6. * s)
                .rounded(px(12. * s))
                .bg(rgb(0x282e39));
            panel = panel.child(basket::product_row(
                item, inner, s, "steam", title, details, false,
            ));
        }
        if let Some((args, _)) = args {
            panel = if let Some(input) = sheet
                .choices
                .iter()
                .position(|row| matches!(row.2, Order::LaunchInput(_)))
                .filter(|n| (first..first + count).contains(n))
            {
                panel.child(control(
                    format!("tv-launch-field-{}", sheet.id),
                    args,
                    Press::Sheet(sheet.id, Some(input)),
                    cx,
                ))
            } else {
                panel.child(args)
            };
        }
        let download_counts = (self.rt.couch.tab == Tab::Downloads
            && matches!(sheet.choices.first(), Some((_, _, Order::Filter(_)))))
        .then(|| self.couch_download_counts());
        for (n, (symbol, name, order)) in sheet.choices.iter().enumerate().skip(first).take(count) {
            let selected = n == sheet.selected;
            let color = if selected {
                NIGHT
            } else if matches!(order, Order::AskCloseGame | Order::CloseGame) {
                0xffaaa6
            } else {
                WHITE
            };
            let name = choice_name(symbol, name, *order, &prices);
            let item = rect(
                margin,
                top + (n - first) as f32 * row_h,
                inner,
                row_h - 6. * s,
            )
            .rounded(px(12. * s))
            .bg(rgb(if selected { WHITE } else { 0x272b35 }));
            let item = if let Some((_, details)) =
                purchase.and_then(|p| p.rows.iter().find(|(index, _)| *index == n))
            {
                basket::product_row(item, inner, s, symbol, &name, details, selected)
            } else {
                let mid = (row_h - 6. * s) * 0.5;
                let component = components.and_then(|p| p.options.get(n));
                let item = item
                    .child(glyph(17. * s, mid, symbol, 21. * s, color))
                    .child(label(
                        52. * s,
                        mid,
                        inner - if component.is_some() { 274. } else { 78. } * s,
                        name,
                        18. * s,
                        MED,
                        color,
                    ));
                if let (Some(counts), Order::Filter(i)) = (&download_counts, order) {
                    item.child(
                        label(
                            inner - 100. * s,
                            mid,
                            78. * s,
                            counts[*i].to_string(),
                            18. * s,
                            MED,
                            if selected { NIGHT } else { SILVER },
                        )
                        .text_right(),
                    )
                } else if let Some((on, delta)) = component {
                    item.child(
                        label(
                            inner - 216. * s,
                            mid,
                            130. * s,
                            delta.clone(),
                            17. * s,
                            MED,
                            if selected { NIGHT } else { SILVER },
                        )
                        .text_right(),
                    )
                    .child(preferences::switch(
                        inner - 67. * s,
                        mid,
                        s,
                        *on,
                        selected,
                    ))
                } else if let (
                    Some(draft),
                    Order::Launch(_, crate::install::play::Edit::Toggle(flag)),
                ) = (launch, order)
                {
                    item.child(preferences::switch(
                        inner - 67. * s,
                        mid,
                        s,
                        draft.active(flag),
                        selected,
                    ))
                } else {
                    item
                }
            };
            panel = panel.child(control(
                format!("tv-choice-{}-{n}", sheet.id),
                item,
                Press::Sheet(sheet.id, Some(n)),
                cx,
            ));
        }
        let mut footer = rect(margin, h - 58. * s, inner, 40. * s)
            .flex()
            .items_center()
            .justify_end()
            .gap(px(26. * s));
        if sheet.choices.len() > count {
            let track = row_h * count as f32 - 6. * s;
            let thumb = track * count as f32 / sheet.choices.len() as f32;
            let y = (track - thumb) * first as f32 / (sheet.choices.len() - count) as f32;
            panel = panel.child(
                rect(w - 18. * s, top, 3. * s, track)
                    .rounded_full()
                    .bg(rgba(0xffffff21))
                    .child(rect(0., y, 3. * s, thumb).rounded_full().bg(rgb(SILVER))),
            );
            if components.is_some() && inner >= 655. * s {
                footer = footer.child(
                    row()
                        .gap(px(9. * s))
                        .child(cap(Pad::LT, hints, s, false))
                        .child(cap(Pad::RT, hints, s, false))
                        .child(font("К началу и концу", 17. * s, MED, SILVER)),
                );
            }
        }
        for (button, text, choice) in [
            (Pad::A, "Выбрать", Some(sheet.selected)),
            (Pad::B, "Назад", None),
        ] {
            let node = row()
                .gap(px(10. * s))
                .child(cap(button, hints, s, false))
                .child(font(text, 17. * s, MED, WHITE));
            footer = footer.child(control(
                format!("tv-sheet-{}-{button:?}-{choice:?}", sheet.id),
                node,
                Press::Sheet(sheet.id, choice),
                cx,
            ));
        }
        let painted = sheet.on_paint(first, count);
        let overlay = rect(0., 0., l.w, l.h)
            .bg(rgba(if dropdown { 0x05070a82 } else { 0x05070abe }))
            .occlude();
        let content = div()
            .id(ElementId::Name(format!("tv-sheet-{}", sheet.id).into()))
            .size_full()
            .when(dropdown, |node| {
                node.child(control(
                    format!("tv-sheet-outside-{}", sheet.id),
                    rect(0., 0., l.w, l.h),
                    Press::Sheet(sheet.id, None),
                    cx,
                ))
            })
            .child(panel.occlude().child(footer))
            .child(
                canvas(|_, _, _| (), move |_, _, _, _| painted())
                    .absolute()
                    .top_0()
                    .left_0()
                    .size(px(1.)),
            );
        // A new plan gets a new ticket even for an individual switch. Keep
        // the animation keyed to the stage so the list stays still on edits.
        if self.motion && !self.demo && matches!(self.popup, D::InstallDisk(_) | D::Components(_)) {
            let stage = match components {
                Some(p) if !p.summary.is_empty() => "tv-install-options",
                Some(_) if sheet.choices.len() > 1 => "tv-install-retry",
                Some(_) => "tv-install-check",
                None => "tv-install-disk",
            };
            overlay.child(content.with_animation(
                stage,
                Animation::new(std::time::Duration::from_millis(180)).with_easing(motion::smooth),
                move |node, t| {
                    node.relative()
                        .top(px(s * (1. - t) * 12.))
                        .opacity(0.55 + 0.45 * t)
                },
            ))
        } else {
            overlay.child(content)
        }
    }
}

fn removal_lines(measured: usize, layout: Layout, actions: usize) -> usize {
    // Keep Cancel and all available removal options visible even when the
    // game path wraps across several lines.
    let fixed = 99. + actions as f32 * 58. + 125.;
    let limit = ((layout.h / layout.scale - fixed) / 25.).floor().clamp(4., 12.);
    measured.clamp(1, limit as usize)
}

fn choice_name(symbol: &str, name: &str, order: Order, prices: &[(&str, String)]) -> String {
    if matches!(
        order,
        Order::Act(A::Ui(Cmd::FreeLicense(
            crate::free_license::Action::Open { .. }
        )))
    ) {
        return "Получить в Steam".into();
    }
    prices
        .iter()
        .find(|(store, _)| {
            (symbol == "steam" && *store == "Steam") || (symbol == "epic" && *store == "Epic Games")
        })
        .map_or_else(
            || name.to_owned(),
            |(store, price)| format!("Открыть {store}   ·   {price}"),
        )
}

struct ProductLayout {
    top: f32,
    text_w: f32,
    gallery_x: f32,
    gallery_y: f32,
    gallery_w: f32,
    gallery_h: f32,
    thumb: f32,
    story_y: f32,
    font: f32,
    line: f32,
    rows: usize,
}

impl ProductLayout {
    fn new(l: Layout) -> Self {
        let s = l.scale;
        let body = (l.h - 228. * s).clamp(340. * s, 610. * s);
        let top = (l.h - body) * 0.5;
        let gallery_w = (l.product_width() * 0.555).min(body * 1.36);
        let gallery_x = l.w - l.pad - gallery_w;
        let gallery_h = gallery_w * 9. / 16.;
        let thumb = (gallery_w - 3. * l.gap) / 4.;
        let gallery_y = (l.h - gallery_h - l.gap - thumb * 9. / 16.) * 0.5;
        let text_w = gallery_x - l.pad - 46. * s;
        let story_y = top + 281. * s;
        let font = (19. * s).max(14.);
        let line = (1.42 * font).ceil();
        let rows = ((top + body - story_y) / line).floor().clamp(2., 11.) as usize;
        Self {
            top,
            text_w,
            gallery_x,
            gallery_y,
            gallery_w,
            gallery_h,
            thumb,
            story_y,
            font,
            line,
            rows,
        }
    }
}

// Translate within the rounded viewport. A rectangular scissor on its own
// would cut an incoming image's corners square at the edges of the stage.
fn shot_frame(w: f32, h: f32, offset: f32) -> [f32; 4] {
    let inset = 0.055 * offset.abs();
    [
        if offset > 0. { w * inset } else { 0. },
        h * inset * 0.5,
        w * (1. - inset),
        h * (1. - inset),
    ]
}

fn shot_outline(x: f32, y: f32, w: f32, h: f32, radius: f32, scale: f32) -> Div {
    let edge = (3. * scale).max(1.5);
    let gap = edge * 1.8;
    rect(x - gap, y - gap, w + 2. * gap, h + 2. * gap)
        .rounded(px(radius + gap))
        .border(px(edge))
        .border_color(rgb(WHITE))
}

fn couch_photo(shot: Shot, w: f32, h: f32, corner: f32) -> Div {
    let (key, kind) = shot.full;
    if key == "custom" {
        return rect(0., 0., w, h).rounded(px(corner)).bg(rgb(0x171b23));
    }
    let small = shot.thumb;
    let fallback = move || {
        let mut frame = rect(0., 0., w, h).rounded(px(corner)).bg(rgb(0x171b23));
        if (key, kind) != small {
            frame = frame.child(
                picture(small.0, small.1, w, h, corner)
                    .absolute()
                    .top_0()
                    .left_0()
                    .object_fit(ObjectFit::Contain)
                    .with_fallback(move || {
                        rect(0., 0., w, h)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("grid", 32., SILVER))
                            .into_any_element()
                    }),
            );
        } else {
            frame = frame
                .flex()
                .items_center()
                .justify_center()
                .child(icon("grid", 32., SILVER));
        }
        frame.into_any_element()
    };
    rect(0., 0., w, h)
        .rounded(px(corner))
        .bg(rgb(0x080a0d))
        .overflow_hidden()
        .child(
            picture(key, kind, w, h, corner)
                .object_fit(ObjectFit::Contain)
                .with_loading(fallback.clone())
                .with_fallback(fallback),
        )
}

impl Launcher {
    pub(crate) fn couch_story_layout(&self, w: f32, h: f32, home: bool) -> (f32, f32, usize) {
        let frame = ProductLayout::new(Layout::new(w, h, self.rt.couch.tab).product_column(home));
        (frame.text_w, frame.font, frame.rows)
    }

    fn couch_summary(&self, l: Layout, card: &ProductCard, cx: &mut Cx) -> Div {
        let viewport = l;
        let l = l.product_column(card.home);
        let s = l.scale;
        let f = ProductLayout::new(l);
        let g = &self.games[card.index];
        let zoom = card.zoom_progress();
        let mut view = rect(0., 0., l.w, l.h).overflow_hidden();
        if zoom > 0. {
            view = view.child(rect(0., 0., l.w, l.h).bg(rgb(NIGHT)).opacity(zoom));
        }
        let mid = 58. * s;
        let mut header = rect(l.pad, mid - 24. * s, l.product_width(), 48. * s)
            .flex()
            .items_center()
            .justify_between();
        let full = zoom >= 0.5;
        let mut heading = Self::couch_product_heading(
            l,
            if full {
                &g.title
            } else if card.home {
                "Об игре"
            } else {
                "Магазин"
            },
        );
        if g.owned && !full {
            heading = heading.child(
                row()
                    .gap(px(8. * s))
                    .child(icon("check", 17. * s, GREEN))
                    .child(font("В библиотеке", 16. * s, MED, GREEN)),
            );
        }
        header = header.child(heading);
        if !card.home && !full && !g.owned && self.stores(card.index).1 {
            if let Some((note, issue)) = self.epic_wish_message() {
                header = header.child(
                    font(note, 17. * s, MED, if issue { 0xffc089 } else { SILVER })
                        .min_w_0()
                        .max_w(px(l.product_width() * 0.53))
                        .truncate(),
                );
            }
        }
        view = view.child(header.opacity(motion::smooth((2. * zoom - 1.).abs())));
        if zoom < 1. {
            view = view.child(self.couch_product_info(l, &f, card, cx).opacity(1. - zoom));
        }
        view.child(self.couch_gallery(viewport, &f, card, cx))
            .child(self.couch_product_footer(l, card, false, cx))
            .when(zoom > 0. && zoom < 1., |d| {
                d.child(rect(0., 0., l.w, l.h).occlude())
            })
    }

    fn couch_product_heading(l: Layout, title: &str) -> Div {
        let s = l.scale;
        row()
            .min_w_0()
            .max_w(px(l.product_width()))
            .gap(px(Layout::BRAND_GAP * s))
            .child(
                svg()
                    .path("dash-srez.svg")
                    .flex_none()
                    .w(px(Layout::BRAND_WIDTH * s))
                    .h(px(23. * s))
                    .text_color(rgb(WHITE)),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(1.))
                    .h(px(22. * s))
                    .bg(rgba(0xffffff4a)),
            )
            .child(
                font(title.to_owned(), 19. * s, MED, WHITE)
                    .min_w_0()
                    .max_w(px(l.product_title_width()))
                    .truncate(),
            )
    }

    fn couch_product_info(
        &self,
        l: Layout,
        f: &ProductLayout,
        card: &ProductCard,
        cx: &mut Cx,
    ) -> Div {
        let g = &self.games[card.index];
        let sources = self.product_sources(card.index);
        let data = sources.map(|s| s.main);
        let store = card.seller(self);
        let s = l.scale;
        let w = f.text_w;
        let by = sources
            .map(|d| {
                [d.field(|d| &d.developer), d.field(|d| &d.release)]
                    .into_iter()
                    .filter(|v| !v.is_empty())
                    .collect::<Vec<_>>()
                    .join("   ·   ")
            })
            .unwrap_or_default();
        let rating = data
            .and_then(|d| d.steamdb_rating)
            .filter(|r| (0.0..=100.0).contains(r));
        let online = data.and_then(|d| d.players);
        let genres = sources
            .map(|d| {
                if d.main.genres.is_empty() {
                    d.tags()
                } else {
                    &d.main.genres
                }
            })
            .map(|tags| {
                tags.iter()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("   ·   ")
            })
            .unwrap_or_default();
        let mark = if card.home {
            shelf::library_mark(g, w, 62. * s, s, cx)
        } else {
            shelf::couch_mark(Some(g.key), &g.title, w, 62. * s, s)
        };
        let mut info = rect(l.pad, f.top, w, l.h - 2. * f.top)
            .child(mark)
            .child(label(0., 81. * s, w, by, 17. * s, MED, SILVER));
        let time = play_time(g.time).filter(|_| g.owned && !card.home);
        let trophies = self
            .active_trophies(card.index)
            .filter(|(_, total)| g.owned && !card.home && *total > 0);
        let metrics = [
            if time.is_some() {
                ("Время в игре", time, WHITE)
            } else {
                (
                    "Рейтинг",
                    rating.map(|v| format!("{v:.2}%").replace('.', ",")),
                    0xffd48c,
                )
            },
            if let Some((won, total)) = trophies {
                ("Достижения", Some(format!("{won} / {total}")), 0xffd48c)
            } else {
                ("Сейчас в игре", online.map(product_page::count), GREEN)
            },
        ];
        let mut x = 0.;
        for (title, value, color) in metrics {
            if let Some(value) = value {
                info = info
                    .child(label(x, 126. * s, w * 0.45, title, 15. * s, MED, SILVER))
                    .child(label(x, 158. * s, w * 0.45, value, 26. * s, BOLD, color));
                x += (195. * s).min(w * 0.5);
            }
        }
        if x == 0. && !genres.is_empty() {
            info = info.child(label(0., 144. * s, w, genres, 19. * s, MED, WHITE));
        }
        let mut platforms = rect(0., 192. * s, w, 30. * s)
            .flex()
            .items_center()
            .gap(px(12. * s))
            .child(icon(store.icon(), 20. * s, WHITE))
            .child(font(store.label(), 17. * s, MED, WHITE));
        if let Some((won, total)) = trophies {
            let bar = w * 0.34;
            let fraction = won.min(total) as f32 / total as f32;
            platforms = platforms.child(icon("trophy", 17. * s, 0xffd48c)).child(
                div()
                    .relative()
                    .w(px(bar))
                    .h(px(5. * s))
                    .rounded_full()
                    .bg(rgba(0xffffff29))
                    .child(
                        rect(0., 0., bar * fraction, 5. * s)
                            .rounded_full()
                            .bg(rgb(0xffd48c)),
                    ),
            );
        }
        if let Some(supported) = self.couch_controller(card.index) {
            platforms = platforms.child(controller_icon(supported, 26. * s));
        }
        info = info
            .child(platforms)
            .child(rect(0., 232. * s, w, 1.).bg(rgba(0xffffff27)))
            .child(label(
                0.,
                259. * s,
                w * 0.5,
                "Описание",
                19. * s,
                MED,
                WHITE,
            ));
        let last = card.story.len().saturating_sub(f.rows) as f32;
        let scroll = card.story_scroll.clamp(0., last);
        let height = f.rows as f32 * f.line;
        if last > 0. {
            let thumb = (height * f.rows as f32 / card.story.len() as f32).max(16. * s);
            info = info.child(
                rect(w + 12. * s, f.story_y - f.top, 3. * s, height)
                    .rounded_full()
                    .bg(rgba(0xffffff1f))
                    .child(
                        rect(0., (height - thumb) * scroll / last, 3. * s, thumb)
                            .rounded_full()
                            .bg(rgba(0xffffffb0)),
                    ),
            );
            let mut paging = rect(w * 0.49, 242. * s, w * 0.51, 34. * s)
                .flex()
                .items_center()
                .justify_end()
                .gap(px(9. * s));
            for (key, icon_name) in [(Pad::Up, "up"), (Pad::Down, "down")] {
                if key == Pad::Down {
                    paging = paging.child(font(
                        format!("{:.0}%", 100. * scroll / last),
                        15. * s,
                        MED,
                        SILVER,
                    ));
                }
                paging = paging.child(control(
                    format!("tv-story-{icon_name}"),
                    row()
                        .justify_center()
                        .size(px(28. * s))
                        .rounded_full()
                        .bg(rgba(0xffffff19))
                        .child(icon(icon_name, 15. * s, WHITE)),
                    Press::Story(card.page_token, key),
                    cx,
                ));
            }
            info = info.child(paging);
        }
        if card.story.is_empty() {
            info = info.child(label(
                0.,
                f.story_y - f.top + f.line / 2.,
                w,
                "Описание пока недоступно",
                f.font,
                REG,
                SILVER,
            ));
        }
        let mut story = rect(0., f.story_y - f.top, w, height).overflow_hidden();
        for (n, line) in card
            .story
            .iter()
            .enumerate()
            .skip(scroll.floor() as usize)
            .take(f.rows + 1)
        {
            story = story.child(label(
                0.,
                (n as f32 - scroll + 0.5) * f.line,
                w,
                line.clone(),
                f.font,
                REG,
                0xe0e3e9,
            ));
        }
        info.child(story)
    }

    fn couch_gallery(&self, l: Layout, f: &ProductLayout, card: &ProductCard, cx: &mut Cx) -> Div {
        let s = l.scale;
        let zoom = card.zoom_progress();
        let lerp = |a: f32, b: f32| a + (b - a) * zoom;
        let x = lerp(f.gallery_x, l.pad * 0.5);
        let y = lerp(f.gallery_y, 95. * s);
        let w = lerp(f.gallery_w, l.w - l.pad);
        let h = lerp(f.gallery_h, l.h - 192. * s);
        let radius = lerp(17. * s, 5. * s);
        if card.shots.is_empty() {
            let g = &self.games[card.index];
            let frame = rect(x, (l.h - h) / 2., w, h)
                .rounded(px(radius))
                .overflow_hidden()
                .bg(rgb(PANEL));
            let frame = if card.home && local_art_fallback(g, Hero) {
                let side = h.min(w) * 0.48;
                frame.flex().items_center().justify_center()
                    .child(local_game_icon(g, side, side * 0.18))
            } else if has_wide_art(card.background) {
                frame.child(picture(card.background, Hero, w, h, radius))
            } else {
                frame
            };
            return frame.child(cover_outline(w, h, radius));
        }
        let mut stage = rect(0., 0., w, h)
            .rounded(px(radius))
            .overflow_hidden()
            .bg(rgb(0x080a0d));
        for (shot, offset, alpha) in card.gallery_frames() {
            let [dx, dy, width, height] = shot_frame(w, h, offset);
            let photo = couch_photo(shot, width, height, radius)
                .left(px(dx))
                .top(px(dy))
                .when(shot.trailer.is_some(), |d| {
                    d.child(trailer::play_badge(width, height, 68. * s))
                });
            stage = stage.child(photo.opacity(alpha));
        }
        stage = stage.child(cover_outline(w, h, radius));
        if card.waiting_for_shot() {
            stage = stage.child(
                rect(w - 148. * s, h - 52. * s, 132. * s, 36. * s)
                    .rounded_full()
                    .bg(rgba(0x080a0dcc))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(font("Загрузка…", 16. * s, MED, WHITE)),
            );
        }
        let mut gallery = rect(x, y, w, l.h - y).child(control(
            format!("tv-main-shot-{}", card.ticket),
            stage,
            Press::Gallery(card.ticket),
            cx,
        ));
        if card.shots.len() > 1 {
            let size = 38. * s;
            for (key, symbol, left) in [
                (Pad::LB, "left", 14. * s),
                (Pad::RB, "right", w - size - 14. * s),
            ] {
                gallery = gallery.child(control(
                    format!("tv-gallery-{symbol}"),
                    rect(left, (h - size) * 0.5, size, size)
                        .rounded_full()
                        .bg(rgba(0x080a0da8))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(symbol, 20. * s, WHITE)),
                    Press::Button(key),
                    cx,
                ));
            }
        }
        if zoom >= 0.5 || card.shots.len() < 2 {
            return gallery;
        }
        let len = card.shots.len();
        let count = len.min(4);
        let (first, focus) = card.thumb_strip();
        let tw = if count < 4 {
            (f.gallery_w - l.gap * 2.) / 3.
        } else {
            f.thumb
        };
        let th = f.thumb * 9. / 16.;
        let pitch = tw + l.gap;
        let left = (f.gallery_w - pitch * count as f32 + l.gap) * 0.5;
        let r = 9. * s;
        let margin = (7. * s).max(3.);
        let mut strip = rect(
            f.gallery_x - x - margin,
            h + l.gap - margin,
            f.gallery_w + margin * 2.,
            th + margin * 2.,
        )
        .overflow_hidden()
        .opacity(1. - zoom * 2.);
        for slot in first.floor() as usize..first.ceil() as usize + count {
            let n = slot % len;
            let t = card.shots[n].thumb;
            let selected = 1. - (slot as f32 - focus).abs().min(1.);
            let pos = slot as f32 - first;
            let button = rect(margin + left + pitch * pos, margin, tw, th)
                .rounded(px(r))
                .bg(rgb(PANEL))
                .opacity((pos + 1.).min(count as f32 - pos).clamp(0., 1.))
                .when(t.0 != "custom", |v| {
                    v.child(picture(t.0, t.1, tw, th, r).opacity(0.7 + 0.3 * selected))
                })
                .when(card.shots[n].trailer.is_some(), |v| {
                    v.child(trailer::play_badge(tw, th, 28. * s))
                })
                .child(cover_outline(tw, th, r));
            strip = strip.child(control(
                format!("tv-shot-{}-{n}", card.ticket),
                button,
                Press::Shot(card.ticket, n),
                cx,
            ));
        }
        gallery.child(strip.child(shot_outline(
            margin + left + pitch * (focus - first),
            margin,
            tw,
            th,
            r,
            s,
        )))
    }

    fn couch_product_footer(
        &self,
        l: Layout,
        card: &ProductCard,
        personal: bool,
        cx: &mut Cx,
    ) -> Div {
        let hints = self.couch_hints();
        let s = l.scale.min(l.w / if personal { 1290. } else { 1450. });
        let zoom = card.zoom_progress();
        let page_hint = |key, text, primary, cx: &mut Cx| {
            // Product actions are locked in full-screen mode. Use the same
            // guarded toggle as the enlarged image for its Back control.
            let press = if key == Pad::B && card.zoom {
                Press::Gallery(card.ticket)
            } else {
                Press::Product(card.page_token, key, None)
            };
            control(
                format!("tv-product-{}-{key:?}", card.page_token),
                hint_node(key, text, hints, s, primary),
                press,
                cx,
            )
        };
        let mut actions = row().gap(px(20. * s));
        let mut tools = row().gap(px(23. * s));
        if card.home && zoom < 1. {
            let game = &self.games[card.index];
            let entry = Entry::Game(card.index, game.uid.clone());
            actions = actions.child(self.command_hint(
                &entry,
                Pad::A,
                self.couch_primary(&entry),
                s,
                true,
                cx,
            ));
            if let Some(stage) = self.rt.steam_launch_status(&game.uid) {
                actions = actions.child(font(stage, 18. * s, MED, SILVER));
            } else if let Some(t) = self.couch_transfer(&entry) {
                actions = actions.gap(px(18. * s)).child(self.couch_meter(
                    t,
                    transfer::Slot::Product,
                    l.w - l.pad * 2.,
                    s,
                ));
            }
            actions = actions.child(page_hint(Pad::Y, "Действия", false, cx));
            if personal {
                tools = tools.child(page_hint(Pad::Down, "Об игре", false, cx));
            } else if self.has_couch_awards(card.index) {
                actions = actions.child(page_hint(Pad::Back, "Достижения", false, cx));
            }
        } else if zoom < 1. {
            actions = actions.child(page_hint(Pad::A, "Предложения", true, cx));
            for (store, price) in self.couch_offer_prices(card.index) {
                let store = if store == "Steam" { Store::Steam } else { Store::Epic };
                let symbol = store.icon();
                actions = actions.child(control(
                    format!("tv-price-{symbol}"),
                    storefront::quote_line(
                        self.tv_product_quote(card.index, store, &price),
                        Some(store),
                        174. * s,
                        s,
                        false,
                        cx,
                    ),
                    Press::Product(card.page_token, Pad::A, None),
                    cx,
                ));
            }
        }
        if !personal && zoom < 1. {
            tools = tools.child(page_hint(Pad::Down, "Издания", false, cx));
        }
        if !personal && zoom < 1. && !card.shots.is_empty() {
            let text = if card.trailer().is_some() {
                "Трейлер"
            } else {
                "Во весь экран"
            };
            tools = tools.child(control(
                format!("tv-open-media-{}", card.ticket),
                hint_node(Pad::X, text, hints, s, false),
                Press::Gallery(card.ticket),
                cx,
            ));
        }
        if !card.home && zoom < 1. && !self.games[card.index].owned {
            let (label, saved, command) = self.wish_control(card.index);
            let secondary = self.wish_secondary(card.index);
            let store = self.wish_primary_store(card.index).unwrap_or(Store::Local);
            let name = if command == crate::wishlist::Action::Wait
                && secondary.is_none_or(|w| w.2 == crate::wishlist::Action::Wait)
            {
                label
            } else if secondary.is_some() {
                "Желаемое"
            } else if saved && command != crate::wishlist::Action::Retry {
                "Убрать из желаемого"
            } else {
                label
            };
            let alternate = secondary.map(|w| w.2);
            let painted = card.on_wish_paint(command, alternate);
            let mut node = hint_node(Pad::Y, name, hints, s, false).child(
                canvas(|_, _, _| (), move |_, _, _, _| painted())
                    .absolute()
                    .top_0()
                    .left_0()
                    .size(px(1.)),
            );
            if saved || secondary.is_some() {
                let symbol = if store == Store::Local {
                    "heart_on"
                } else {
                    store.icon()
                };
                node = node.child(icon(symbol, 19. * s, if saved { GREEN } else { SILVER }));
            }
            if let Some((_, epic_saved, _)) = secondary {
                node = node.child(icon(
                    "epic",
                    19. * s,
                    if epic_saved { GREEN } else { SILVER },
                ));
            }
            tools = tools.child(control(
                format!("tv-card-wish-{}-{saved}", card.ticket),
                node,
                Press::WishCard(card.wish_stamp(), command, alternate),
                cx,
            ));
        }
        rect(l.pad, l.h - 96. * s, l.w - l.pad * 2., 88. * s)
            .flex()
            .items_center()
            .justify_between()
            .child(actions.opacity(1. - zoom))
            .child(
                row()
                    .gap(px(23. * s))
                    .child(tools.opacity(1. - zoom))
                    .child(page_hint(Pad::B, "Назад", false, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    #[gpui::test]
    fn download_press_survives_progress_but_not_a_rebound_action(cx: &mut gpui::TestAppContext) {
        use crate::library::downloads::Transfer;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.rt.couch.tab = Tab::Downloads;
            let mut active = Transfer::pending(Target::Steam(123), "Active".into(), Some('D'));
            active.phase = Phase::Downloading;
            active.total = 100;
            a.rt.transfers = vec![active];
            let keys = |a: &Launcher| {
                let entry = Entry::Download(0, a.rt.transfers[0].target.clone());
                let binding = Rc::new(a.couch_action_binding(&entry));
                let button = Press::Bound(Pad::A, binding.clone());
                let tile = Press::Select(Tab::Downloads, 0, entry, Some(binding));
                [press_key(&button).unwrap(), press_key(&tile).unwrap()]
            };
            let pressed = keys(a);
            a.rt.transfers[0].done = 15;
            assert_eq!(pressed, keys(a));
            a.rt.transfers[0].phase = Phase::Paused;
            assert_ne!(pressed, keys(a));
            a.rt.transfers[0].phase = Phase::Downloading;
            a.rt.transfers[0].target = Target::Steam(456);
            assert_ne!(pressed, keys(a));
        });
    }

    #[::core::prelude::v1::test]
    fn removal_prompt_fits_wrapped_path_and_all_actions() {
        for (w, h) in [(740., 450.), (1280., 720.), (1920., 1080.)] {
            let l = Layout::new(w, h, Tab::Library);
            for actions in 1..=3 {
                assert_eq!(removal_lines(7, l, actions), 7);
                let lines = removal_lines(100, l, actions);
                assert!((99. + lines as f32 * 25. + actions as f32 * 58. + 125.) * l.scale <= h);
            }
        }
    }

    #[::core::prelude::v1::test]
    fn couch_local_icon_never_replaces_independent_banner_or_logo() {
        let mut game = Game::new(
            "xbox-Test_123!Game", "Block Game", Store::Local,
            (0, 0), 1, 'D', "", None, 0x18202c,
        );
        game.sources.push(crate::model::Launch {
            target: crate::model::Target::Xbox("Test_123!Game".into()),
            dir: r"D:\Games\BlockGame".into(),
            bytes: 1,
        });
        assert!(library_backdrop(&game).is_none());
        assert!(original_backdrop(&game).is_none());
        game.artwork[2] = Some("custom-wordmark");
        assert_eq!(library_backdrop(&game), Backdrop::new("custom", "custom-wordmark"));
        game.artwork[1] = Some("custom-banner");
        assert_eq!(library_backdrop(&game), Backdrop::new("custom-banner", "custom-wordmark"));
        game.artwork[2] = None;
        assert_eq!(library_backdrop(&game), Backdrop::new("custom-banner", "custom"));
        assert!(original_backdrop(&game).is_none());
    }

    #[::core::prelude::v1::test]
    fn play_time_omits_unknown_totals_and_empty_hour_units() {
        assert_eq!(play_time(0), None);
        assert_eq!(play_time(29).as_deref(), Some("29 мин"));
        assert_eq!(play_time(60).as_deref(), Some("1 ч"));
        assert_eq!(play_time(72).as_deref(), Some("1 ч 12 мин"));
    }

    #[::core::prelude::v1::test]
    fn live_prices_do_not_replace_the_steam_license_action() {
        let action = Order::Act(A::Ui(Cmd::FreeLicense(crate::free_license::Action::Open {
            game: 0,
            app: 730,
        })));
        let prices = [("Steam", "Бесплатно".into())];
        assert_eq!(
            choice_name("steam", "Получить в Steam", action, &prices),
            "Получить в Steam"
        );
        assert_eq!(
            choice_name("steam", "Старая цена", Order::Dismiss, &prices),
            "Открыть Steam   ·   Бесплатно"
        );
    }

    #[::core::prelude::v1::test]
    fn wide_store_title_stops_at_column_edge_while_gallery_can_expand() {
        let mut previous = None;
        for w in [3440., 5120., 6400.] {
            let viewport = Layout::new(w, 1440., Tab::Store);
            let col = viewport.product_column(false);
            let title = col.product_title_width();
            let chrome = (95. + 2. * 21.) * col.scale + 1.;
            assert!((col.pad + chrome + title - (w - col.pad)).abs() < 0.01);
            assert!(viewport.w - viewport.pad > col.product_width());
            if let Some(first) = previous {
                assert_eq!(title, first);
            }
            previous = Some(title);
        }
    }

    #[::core::prelude::v1::test]
    fn store_summary_aligns_with_shelves_and_leaves_the_wide_viewer_intact() {
        for (w, h) in [
            (920., 560.),
            (1366., 768.),
            (1920., 1080.),
            (3440., 1440.),
            (5120., 1440.),
            (3840., 2160.),
        ] {
            let frame = Layout::new(w, h, Tab::Store);
            let col = frame.product_column(false);
            assert!(col.pad > frame.pad);
            assert_eq!(frame.product_column(true).pad, frame.pad);
            assert!(col.w - 2. * col.pad <= 1510. * col.scale + 0.1);
            let p = ProductLayout::new(col);
            assert!((p.gallery_x + p.gallery_w - (w - col.pad)).abs() < 0.1);
            assert!(p.text_w > 440. * col.scale);
            assert!(p.gallery_y + p.gallery_h + col.gap + p.thumb * 9. / 16. < h - 96. * col.scale);
        }
    }

    #[::core::prelude::v1::test]
    fn product_story_and_gallery_leave_the_footer_clear() {
        for (w, h) in [
            (920., 560.),
            (1280., 720.),
            (1920., 1080.),
            (2560., 1080.),
            (3840., 2160.),
        ] {
            let l = Layout::new(w, h, Tab::Store);
            let p = ProductLayout::new(l);
            let footer = h - 96. * l.scale;
            assert!(p.gallery_y + p.gallery_h + l.gap + p.thumb * 9. / 16. < footer);
            assert!(p.story_y + p.rows as f32 * p.line < footer && p.rows >= 4);
            assert!(l.pad + p.text_w + 15. * l.scale < p.gallery_x);
        }
    }

    #[::core::prelude::v1::test]
    fn focused_card_is_visible_across_screen_shapes() {
        for (w, h) in [
            (900., 540.),
            (1280., 720.),
            (1920., 1080.),
            (2560., 1440.),
            (2560., 1080.),
            (3840., 2160.),
        ] {
            for tab in Tab::ALL {
                let l = Layout::new(w, h, tab);
                let [cw, ch] = l.card;
                let page = l.cols * l.lines;
                assert!((l.pad * 2. + l.cols as f32 * (cw + l.gap) - l.gap - w).abs() < 0.1);
                if matches!(tab, Tab::Home | Tab::Store | Tab::Library) {
                    assert!((ch / cw - 1.5).abs() < 0.001);
                }
                if tab == Tab::Home {
                    let mark_top = h * 0.79 - 273. * l.scale;
                    assert!(l.home_bottom() + 16. * l.scale < mark_top);
                    assert!(l.pad + cw * 2. + l.gap + l.home_growth() < w);
                    continue;
                }
                assert!(l.lines >= 2);
                assert!(l.grid_top(0.) + ch + 82. * l.scale < h);
                let bottom = l.grid_top(1.) + (l.lines - 1) as f32 * l.pitch() + ch;
                assert!(l.pitch() >= ch + l.gap - 0.1);
                assert!((bottom + 84. * l.scale - h).abs() < 0.1);
                for total in [1, page - 1, page, page + 1, 103] {
                    for current in 0..total {
                        let first =
                            crate::couch::first_row(current, total, l.cols, l.lines) * l.cols;
                        assert!((first..first + page).contains(&current));
                    }
                }
            }
        }
    }
}
