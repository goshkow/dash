use super::*;
use crate::messenger::Editor;
use crate::social_actions::{Action, FriendRoute, View};
use dash_cm::FriendAction;
use std::collections::{BTreeMap, HashMap};

mod history;
mod sessions;
pub(super) use sessions::session_mark;

const FRIEND_QUERY_LIMIT: usize = 96;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Presence {
    #[default]
    All,
    Online,
    Playing,
    Offline,
}

pub(crate) struct FriendSearch {
    editor: Editor,
    presence: Presence,
    profile: u64,
    steam: (Option<u64>, u64),
    epic: (String, u64),
}

#[derive(Default)]
struct FriendGroups {
    starred: Vec<usize>,
    sessions: BTreeMap<usize, Vec<usize>>,
    other_games: Vec<usize>,
    remaining: [Vec<usize>; 3],
    total: usize,
    online: usize,
    playing: usize,
    offline: usize,
}

struct FriendHint(&'static str);

#[derive(Clone, Copy)]
enum FriendToggle {
    ListStar,
    ProfileStar,
    Notifications,
}

impl Render for FriendHint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(13.))
            .py(px(9.))
            .rounded(px(9.))
            .bg(rgb(HOVER))
            .shadow_md()
            .child(font(self.0, 14., MED, WHITE))
    }
}

fn count_label(count: usize) -> String {
    if count > 99 {
        "99+".into()
    } else {
        count.to_string()
    }
}

fn counter(title: &str, count: usize) -> String {
    if count == 0 {
        title.to_owned()
    } else {
        format!("{title} · {}", count_label(count))
    }
}

// Keep the icon's original flex slot so incoming messages never move a tab.
pub(crate) fn nav_unread(count: usize, size: f32) -> Div {
    let width = if count > 9 { 1.5 * size } else { size };
    div().relative().flex_none().size(px(size)).child(
        rect((size - width) * 0.5, 0., width, size)
            .rounded_full()
            .bg(rgb(WHITE))
            .flex()
            .items_center()
            .justify_center()
            .child(font(count_label(count), size * 0.62, BOLD, BG)),
    )
}

fn chat_count(count: usize, scale: f32) -> Div {
    row()
        .gap(px(3. * scale))
        .child(icon("chat", 15. * scale, BG))
        .child(font(count_label(count), 12. * scale, BOLD, BG))
}

pub(super) fn unread_pill(right: f32, mid: f32, scale: f32, count: usize) -> Div {
    rect(
        right - 48. * scale,
        mid - 11. * scale,
        48. * scale,
        22. * scale,
    )
    .rounded_full()
    .bg(rgb(WHITE))
    .flex()
    .items_center()
    .justify_center()
    .child(chat_count(count, scale))
}

fn social(action: Action) -> A {
    A::Ui(Cmd::Social(action))
}

fn requests_view(outgoing: bool, page: usize) -> A {
    A::Show(D::Social(View::Requests { outgoing, page }))
}

impl Launcher {
    // Both services share this field. Never display or copy a previous owner's text.
    pub(crate) fn reconcile_friend_search(&mut self) {
        self.reconcile_friend_return();
        let Some(search) = &self.friend_search else {
            return;
        };
        if self.page != P::Friends || !search.current(self) {
            self.friend_search = None;
            self.editing = false;
        } else if self.popup != D::None {
            self.blur_friend_search();
        }
    }

    fn friend_search_mut(&mut self) -> Option<&mut FriendSearch> {
        self.reconcile_friend_search();
        if self.page != P::Friends || self.popup != D::None {
            return None;
        }
        Some(self.friend_search.get_or_insert_with(|| FriendSearch {
            editor: Editor::default(),
            presence: Presence::All,
            profile: self.rt.profile_key,
            steam: (self.rt.steam.id, self.rt.steam.generation),
            epic: (self.rt.egs.id.clone(), self.rt.egs.generation),
        }))
    }

    pub(crate) fn focus_friend_search(&mut self, click: Option<&MouseDownEvent>) {
        let Some(search) = self.friend_search_mut() else {
            return;
        };
        if let Some(e) = click.filter(|e| e.click_count == 1) {
            search.editor.place(e.position.x, e.modifiers.shift);
        } else {
            search.editor.select_all();
        }
        self.editing = true;
    }

    pub(crate) fn blur_friend_search(&mut self) {
        self.editing = false;
        if self.friend_query().is_empty() && self.friend_presence() == Presence::All {
            self.friend_search = None;
        }
    }

    pub(crate) fn clear_friend_query(&mut self) {
        if let Some(search) = self.friend_search_mut() {
            search.editor = Editor::default();
            self.editing = true;
        }
    }

    fn friend_presence(&self) -> Presence {
        self.friend_search
            .as_ref()
            .map_or(Presence::All, |s| s.presence)
    }

    fn set_friend_presence(&mut self, presence: Presence) {
        if let Some(search) = self.friend_search_mut() {
            search.presence = presence;
            self.blur_friend_search();
            self.scroll = 0.;
            self.target = 0.;
        }
    }

    pub(crate) fn edit_friend_search(&mut self, key: &Keystroke, cx: &mut Cx) {
        if key.key == "enter" {
            self.blur_friend_search();
        } else if let Some(search) = &mut self.friend_search {
            search.editor.edit(key, FRIEND_QUERY_LIMIT, cx);
            self.scroll = 0.;
            self.target = 0.;
        }
        cx.notify();
    }

    #[cfg(any(test, feature = "previews"))]
    pub(crate) fn preview_friend_search(&mut self, query: &str) {
        self.focus_friend_search(None);
        if let Some(search) = &mut self.friend_search {
            search.editor.replace(query, FRIEND_QUERY_LIMIT);
        }
    }

    #[cfg(any(test, feature = "previews"))]
    pub(crate) fn preview_friends_playing(&mut self) {
        self.set_friend_presence(Presence::Playing);
    }

    fn friend_query(&self) -> &str {
        self.friend_search
            .as_ref()
            .map_or("", |s| s.editor.text.as_str())
    }

    fn friend_search_field(&self, x: f32, y: f32, w: f32, cx: &mut Cx) -> Div {
        let filled = !self.friend_query().is_empty();
        let focused = self.editing && self.popup == D::None;
        let shortcut = !filled && !focused && w >= 210.;
        let end = if shortcut {
            62.
        } else if filled {
            39.
        } else {
            12.
        };
        let hint = if w >= 315. {
            "Имя, псевдоним или игра"
        } else if w >= 240. {
            "Имя или игра"
        } else if w >= 172. {
            "Поиск друзей"
        } else {
            "Поиск"
        };
        let field = rect(0., 0., w, 40.)
            .id("friend-search")
            .rounded(px(11.))
            .bg(rgba(0x212121ed))
            .border_1()
            .border_color(if focused {
                rgb(ACCENT)
            } else {
                rgba(0xffffff21)
            })
            .cursor_text()
            .hover(|s| s.bg(rgb(0x323232)))
            .child(glyph(13., 19., "search", 18., SOFT))
            .child(if let Some(search) = &self.friend_search {
                rect(40., 4., w - 40. - end, 30.).child(search.editor.field(hint, focused, 14.))
            } else {
                label(40., 19., w - 40. - end, hint, 14., REG, SOFT)
            })
            .when(shortcut, |e| {
                e.child(label(w - 55., 19., 48., "Ctrl K", 12., MED, MUTED))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, e: &MouseDownEvent, _, cx| {
                    app.focus_friend_search(Some(e));
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .when(focused, |e| {
                e.on_mouse_down_out(cx.listener(|app, _, _, cx| {
                    app.blur_friend_search();
                    cx.notify();
                }))
            });
        rect(x, y, w, 40.).child(field).when(filled, |d| {
            d.child(
                click(
                    "clear-friend-search",
                    rect(w - 37., 4., 32., 32.)
                        .occlude()
                        .rounded_full()
                        .child(glyph(8., 16., "x", 16., SOFT)),
                    A::Clear,
                    cx,
                )
                .hover(|s| s.bg(rgb(HOVER))),
            )
        })
    }

    pub(crate) fn friend_label(&self, index: usize) -> String {
        let friend = &self.rt.contacts[index];
        if friend.store == Store::Steam {
            if let Some(alias) = self
                .steam_alias(friend.id)
                .filter(|s| !s.is_empty() && *s != friend.name)
            {
                return format!("{alias}  ·  {}", friend.name);
            }
        }
        if friend.store == Store::Epic {
            if let Some(alias) = self.epic_alias(friend.id).filter(|s| !s.is_empty()) {
                return format!("{alias}  ·  {}", friend.name);
            }
        }
        friend.name.clone()
    }

    // Both the game overlay and the Friends tab search the same visible text.
    // Callers normalize the query once, before traversing the roster.
    pub(crate) fn contact_matches(&self, index: usize, query: &str) -> bool {
        let Some(person) = self.rt.contacts.get(index) else {
            return false;
        };
        if query.is_empty() {
            return true;
        }
        let service = person.store.label().to_lowercase();
        let words = query
            .split_whitespace()
            .filter(|&word| !service.contains(word));
        self.contact_matches_words(index, words, || self.contact_game(index))
    }

    fn contact_matches_words<'a>(
        &self,
        index: usize,
        mut words: impl Iterator<Item = &'a str>,
        game: impl FnOnce() -> Option<usize>,
    ) -> bool {
        let person = &self.rt.contacts[index];
        let name = self.friend_label(index).to_lowercase();
        let mut missing = words.by_ref().filter(|&word| !name.contains(word));
        let Some(first) = missing.next() else {
            return true;
        };
        // Cached presence can outlive a session. Never reveal a private game.
        if !person.playing() || self.blocked(person.app, &person.game) {
            return false;
        }
        let title = game()
            .map_or(person.game.as_str(), |i| self.games[i].title.as_str())
            .to_lowercase();
        title.contains(first) && missing.all(|word| title.contains(word))
    }

    pub(super) fn friend_profile_action(&self, i: usize) -> A {
        social(self.friend_action(i, FriendRoute::Profile))
    }

    pub(super) fn friend_unread(&self, i: usize) -> usize {
        let (store, id) = self.peer(i);
        self.rt.messenger.unread(store, id)
    }

    fn friend_link(
        &self,
        id: String,
        body: Div,
        title: String,
        action: A,
        cx: &mut Cx,
    ) -> Button {
        body.id(id)
            .role(Role::Button)
            .aria_label(title)
            .when(self.popup == D::None, |el| el.tab_index(0))
            .focus_visible(|el| el.border_2().border_color(rgb(WHITE)))
            .cursor_pointer()
            .active(|el| el.opacity(0.94))
            .on_click(cx.listener(move |app, event: &ClickEvent, window, cx| {
                cx.stop_propagation();
                if app.popup == D::None && event.click_count() == 1 {
                    // This tab stop is removed on navigation. Keep Escape on the new page.
                    window.focus(&app.focus, cx);
                    app.act(action, cx);
                }
            }))
    }

    pub(super) fn friend_profile_button(&self, i: usize, body: Div, cx: &mut Cx) -> Button {
        let caption = format!("{} · {}", self.friend_label(i), self.rt.contacts[i].store.label());
        self.friend_link(
            format!("buddy{i}"),
            body,
            format!("Открыть профиль · {caption}"),
            self.friend_profile_action(i),
            cx,
        )
    }

    pub(super) fn friend_quick_controls(&self, i: usize, x: f32, y: f32, cx: &mut Cx) -> Div {
        let star = self.friend_toggle(i, 92., 0., FriendToggle::ListStar, cx);
        let offset = if star.is_some() { 0. } else { 40. };
        let (store, peer) = self.peer(i);
        let mut tools = rect(x, y, 128., 36.);
        for (route, left, width, hint) in [
            (FriendRoute::Chat, 0., 48., "Открыть чат"),
            (FriendRoute::Menu, 52., 36., "Действия с другом"),
        ] {
            let chat = matches!(route, FriendRoute::Chat);
            let unread = if chat {
                self.rt.messenger.unread(store, peer)
            } else {
                0
            };
            let mut description = format!("{hint} · {}", self.friend_label(i));
            let mut item = rect(offset + left, 0., width, 36.)
                .rounded(px(9.))
                .flex()
                .items_center()
                .justify_center();
            item = if unread > 0 {
                description.push_str(&format!(" · Непрочитанных сообщений: {unread}"));
                item.bg(rgb(WHITE))
                    .debug_selector(move || format!("friend-chat-{i}").into())
                    .child(
                        chat_count(unread, 1.)
                            .debug_selector(move || format!("friend-count-{i}").into()),
                    )
            } else if chat {
                item.bg(rgba(0xffffff12))
                    .child(font("Чат", 14., MED, WHITE))
            } else {
                item.child(icon("more", 19., SOFT))
            };
            let action = social(self.friend_action(i, route));
            tools = tools.child(
                item.id(format!("friend-action-{}-{peer}-{chat}", store.icon()))
                    .role(Role::Button)
                    .aria_label(description)
                    .when(self.popup == D::None, |el| el.tab_index(0))
                    .focus_visible(|el| el.border_2().border_color(rgb(WHITE)))
                    .cursor_pointer()
                    .active(|el| el.opacity(0.72))
                    .hover(move |el| el.bg(rgb(if unread > 0 { 0xdddddd } else { 0x424242 })))
                    .on_click(cx.listener(move |app, event: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        if event.click_count() == 1 && app.popup == D::None {
                            // Opening the menu removes this tab stop. Restore the launcher's
                            // key handler before it disappears so Escape closes the menu.
                            window.focus(&app.focus, cx);
                            app.act(action, cx);
                        }
                    }))
                    .tooltip(move |_, cx| cx.new(|_| FriendHint(hint)).into()),
            );
        }
        tools.children(star)
    }

    pub(crate) fn notification_icon(&self, i: usize) -> (&'static str, &'static str) {
        if self.friend_muted(i) {
            ("bell-off", "Включить уведомления о сообщениях")
        } else {
            ("bell", "Отключить уведомления о сообщениях")
        }
    }

    pub(super) fn friend_profile_controls(
        &self,
        i: usize,
        star_x: f32,
        y: f32,
        cx: &mut Cx,
    ) -> impl Iterator<Item = Button> {
        self.friend_toggle(i, star_x - 42., y, FriendToggle::Notifications, cx)
            .into_iter()
            .chain(self.friend_toggle(i, star_x, y, FriendToggle::ProfileStar, cx))
    }

    fn friend_toggle(
        &self,
        i: usize,
        x: f32,
        y: f32,
        toggle: FriendToggle,
        cx: &mut Cx,
    ) -> Option<Button> {
        let peer = self.peer(i);
        let profile = !matches!(toggle, FriendToggle::ListStar);
        let (key, action, symbol, ink, hint) = match toggle {
            FriendToggle::Notifications => {
                let action = self.friend_mute_action(i)?;
                let (symbol, hint) = self.notification_icon(i);
                ("notify", action, symbol, SOFT, hint)
            }
            FriendToggle::ListStar | FriendToggle::ProfileStar => {
                let action = self.friend_star_action(i)?;
                if self.friend_starred(i) {
                    (
                        "star",
                        action,
                        "star_on",
                        0xffd184,
                        "Убрать из избранного DASH",
                    )
                } else {
                    ("star", action, "star", SOFT, "Добавить в избранное DASH")
                }
            }
        };
        let popup = if profile { D::Friend(i) } else { D::None };
        Some(
            rect(x, y, 36., 36.)
                .rounded(px(10.))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(symbol, 20., ink))
                .id(format!(
                    "friend-{key}-{profile}-{i}-{}-{}-{}-{}-{}",
                    peer.0.icon(),
                    peer.1,
                    self.rt.session,
                    self.request_generation(peer.0),
                    self.friend_stars_version(),
                ))
                .role(Role::Button)
                .aria_label(format!("{hint} · {}", self.friend_label(i)))
                .when(self.popup == popup, |el| el.tab_index(0))
                .focus_visible(|el| el.border_2().border_color(rgb(WHITE)))
                .cursor_pointer()
                .hover(|el| el.bg(rgb(0x424242)))
                .active(|el| el.opacity(0.72))
                .on_click(cx.listener(move |app, event: &ClickEvent, window, cx| {
                    // The first click can move another friend under the pointer.
                    cx.stop_propagation();
                    if event.click_count() == 1
                        && app.popup == popup
                        && i < app.rt.contacts.len()
                        && app.peer(i) == peer
                    {
                        window.focus(&app.focus, cx);
                        app.act(social(action), cx);
                    }
                }))
                .tooltip(move |_, cx| cx.new(|_| FriendHint(hint)).into()),
        )
    }

    fn friend_groups(&self) -> FriendGroups {
        let query = self.friend_query().trim().to_lowercase();
        let presence = self.friend_presence();
        let mut by_service = HashMap::new();
        let mut groups = FriendGroups::default();
        for (id, person) in self.rt.contacts.iter().enumerate() {
            if self.friends_filter.is_some_and(|s| s != person.store) {
                continue;
            }
            // Only index a current, visible game. Cached presence can outlive a session.
            let playing = person.playing() && !self.blocked(person.app, &person.game);
            let game =
                std::cell::LazyCell::new(|| if playing { self.contact_game(id) } else { None });
            if !query.is_empty() {
                // Terms already matched by the service need no name lookup.
                let words = by_service.entry(person.store).or_insert_with(|| {
                    let service = person.store.label().to_lowercase();
                    query
                        .split_whitespace()
                        .filter(|&word| !service.contains(word))
                        .collect::<Vec<_>>()
                });
                if !words.is_empty()
                    && !self.contact_matches_words(id, words.iter().copied(), || *game)
                {
                    continue;
                }
            }
            let online = person.availability.online();
            let offline = person.availability == Availability::Offline;
            // Keep each tab's count independent of the selected tab.
            groups.total += 1;
            groups.online += usize::from(online);
            groups.playing += usize::from(playing);
            groups.offline += usize::from(offline);
            let include = match presence {
                Presence::All => true,
                Presence::Online => online,
                Presence::Playing => playing,
                Presence::Offline => offline,
            };
            if !include {
                continue;
            }
            // Count presence normally, then show each matching contact just once.
            if self.friend_starred(id) {
                groups.starred.push(id);
                continue;
            }
            if playing {
                if let Some(game) = *game {
                    groups.sessions.entry(game).or_default().push(id);
                } else {
                    groups.other_games.push(id);
                }
                continue;
            }
            let group = if online {
                0
            } else if offline {
                1
            } else {
                2
            };
            groups.remaining[group].push(id);
        }
        groups
    }

    fn presence_tabs(
        &self,
        mut d: Div,
        groups: &FriendGroups,
        w: f32,
        y: f32,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let current = self.friend_presence();
        let counts = w >= 384.;
        let mut x = 0.;
        for (i, (filter, title, count, base)) in [
            (Presence::All, "Все", groups.total, 46.),
            (Presence::Online, "В сети", groups.online, 66.),
            (Presence::Playing, "В игре", groups.playing, 66.),
            (Presence::Offline, "Не в сети", groups.offline, 86.),
        ]
        .into_iter()
        .enumerate()
        {
            let width = base + if counts { 30. } else { 0. };
            let active = current == filter;
            let tab = rect(x, y, width, 44.)
                .id(("friend-presence", i))
                .role(Role::Button)
                .aria_label(format!("{title} · {count}"))
                .cursor_pointer()
                .rounded_t(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(7.))
                .child(font(title, 14., MED, if active { WHITE } else { SOFT }))
                .when(counts, |e| {
                    e.child(font(
                        count_label(count),
                        13.,
                        MED,
                        if active { WHITE } else { MUTED },
                    ))
                })
                .when(active, |e| {
                    e.child(rect(7., 42., width - 14., 2.).rounded_full().bg(rgb(WHITE)))
                })
                .hover(|e| e.bg(rgba(0xffffff0b)))
                .active(|e| e.opacity(0.75))
                .on_click(cx.listener(move |app, _, _, cx| {
                    cx.stop_propagation();
                    app.set_friend_presence(filter);
                    cx.notify();
                }));
            d = d.child(tab);
            x += width;
        }
        (d, y + 44.)
    }

    fn friend_rows(
        &self,
        mut d: Div,
        mut y: f32,
        ids: Vec<usize>,
        w: f32,
        h: f32,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let cols = sessions::columns(w);
        let pitch = (w + sessions::GAP) / cols as f32;
        for row in ids.chunks(cols) {
            if y + 78. >= self.scroll && y < self.scroll + h + 32. {
                for (col, &j) in row.iter().enumerate() {
                    d = d.child(self.person(j, col as f32 * pitch, y, pitch - sessions::GAP, cx));
                }
            }
            y += 90.;
        }
        (d, y)
    }

    pub(super) fn friends(&self, mut d: Div, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let groups = self.friend_groups();
        let wide = w >= 1000.;
        let compact = w < 660.;
        let icons_only = w < 512.;
        let unread = self.rt.messenger.total_unread();
        let requests = self.request_count(false);
        let source = self.friends_filter.unwrap_or_else(|| {
            if !self.social_connected(Store::Steam) && self.social_connected(Store::Epic) {
                Store::Epic
            } else {
                Store::Steam
            }
        });
        let connected = self.social_connected(source) || source == Store::Epic && self.rt.epic_live;
        let refresh = if connected {
            "Обновить"
        } else {
            "Аккаунты"
        };
        // The page already owns the title. Keep its baseline clear, even with
        // both counters at 99+ and a narrow content column.
        let add_w = if w < 438. {
            40.
        } else if compact {
            112.
        } else {
            160.
        };
        let mut right = w - add_w;
        d = d.child(
            click(
                "add-friend",
                rect(right, 40., add_w, 40.)
                    .rounded(px(11.))
                    .bg(rgb(WHITE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(7.))
                    .child(icon("plus", 17., BG))
                    .when(add_w > 40., |b| {
                        let caption = if compact { "Добавить" } else { "Добавить друга" };
                        b.child(font(caption, 14., MED, BG))
                    }),
                social(Action::Add(source)),
                cx,
            )
            .role(Role::Button)
            .aria_label("Добавить друга")
            .hover(|e| e.bg(rgb(0xe2e2e2)))
            .tooltip(|_, cx| cx.new(|_| FriendHint("Добавить друга")).into()),
        );
        if !self.demo {
            right -= 46.;
            d = d.child(
                click(
                    "open-friends",
                    rect(right, 41., 38., 38.)
                        .rounded(px(10.))
                        .child(glyph(
                            10.,
                            19.,
                            if connected { "refresh" } else { "gear" },
                            18.,
                            SOFT,
                        )),
                    A::Ui(if connected {
                        Cmd::RefreshFriends
                    } else {
                        Cmd::SettingsTab(0)
                    }),
                    cx,
                )
                .role(Role::Button)
                .aria_label(refresh)
                .hover(|e| e.bg(rgb(HOVER)))
                .tooltip(move |_, cx| cx.new(|_| FriendHint(refresh)).into()),
            );
        }
        for (id, text, symbol, count, base, action) in [
            (
                "requests", "Заявки", "people", requests, 68., requests_view(false, 0),
            ),
            (
                "inbox", "Сообщения", "chat", unread, 100., A::Ui(Cmd::Message(Store::Steam, 0)),
            ),
        ] {
            let slot = if icons_only {
                36.
            } else if compact {
                base
            } else {
                base + 24.
            };
            let width = slot + if count > 0 { 30. } else { 0. };
            right -= width + 2.;
            d = d.child(
                click(
                    id,
                    rect(right, 41., width, 38.)
                        .rounded(px(10.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(7.))
                        .when(!compact || icons_only, |b| b.child(icon(symbol, 17., SOFT)))
                        .when(!icons_only, |b| b.child(font(text, 14., MED, WHITE)))
                        .when(count > 0, |b| b.child(nav_unread(count, 20.))),
                    action,
                    cx,
                )
                .role(Role::Button)
                .aria_label(counter(text, count))
                .hover(|e| e.bg(rgb(HOVER)))
                .tooltip(move |_, cx| cx.new(|_| FriendHint(text)).into()),
            );
        }
        if !self.demo {
            let mut x = if wide { 156. } else { 0. };
            let mid = if wide { 60. } else { 90. };
            let available = if wide { right - x - 8. } else { w };
            for store in [Store::Steam, Store::Epic] {
                if self.friends_filter.is_some_and(|s| s != store) {
                    continue;
                }
                let status = self.rt.social_status(store);
                let live = if store == Store::Steam {
                    self.rt.live
                } else {
                    self.rt.epic_live || self.rt.egs.friends
                };
                if store == Store::Epic
                    && !live
                    && !self.rt.epic_busy
                    && self.epic_fallback_allowed(self.rt.egs.generation)
                {
                    d = d.child(
                        click(
                            "friends-epic-login",
                            rect(x, mid - 12., 120., 24.)
                                .rounded(px(6.))
                                .child(glyph(4., 12., "epic", 15., SOFT))
                                .child(label(25., 12., 90., "Войти в Epic", 13., MED, SOFT)),
                            A::Ui(Cmd::AddAccount(Store::Epic)),
                            cx,
                        )
                        .role(Role::Button)
                        .aria_label("Войти в Epic Games")
                        .hover(|e| e.bg(rgb(HOVER))),
                    );
                    continue;
                }
                let width = if !live {
                    ((available - 10.) / 2.).min(180.)
                } else if store == Store::Epic {
                    108.
                } else {
                    74.
                };
                d = d.child(
                    rect(x, mid - 11., width, 22.)
                        .id(format!("friends-status-{}", store.icon()))
                        .child(glyph(0., 11., store.icon(), 15., MUTED))
                        .child(label(
                            21.,
                            11.,
                            width - if live { 31. } else { 21. },
                            if live { store.label() } else { status },
                            13.,
                            REG,
                            MUTED,
                        ))
                        .when(live, |e| {
                            e.child(rect(width - 7., 8., 6., 6.).rounded_full().bg(rgb(GREEN)))
                        })
                        .tooltip(move |_, cx| cx.new(|_| FriendHint(status)).into()),
                );
                x += width + 10.;
            }
        }
        let short = w < 480.;
        let source_w = if short { 188. } else { 242. };
        let end = w - source_w - 12.;
        let search_w = if wide { (end - 404.).min(440.) } else { end };
        let y = if wide { 98. } else { 106. };
        d = d.child(self.friend_search_field(end - search_w, y, search_w, cx));
        let mut sources = rect(w - source_w, y, source_w, 40.)
            .rounded(px(11.))
            .bg(rgb(PANEL));
        let mut left = 3.;
        for (i, (filter, label, width)) in [
            (None, "Все", 51.),
            (Some(Store::Steam), "Steam", if short { 72. } else { 80. }),
            (
                Some(Store::Epic),
                if short { "Epic" } else { "Epic Games" },
                if short { 59. } else { 105. },
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let active = self.friends_filter == filter;
            sources = sources.child(
                click(
                    format!("source{i}"),
                    rect(left, 3., width, 34.)
                        .rounded(px(9.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(active, |e| e.bg(rgb(0x393939)))
                        .child(font(label, 14., MED, if active { WHITE } else { MUTED })),
                    A::FilterFriends(filter),
                    cx,
                )
                .role(Role::Button)
                .aria_label(label)
                .hover(move |e| e.bg(rgb(if active { 0x414141 } else { HOVER }))),
            );
            left += width;
        }
        let tabs_y = if wide { 104. } else { 150. };
        d = d
            .child(sources)
            .child(rect(0., tabs_y + 43., w, 1.).bg(rgb(EDGE)));
        let (mut d, mut bottom) = self.presence_tabs(d, &groups, w, tabs_y, cx);
        let FriendGroups {
            mut starred,
            mut sessions,
            remaining,
            mut other_games,
            ..
        } = groups;
        if w < 340. {
            // Below the minimum roster width, retain actions and the game in the status.
            other_games.extend(std::mem::take(&mut sessions).into_values().flatten());
        }
        let has_stars = !starred.is_empty();
        if has_stars {
            starred.sort_by_cached_key(|&id| self.friend_label(id).to_lowercase());
            d = d.child(label(
                0.,
                bottom + 32.,
                w,
                format!("Избранные друзья  ·  {}", starred.len()),
                22.,
                BOLD,
                WHITE,
            ));
            (d, bottom) = self.friend_rows(d, bottom + 64., starred, w, h, cx);
        }
        let count = sessions.values().map(Vec::len).sum::<usize>() + other_games.len();
        let start = if count > 0 {
            d = d.child(label(
                0.,
                bottom + 32.,
                w,
                if groups.playing > count {
                    format!("Другие друзья в игре  ·  {count}")
                } else {
                    format!("Сейчас играют  ·  {count}")
                },
                22.,
                BOLD,
                WHITE,
            ));
            bottom + 64.
        } else {
            bottom + 4.
        };
        if !has_stars && count == 0 && remaining.iter().all(Vec::is_empty) {
            let searching =
                !self.friend_query().trim().is_empty() || self.friend_presence() != Presence::All;
            d = d.child(
                panel(0., start + 8., w, 106., 14.)
                    .child(glyph(
                        24.,
                        53.,
                        if searching { "search" } else { "people" },
                        28.,
                        MUTED,
                    ))
                    .child(label(
                        70.,
                        38.,
                        w - 90.,
                        if searching {
                            "Друзья не найдены"
                        } else {
                            "Пока нет доступных контактов"
                        },
                        18.,
                        MED,
                        WHITE,
                    ))
                    .child(label(
                        70.,
                        69.,
                        w - 90.,
                        if searching {
                            "Измените запрос, статус или сервис."
                        } else {
                            "Проверьте подключения и настройки приватности профиля."
                        },
                        15.,
                        REG,
                        MUTED,
                    )),
            );
            return (d, start + 146.);
        }
        let (d, y) = self.game_sessions(d, start, &sessions, w, h, cx);
        let (mut d, mut y) = self.friend_rows(d, y, other_games, w, h, cx);
        for (mut ids, heading) in
            remaining
                .into_iter()
                .zip(["В сети", "Не в сети", "Без доступного статуса"])
        {
            if ids.is_empty() {
                continue;
            }
            ids.sort_by_cached_key(|&id| self.friend_label(id).to_lowercase());
            y += 28.;
            d = d.child(label(
                0.,
                y,
                w,
                format!("{heading}  ·  {}", ids.len()),
                21.,
                BOLD,
                WHITE,
            ));
            y += 34.;
            (d, y) = self.friend_rows(d, y, ids, w, h, cx);
        }
        (d, y + 32.)
    }

    pub(super) fn epic_friend_fields(&self, i: usize, inner: f32, cx: &mut Cx) -> (Div, f32) {
        let friend = &self.rt.contacts[i];
        let id = friend.id;
        let profile = self.epic_friend_profile(id);
        let steam = self.epic_friend_steam(id);
        let consoles = profile.map(|p| p.consoles.as_slice()).unwrap_or_default();
        let generation = self.request_generation(Store::Epic);
        let split = inner < 430.;
        let id_height = if split && profile.is_some() { 84. } else { 68. };
        let mut body = div().relative().flex_none().w(px(inner));
        let mut identity = rect(0., 0., inner, id_height)
            .bg(rgb(0x191919))
            .rounded(px(12.))
            .child(label(15., 20., inner - 30., "Epic ID", 13., MED, MUTED));
        if let Some(profile) = profile {
            let account = &profile.peer.account;
            let (first, last) = account.split_at(if split { 16 } else { account.len() });
            for (row, part) in [first, last]
                .into_iter()
                .filter(|s| !s.is_empty())
                .enumerate()
            {
                identity = identity.child(
                    label(
                        15.,
                        45. + row as f32 * 18.,
                        inner - 150.,
                        part.to_owned(),
                        15.,
                        REG,
                        WHITE,
                    )
                    .font_family("Consolas"),
                );
            }
            let copied = self.epic_id_copied(id);
            identity = identity.child(btn(
                "friend-epic-id",
                inner - 131.,
                (id_height - 36.) / 2.,
                119.,
                36.,
                if copied {
                    "Скопировано"
                } else {
                    "Копировать"
                },
                "",
                social(Action::CopyEpicId(id, generation)),
                cx,
            ));
        } else {
            identity = identity.child(label(
                15.,
                45.,
                inner - 30.,
                "Идентификатор недоступен",
                15.,
                REG,
                SOFT,
            ));
        }
        body = body.child(identity);
        let mut y = id_height;
        if let Some(alias) = self.epic_alias(id).filter(|_| profile.is_some()) {
            body = body.child(
                rect(0., y + 8., inner, 63.)
                    .rounded(px(11.))
                    .bg(rgb(0x191919))
                    .child(label(
                        15.,
                        19.,
                        inner - 144.,
                        "Личный псевдоним",
                        13.,
                        REG,
                        SOFT,
                    ))
                    .child(label(
                        15.,
                        43.,
                        inner - 144.,
                        if alias.is_empty() {
                            "Не задан".to_owned()
                        } else {
                            alias.to_owned()
                        },
                        16.,
                        MED,
                        WHITE,
                    ))
                    .child(btn(
                        "friend-alias",
                        inner - 120.,
                        13.,
                        108.,
                        37.,
                        if alias.is_empty() {
                            "Добавить"
                        } else {
                            "Изменить"
                        },
                        "",
                        social(Action::Alias(id, generation)),
                        cx,
                    )),
            );
            y += 71.;
        }
        body = body.child(label(
            0.,
            y + 31.,
            inner,
            "Связанные профили",
            17.,
            BOLD,
            WHITE,
        ));
        y += 55.;
        if let Some(steam) = steam {
            let alias = profile.and_then(|p| p.steam_name.as_deref());
            let mut link = rect(0., y, inner, 52.)
                .rounded(px(11.))
                .bg(rgb(0x353535))
                .child(glyph(14., 26., "steam", 22., WHITE))
                .child(label(46., 26., 76., "Steam", 15., MED, WHITE))
                .child(glyph(inner - 31., 26., "right", 17., SOFT));
            link = link.child(label(
                125.,
                26.,
                inner - 168.,
                alias.unwrap_or("Открыть профиль").to_owned(),
                15.,
                REG,
                SOFT,
            ));
            body = body.child(
                click(
                    "friend-epic-steam",
                    link,
                    social(Action::EpicSteam(id, generation, steam)),
                    cx,
                )
                .hover(|el| el.bg(rgb(0x424242))),
            );
            y += 58.;
        }
        for (platform, name) in consoles {
            body = body
                .child(label(14., y + 21., 105., *platform, 15., MED, SOFT))
                .child(label(
                    125.,
                    y + 21.,
                    inner - 138.,
                    name.clone(),
                    15.,
                    REG,
                    WHITE,
                ));
            y += 42.;
        }
        if steam.is_none() && consoles.is_empty() {
            body = body.child(label(
                0.,
                y + 10.,
                inner,
                "Данные о привязках недоступны",
                15.,
                REG,
                MUTED,
            ));
            y += 24.;
        }
        if let Some(game) = self.contact_game(i).filter(|_| friend.playing()) {
            body = body.child(btn(
                "friend-epic-game",
                0.,
                y + 8.,
                inner,
                42.,
                "Страница игры",
                "game",
                A::Go(P::Game(game)),
                cx,
            ));
            y += 50.;
        }
        (body, y)
    }

    pub(super) fn epic_friend_popup(&self, i: usize, w: f32, h: f32, cx: &mut Cx) -> Div {
        let friend = &self.rt.contacts[i];
        let id = friend.id;
        let profile = self.epic_friend_profile(id);
        let width = (w - 32.).min(524.);
        let pad = if width < 470. { 16. } else { 26. };
        let inner = width - pad * 2.;
        let (body, y) = self.epic_friend_fields(i, inner, cx);
        let remove = profile.is_some() && self.social_connected(Store::Epic);
        let stack = remove && inner < 398.;
        let footer = if stack { 138. } else { 84. };
        let header = 151.;
        let height = (header + y + footer).min(h - 32.);
        let scrim = click(
            "friend-epic-scrim",
            rect(0., 0., w, h).bg(rgba(0x000000a6)).occlude(),
            A::Dismiss,
            cx,
        )
        .cursor_default();
        let (status, color) = self.contact_status(i);
        let mut card = panel((w - width) / 2., (h - height) / 2., width, height, 21.)
            .occlude()
            .bg(rgb(0x242424))
            .border_color(rgb(0x414141))
            .child(glyph(pad, 35., "epic", 23., WHITE))
            .child(label(
                pad + 32.,
                35.,
                inner - 160.,
                "Epic Games",
                16.,
                MED,
                SOFT,
            ))
            .children(self.friend_profile_controls(i, width - pad - 78., 17., cx))
            .child(round(
                "friend-epic-close",
                width - pad - 34.,
                18.,
                34.,
                "x",
                A::Dismiss,
                cx,
            ))
            .child(rect(pad, 66., 64., 64.).child(self.avatar(i, 64., false)))
            .child(label(
                pad + 82.,
                83.,
                inner - 82.,
                profile
                    .map_or(friend.name.as_str(), |p| p.display_name())
                    .to_owned(),
                23.,
                BOLD,
                WHITE,
            ))
            .child(label(pad + 82., 114., inner - 82., status, 15., REG, color))
            .child(
                rect(pad, header, inner, height - header - footer)
                    .id("friend-epic-content")
                    .overflow_y_scroll()
                    .child(body.h(px(y))),
            );
        let button = if remove && !stack {
            (inner - 12.) / 2.
        } else {
            inner
        };
        let top = height - footer + 16.;
        let (store, peer) = self.peer(i);
        card = card.child(
            click(
                "friend-message",
                rect(pad, top, button, 44.)
                    .rounded(px(11.))
                    .bg(rgb(WHITE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(font("Открыть чат", 15., BOLD, BG)),
                A::Ui(Cmd::Message(store, peer)),
                cx,
            )
            .hover(|el| el.bg(rgb(0xdddddd))),
        );
        if remove {
            card = card.child(btn(
                "friend-remove",
                pad + inner - button,
                if stack { top + 54. } else { top },
                button,
                44.,
                "Удалить из друзей",
                "",
                social(Action::Review(Store::Epic, id, FriendAction::Remove)),
                cx,
            ));
        }
        rect(0., 0., w, h).child(scrim).child(card)
    }

    pub(super) fn social_popup(&self, view: View, w: f32, h: f32, cx: &mut Cx) -> Div {
        let (title, height) = match view {
            View::Add(_) => ("Добавить друга", 386.),
            View::Requests { .. } => ("Заявки в друзья", 490.),
            View::Lobby(_) => ("Пригласить в лобби", 318.),
            View::Confirm(_) => ("Подтверждение", 346.),
            View::Alias(_) => ("Личный псевдоним", 323.),
        };
        let width = 546.;
        let scrim = click(
            "social-scrim",
            rect(0., 0., w, h).bg(rgba(0x000000a6)).occlude(),
            A::Dismiss,
            cx,
        )
        .cursor_default();
        let d = panel((w - width) / 2., (h - height) / 2., width, height, 21.)
            .occlude()
            .bg(rgb(0x242424))
            .border_color(rgb(0x414141))
            .child(label(28., 39., 420., title, 23., BOLD, WHITE))
            .child(round(
                "social-close",
                width - 60.,
                21.,
                34.,
                "x",
                A::Dismiss,
                cx,
            ));
        let content = match view {
            View::Add(store) => self.add_friend_view(d, store, cx),
            View::Requests { outgoing, page } => self.requests_popup(d, outgoing, page, cx),
            View::Lobby(id) => self.lobby_view(d, id, cx),
            View::Confirm(serial) => self.confirm_friend_view(d, serial, cx),
            View::Alias(serial) => self.alias_view(d, serial, cx),
        };
        rect(0., 0., w, h).child(scrim).child(content)
    }

    fn alias_view(&self, mut d: Div, serial: u64, cx: &mut Cx) -> Div {
        let Some((name, before)) = self.editing_alias(serial) else {
            return d
                .child(label(
                    28.,
                    146.,
                    490.,
                    "Карточка друга изменилась. Откройте её заново.",
                    16.,
                    REG,
                    SOFT,
                ))
                .child(cta(249., "Закрыть", A::Dismiss, cx));
        };
        let state = &self.social;
        let remove = state.query.text.is_empty() && !before.is_empty();
        let count = state.query.text.chars().count();
        let steam = self.is_steam_alias();
        let limit = if steam { 32 } else { 16 };
        d = d
            .child(glyph(
                28.,
                85.,
                if steam { "steam" } else { "epic" },
                19.,
                SOFT,
            ))
            .child(label(56., 85., 392., name.to_owned(), 17., MED, WHITE))
            .child(label(
                447.,
                85.,
                72.,
                format!("{count} / {limit}"),
                14.,
                REG,
                SOFT,
            ))
            .child(
                rect(28., 111., 490., 52.)
                    .id("friend-alias-field")
                    .rounded(px(11.))
                    .border_1()
                    .border_color(rgb(0x606060))
                    .bg(rgb(BG))
                    .child(rect(15., 11., 460., 30.).child(state.query.field(
                        if steam {
                            "До 32 символов"
                        } else {
                            "От 3 до 16 символов"
                        },
                        !state.busy,
                        16.,
                    )))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|app, e: &MouseDownEvent, _, cx| {
                            app.social.query.place(e.position.x, e.modifiers.shift);
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    ),
            )
            .child(label(
                28.,
                187.,
                490.,
                if steam {
                    "Псевдоним виден только вам в Steam."
                } else {
                    "Псевдоним виден только вам в Epic Games."
                },
                15.,
                REG,
                SOFT,
            ))
            .child(label(
                28.,
                211.,
                490.,
                state.error.unwrap_or(if before.is_empty() {
                    "По нему можно найти друга в списке."
                } else if remove {
                    "В списке останется имя игрока."
                } else {
                    "Чтобы убрать псевдоним, очистите поле."
                }),
                14.,
                REG,
                if state.error.is_some() {
                    0xffb3a5
                } else {
                    MUTED
                },
            ))
            .child(btn(
                "alias-back",
                28.,
                249.,
                133.,
                46.,
                "Назад",
                "",
                social(Action::BackAlias(serial)),
                cx,
            ));
        let caption = if state.busy {
            "Сохраняем…"
        } else if remove {
            "Убрать псевдоним"
        } else if steam {
            "Сохранить в Steam"
        } else {
            "Сохранить в Epic Games"
        };
        let enabled = !state.busy && (remove || state.query.text.trim() != before);
        let button = rect(173., 249., 345., 46.)
            .rounded(px(11.))
            .bg(rgb(if enabled { WHITE } else { HOVER }))
            .flex()
            .items_center()
            .justify_center()
            .child(font(caption, 16., BOLD, if enabled { BG } else { SOFT }));
        if enabled {
            d.child(
                click(
                    "alias-save",
                    button,
                    social(Action::SaveAlias(serial, remove)),
                    cx,
                )
                .hover(|s| s.bg(rgb(0xdddddd))),
            )
        } else {
            d.child(button)
        }
    }

    fn add_friend_view(&self, mut d: Div, store: Store, cx: &mut Cx) -> Div {
        for (i, service) in [Store::Steam, Store::Epic].into_iter().enumerate() {
            d = d.child(chip(
                format!("social-source-{i}"),
                28. + 250. * i as f32,
                77.,
                240.,
                service.label(),
                service == store,
                social(Action::Add(service)),
                cx,
            ));
        }
        if !self.social_connected(store) {
            return d
                .child(glyph(29., 171., store.icon(), 26., SOFT))
                .child(label(
                    70.,
                    171.,
                    440.,
                    format!("Подключите {}", store.label()),
                    19.,
                    MED,
                    WHITE,
                ))
                .child(label(
                    28.,
                    213.,
                    490.,
                    "Войдите в аккаунт, чтобы найти игрока и отправить заявку.",
                    15.,
                    REG,
                    SOFT,
                ))
                .child(cta(
                    310.,
                    "Управление аккаунтами",
                    A::Ui(Cmd::SettingsTab(0)),
                    cx,
                ));
        }
        let steam = store == Store::Steam;
        let s = &self.social;
        let placeholder = if steam {
            "Код друга, SteamID или ссылка на профиль"
        } else {
            "Отображаемое имя или ID аккаунта Epic Games"
        };
        d = d
            .child(
                rect(28., 143., 383., 50.)
                    .id("friend-query")
                    .rounded(px(11.))
                    .border_1()
                    .border_color(rgb(0x585858))
                    .bg(rgb(BG))
                    .child(rect(14., 10., 355., 30.).child(s.query.field(
                        placeholder,
                        !s.busy,
                        14.,
                    )))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|app, e: &MouseDownEvent, _, cx| {
                            app.social.query.place(e.position.x, e.modifiers.shift);
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    ),
            )
            .child(btn(
                "friend-paste",
                421.,
                143.,
                97.,
                50.,
                "Вставить",
                "",
                social(Action::Paste),
                cx,
            ));
        if let Some(error) = s.error {
            d = d.child(
                rect(28., 205., 490., 42.)
                    .text_size(px(14.))
                    .line_height(px(19.))
                    .text_color(rgb(0xffbfac))
                    .child(error),
            );
        } else {
            d = d.child(label(
                28.,
                218.,
                490.,
                "Перед отправкой вы сможете проверить имя и ID игрока.",
                14.,
                REG,
                MUTED,
            ));
        }
        if steam {
            if let Some(id) = self.rt.steam.id {
                d = d
                    .child(label(
                        28.,
                        270.,
                        294.,
                        format!("Ваш код друга  ·  {}", id as u32),
                        16.,
                        MED,
                        WHITE,
                    ))
                    .child(chip(
                        "copy-code",
                        364.,
                        251.,
                        154.,
                        if s.copied {
                            "Скопировано"
                        } else {
                            "Скопировать"
                        },
                        s.copied,
                        social(Action::CopyCode),
                        cx,
                    ));
            }
        } else {
            d = d.child(label(
                28.,
                270.,
                490.,
                "Используйте имя Epic Games, указанное в профиле друга.",
                14.,
                REG,
                SOFT,
            ));
        }
        d.child(
            cta(
                310.,
                if s.busy {
                    "Проверяем профиль…"
                } else {
                    "Найти игрока"
                },
                social(Action::Search),
                cx,
            )
            .when(s.busy || s.query.text.trim().is_empty(), |e| {
                e.opacity(0.55)
            }),
        )
    }

    fn requests_popup(&self, mut d: Div, outgoing: bool, page: usize, cx: &mut Cx) -> Div {
        for (out, text) in [(false, "Входящие"), (true, "Исходящие")] {
            d = d.child(chip(
                format!("social-requests-{out}"),
                if out { 278. } else { 28. },
                77.,
                240.,
                &counter(text, self.request_count(out)),
                out == outgoing,
                requests_view(out, 0),
                cx,
            ));
        }
        let rows = self.requests(outgoing);
        if rows.is_empty() {
            let linked = self.social_connected(Store::Steam) || self.social_connected(Store::Epic);
            return d
                .child(glyph(28., 202., "people", 30., MUTED))
                .child(label(
                    75.,
                    202.,
                    440.,
                    if !linked {
                        "Подключите аккаунт"
                    } else if outgoing {
                        "Нет исходящих заявок"
                    } else {
                        "Нет входящих заявок"
                    },
                    19.,
                    MED,
                    WHITE,
                ))
                .child(label(
                    28.,
                    247.,
                    490.,
                    "Здесь собраны заявки из Steam и Epic Games.",
                    15.,
                    REG,
                    SOFT,
                ))
                .child(cta(
                    412.,
                    if linked {
                        "Добавить друга"
                    } else {
                        "Управление аккаунтами"
                    },
                    if linked {
                        social(Action::Add(if self.social_connected(Store::Steam) {
                            Store::Steam
                        } else {
                            Store::Epic
                        }))
                    } else {
                        A::Ui(Cmd::SettingsTab(0))
                    },
                    cx,
                ));
        }
        let pages = rows.len().div_ceil(4);
        let page = page.min(pages - 1);
        for (n, peer) in rows.iter().skip(4 * page).take(4).enumerate() {
            let store = peer.store();
            let y = 131. + n as f32 * 68.;
            let generation = self.request_generation(store);
            let command = |change| social(Action::Request(store, peer.id(), generation, change));
            let mut row = rect(28., y, 490., 61.)
                .bg(rgb(0x2d2d2d))
                .rounded(px(11.))
                .child(glyph(14., 30., store.icon(), 21., SOFT))
                .child(label(
                    47.,
                    19.,
                    if outgoing { 290. } else { 213. },
                    peer.name(),
                    16.,
                    MED,
                    WHITE,
                ))
                .child(label(47., 42., 212., store.label(), 13., REG, MUTED));
            if !outgoing {
                row = row.child(chip(
                    format!("accept-{n}"),
                    266.,
                    12.,
                    98.,
                    "Принять",
                    true,
                    command(FriendAction::Accept),
                    cx,
                ));
            }
            row = row.child(chip(
                format!("reject-{n}"),
                371.,
                12.,
                108.,
                if outgoing {
                    "Отозвать"
                } else {
                    "Отклонить"
                },
                false,
                command(if outgoing {
                    FriendAction::Cancel
                } else {
                    FriendAction::Decline
                }),
                cx,
            ));
            d = d.child(row);
        }
        if page > 0 {
            d = d.child(round(
                "requests-prev",
                28.,
                424.,
                37.,
                "left",
                requests_view(outgoing, page - 1),
                cx,
            ));
        }
        if page + 1 < pages {
            d = d.child(round(
                "requests-next",
                481.,
                424.,
                37.,
                "right",
                requests_view(outgoing, page + 1),
                cx,
            ));
        }
        if pages > 1 {
            d.child(
                label(
                    78.,
                    442.,
                    390.,
                    format!("{} из {pages}", page + 1),
                    15.,
                    MED,
                    SOFT,
                )
                .text_align(TextAlign::Center),
            )
        } else {
            d.child(chip(
                "requests-close",
                366.,
                424.,
                152.,
                "Готово",
                false,
                A::Dismiss,
                cx,
            ))
        }
    }

    fn lobby_view(&self, d: Div, id: u64, cx: &mut Cx) -> Div {
        let Some(friend) = self.current_friend(Store::Steam, id) else {
            return d.child(label(
                28.,
                112.,
                490.,
                "Друг недоступен. Проверьте подключение Steam.",
                16.,
                REG,
                SOFT,
            ));
        };
        let d = d.child(glyph(28., 96., "steam", 21., SOFT)).child(label(
            62.,
            96.,
            456.,
            friend.name(),
            18.,
            MED,
            WHITE,
        ));
        if let Some(lobby) = self.invite_candidate(id) {
            d.child(label(
                28.,
                151.,
                490.,
                self.lobby_title(lobby),
                18.,
                MED,
                WHITE,
            ))
            .child(label(
                28.,
                192.,
                490.,
                "Steam пригласит друга в лобби этой игры.",
                15.,
                REG,
                SOFT,
            ))
            .child(cta(
                242.,
                "Проверить приглашение",
                social(Action::Review(
                    Store::Steam,
                    id,
                    FriendAction::Invite(lobby),
                )),
                cx,
            ))
        } else {
            d.child(label(
                28.,
                151.,
                490.,
                "Нужно активное лобби Steam.",
                17.,
                MED,
                WHITE,
            ))
            .child(label(
                28.,
                192.,
                490.,
                "Запустите игру из DASH, создайте лобби и обновите статус.",
                15.,
                REG,
                SOFT,
            ))
            .child(cta(242., "Обновить статус", social(Action::Lobby(id)), cx))
        }
    }

    fn lobby_title(&self, lobby: dash_cm::Lobby) -> String {
        self.lobby_game(lobby)
            .map(|g| g.title.to_owned())
            .unwrap_or_else(|| "Лобби недоступно".to_owned())
    }

    fn confirm_friend_view(&self, mut d: Div, serial: u64, cx: &mut Cx) -> Div {
        let Some(review) = self.social.review.as_ref() else {
            return d;
        };
        if !self.review_active(review) {
            return d
                .child(label(
                    28.,
                    134.,
                    490.,
                    "Аккаунт изменился. Откройте список друзей ещё раз.",
                    16.,
                    REG,
                    SOFT,
                ))
                .child(cta(270., "Закрыть", A::Dismiss, cx));
        }
        let peer = &review.target;
        let (title, button) = match review.action {
            FriendAction::Add => ("Отправить заявку в друзья?", "Отправить заявку"),
            FriendAction::Accept => ("Принять заявку в друзья?", "Принять заявку"),
            FriendAction::Decline => ("Отклонить заявку в друзья?", "Отклонить заявку"),
            FriendAction::Cancel => ("Отозвать отправленную заявку?", "Отозвать заявку"),
            FriendAction::Remove => ("Удалить игрока из друзей?", "Удалить из друзей"),
            FriendAction::Invite(_) => ("Пригласить друга в лобби Steam?", "Отправить приглашение"),
        };
        d = d
            .child(label(28., 93., 490., title, 18., MED, WHITE))
            .child(
                rect(28., 121., 490., 75.)
                    .rounded(px(12.))
                    .bg(rgb(BG))
                    .child(glyph(17., 37., peer.store().icon(), 24., SOFT))
                    .child(label(56., 24., 418., peer.name(), 17., MED, WHITE))
                    .child(label(56., 51., 418., peer.address(), 14., REG, SOFT)),
            );
        if let FriendAction::Invite(lobby) = review.action {
            if !self.social.busy
                && (self.lobby_game(lobby).is_none()
                    || self.current_friend(Store::Steam, peer.id()).is_none())
            {
                return d
                    .child(label(
                        28.,
                        231.,
                        490.,
                        "Лобби или статус друга изменились. Проверьте приглашение.",
                        15.,
                        REG,
                        SOFT,
                    ))
                    .child(cta(270., "Закрыть", A::Dismiss, cx));
            }
            d = d
                .child(label(
                    28.,
                    217.,
                    490.,
                    self.lobby_title(lobby),
                    15.,
                    MED,
                    WHITE,
                ))
                .child(label(
                    28.,
                    241.,
                    490.,
                    format!(
                        "Лобби {}   ·   Отправитель {}",
                        lobby.id(),
                        self.rt.steam.id.unwrap_or_default()
                    ),
                    13.,
                    REG,
                    SOFT,
                ));
        } else {
            let account = if peer.store() == Store::Steam {
                self.rt.steam.name.as_str()
            } else {
                self.rt
                    .egs
                    .library
                    .as_ref()
                    .map(|l| l.name.as_str())
                    .unwrap_or_default()
            };
            d = d.child(label(
                28.,
                231.,
                490.,
                format!("Ваш аккаунт  ·  {}  {account}", peer.store().label()),
                15.,
                REG,
                SOFT,
            ));
        }
        d.child(
            cta(
                270.,
                if self.social.busy {
                    if matches!(review.action, FriendAction::Invite(_)) {
                        "Отправляем запрос…"
                    } else {
                        "Ждём подтверждения…"
                    }
                } else {
                    button
                },
                social(Action::Submit(serial)),
                cx,
            )
            .when(self.social.busy, |e| e.opacity(0.6)),
        )
    }
}

fn cta(y: f32, text: &str, action: A, cx: &mut Cx) -> Button {
    click(
        "social-apply",
        rect(28., y, 490., 46.)
            .rounded(px(12.))
            .bg(rgb(WHITE))
            .flex()
            .items_center()
            .justify_center()
            .child(font(text.to_owned(), 16., BOLD, BG)),
        action,
        cx,
    )
    .hover(|s| s.bg(rgb(0xdddddd)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;

    #[gpui::test]
    fn unread_badges_follow_the_sender_after_reordering_and_account_changes(
        cx: &mut TestAppContext,
    ) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let mut a = Launcher::new(cx.focus_handle(), Instant::now());
            window.focus(&a.focus, cx);
            a.rt = runtime::Runtime::preview();
            a.motion = false;
            a.goto(P::Friends);
            a.rt.contacts.truncate(2);
            for (i, person) in a.rt.contacts.iter_mut().enumerate() {
                person.id = 41;
                person.store = if i == 0 { Store::Steam } else { Store::Epic };
                person.game.clear();
                person.availability = Availability::Online;
            }
            for _ in 0..100 {
                a.rt.messenger.incoming(Store::Epic, 41);
            }
            a
        });
        ui.simulate_resize(gpui::size(px(920.), px(720.)));
        ui.run_until_parked();
        #[cfg(debug_assertions)]
        {
            assert!(ui.debug_bounds("friend-count-0").is_none());
            let button = ui.debug_bounds("friend-chat-1").unwrap();
            let content = ui.debug_bounds("friend-count-1").unwrap();
            assert_eq!(button.size, gpui::size(px(48.), px(36.)));
            assert!(content.origin.x >= button.origin.x);
            assert!(content.origin.x + content.size.width <= button.origin.x + button.size.width);
        }
        app.update(ui, |a, _| {
            assert_eq!((a.friend_unread(0), a.friend_unread(1)), (0, 100));
            assert_eq!(count_label(a.friend_unread(1)), "99+");
            assert_eq!(count_label(99), "99");
            a.rt.messenger.incoming(Store::Steam, 41);
            a.rt.contacts.swap(0, 1);
            assert_eq!((a.friend_unread(0), a.friend_unread(1)), (100, 1));
            assert_eq!(a.rt.messenger.total_unread(), 101);
            a.rt.messenger.reset(Store::Epic);
            assert_eq!((a.friend_unread(0), a.friend_unread(1)), (0, 1));
            assert_eq!(
                counter("Сообщения", a.rt.messenger.total_unread()),
                "Сообщения · 1"
            );
            a.rt.messenger.reset(Store::Steam);
            assert_eq!(
                counter("Сообщения", a.rt.messenger.total_unread()),
                "Сообщения"
            );
        });
    }

    #[gpui::test]
    fn friend_rows_and_playing_groups_open_their_own_service_and_keep_quick_actions(
        cx: &mut TestAppContext,
    ) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let mut a = Launcher::new(cx.focus_handle(), Instant::now());
            window.focus(&a.focus, cx);
            a.rt = runtime::Runtime::preview();
            a.rt.prefs.top_nav = true;
            a.motion = false;
            a.preview_epic_friend(cx);
            let D::Friend(i) = a.popup else {
                panic!("missing friend")
            };
            let epic = a.rt.contacts[i].clone();
            let mut steam = epic.clone();
            steam.store = Store::Steam;
            steam.id = epic.linked_steam.unwrap();
            steam.linked_steam = None;
            steam.availability = Availability::Online;
            steam.game = a.games[0].key.to_string();
            a.rt.contacts = vec![steam, epic];
            a.popup = D::None;
            a.friends_filter = None;
            a
        });
        ui.simulate_resize(gpui::size(px(1120.), px(820.)));
        ui.run_until_parked();
        let (x, y, steam, epic) = app.read_with(ui, |a, _| {
            assert_eq!(a.friend_groups().sessions[&0], vec![0]);
            (
                a.studio.pad,
                a.studio.inset[1],
                a.rt.contacts[0].id,
                a.rt.contacts[1].id,
            )
        });
        // The player row under the game mark opens the full Steam visitor.
        let content = 1120. - x * 2.;
        let first = (content + sessions::GAP) / sessions::columns(content) as f32 - sessions::GAP;
        let card = if content >= 1000. { 148. } else { 194. } + 64.;
        let ordinary = y + card + 166. + 16. + 62. + 39.;
        ui.simulate_click(point(px(x + 42.), px(y + card + 124.)), Modifiers::default());
        ui.run_until_parked();
        assert!(app.read_with(ui, |a, _| {
            a.page == P::Showcase && a.profile_id() == Some(steam) && a.popup == D::None
        }));
        ui.simulate_keystrokes("escape");
        ui.run_until_parked();
        assert!(app.read_with(ui, |a, _| a.page == P::Friends && a.popup == D::None));
        // The ordinary Epic row still has its own independent actions menu.
        ui.simulate_click(
            point(px(x + first - 74.), px(ordinary)),
            Modifiers::default(),
        );
        ui.run_until_parked();
        assert!(app.read_with(ui, |a, _| a.page == P::Friends && a.popup == D::Friend(1)));
        ui.update(|window, cx| assert!(app.read(cx).focus.is_focused(window)));
        ui.simulate_keystrokes("escape");
        ui.run_until_parked();
        assert!(app.read_with(ui, |a, _| a.page == P::Friends && a.popup == D::None));
        ui.simulate_click(point(px(x + 42.), px(ordinary)), Modifiers::default());
        ui.run_until_parked();
        app.read_with(ui, |a, _| {
            assert!(matches!(a.page, P::EpicFriend(_)) && a.popup == D::None);
            assert_eq!(a.epic_friend_index(), Some(1));
            assert_eq!(a.epic_friend_profile(epic).unwrap().display_name(), "Mira");
            assert_eq!(a.epic_friend_steam(epic), Some(steam));
            assert!(a.rt.decorations.friend.is_none() && a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn epic_friend_visit_follows_the_peer_and_rejects_changes_of_owner(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.preview_epic_friend(cx);
            let D::Friend(i) = a.popup else {
                panic!("missing friend")
            };
            let id = a.rt.contacts[i].id;
            let steam = a.epic_friend_steam(id).unwrap();
            a.popup = D::None;
            let open = a.friend_profile_action(i);
            let other = (i + 1) % a.rt.contacts.len();
            a.rt.contacts.swap(i, other);
            a.act(open, cx);
            assert_eq!(a.epic_friend_index(), Some(other));
            assert!(a.epic_friend_profile(id).is_some());
            let _ = a.epic_friend_page(390., 420., cx);
            a.social_action(Action::EpicSteam(id, a.rt.egs.generation, steam), cx);
            assert!(a.page == P::Showcase && a.profile_id() == Some(steam));
            a.go_back();
            assert_eq!(a.epic_friend_index(), Some(other));
            a.rt.egs.id = "b".repeat(32);
            assert!(a.epic_friend_index().is_none());
            assert!(a.epic_friend_profile(id).is_none());
            assert!(a.epic_friend_steam(id).is_none());
            let _ = a.epic_friend_page(390., 420., cx);
            a.go_back();
            a.act(open, cx);
            assert!(a.page == P::Friends && a.popup == D::None && a.rt.opened.is_empty());
            assert!(!a.open_friend_profile(usize::MAX, cx));
        });
    }

    #[gpui::test]
    fn starred_friends_respect_search_presence_and_service_without_duplicates(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.rt = runtime::Runtime::preview();
            a.goto(P::Friends);
            a.games[0].title = "Лунная станция".into();
            let mut person = a.rt.contacts[0].clone();
            person.name = "Лис".into();
            person.store = Store::Steam;
            person.availability = Availability::Online;
            person.game = a.games[0].key.to_string();
            a.rt.contacts = vec![person; 6];
            for (i, person) in a.rt.contacts.iter_mut().enumerate() {
                person.id = 76561198000000001 + i as u64;
            }
            a.rt.contacts[1].store = Store::Epic;
            a.rt.contacts[1].game = "Солнечный ветер".into();
            a.rt.contacts[2].store = Store::Epic;
            a.rt.contacts[2].availability = Availability::Offline;
            a.rt.contacts[3].app = 991234;
            a.rt.hidden_steam.insert(991234);
            a.rt.contacts[5].game.clear();
            a.preview_friend_stars(&[0, 1, 2, 3]);
            let groups = a.friend_groups();
            assert_eq!(
                (groups.total, groups.online, groups.playing, groups.offline),
                (6, 5, 3, 1)
            );
            assert_eq!(groups.starred, vec![0, 1, 2, 3]);
            assert_eq!(groups.sessions[&0], vec![4]);
            assert!(groups.other_games.is_empty());
            assert_eq!(groups.remaining, [vec![5], vec![], vec![]]);

            a.preview_friends_playing();
            let groups = a.friend_groups();
            assert_eq!(groups.starred, vec![0, 1]);
            assert_eq!(groups.sessions[&0], vec![4]);
            assert!(groups.remaining.iter().all(Vec::is_empty));
            a.preview_friend_search("Лис Ветер");
            let groups = a.friend_groups();
            assert_eq!(groups.starred, vec![1]);
            assert_eq!(groups.total, 1);
            assert!(groups.sessions.is_empty() && groups.other_games.is_empty());
            assert!(a.other(396., 500., cx).1 < 460.);
            a.act(A::FilterFriends(Some(Store::Steam)), cx);
            assert!(a.friend_groups().starred.is_empty());
            a.act(A::Clear, cx);
            assert_eq!(a.friend_groups().starred, vec![0]);
            a.act(A::FilterFriends(None), cx);
            a.set_friend_presence(Presence::Offline);
            assert_eq!(a.friend_groups().starred, vec![2]);
            a.set_friend_presence(Presence::All);
            a.preview_friend_search("Лунная");
            assert_eq!(a.friend_groups().starred, vec![0]);
            a.preview_friend_stars(&[]);
            let groups = a.friend_groups();
            assert!(groups.starred.is_empty());
            assert_eq!(groups.sessions[&0], vec![0, 4]);
        });
    }

    #[gpui::test]
    fn friend_star_click_is_reversible_and_does_not_open_the_profile(cx: &mut TestAppContext) {
        for (store, width) in [(Store::Steam, 1120.), (Store::Epic, 470.)] {
            let (app, ui) = cx.add_window_view(|window, cx| {
                let mut a = Launcher::new(cx.focus_handle(), Instant::now());
                window.focus(&a.focus, cx);
                a.rt = runtime::Runtime::preview();
                a.rt.prefs.top_nav = true;
                a.motion = false;
                a.goto(P::Friends);
                a.rt.contacts.truncate(1);
                let friend = &mut a.rt.contacts[0];
                friend.id = 76561198000000001;
                friend.name = "Анна".into();
                friend.store = store;
                friend.availability = Availability::Online;
                friend.game.clear();
                let mut pinned = friend.clone();
                pinned.id += 1;
                pinned.name = "Ян".into();
                pinned.store = if store == Store::Steam {
                    Store::Epic
                } else {
                    Store::Steam
                };
                a.rt.contacts.push(pinned);
                a.preview_friend_stars(&[1]);
                a
            });
            ui.simulate_resize(gpui::size(px(width), px(700.)));
            ui.run_until_parked();
            let star = app.read_with(ui, |a, _| {
                let top = a.studio.inset[1];
                let content = width - a.studio.pad * 2.;
                let first = (content + sessions::GAP) / sessions::columns(content) as f32 - sessions::GAP;
                let bottom = if content >= 1000. { 148. } else { 194. };
                point(px(a.studio.pad + first - 34.), px(top + bottom + 105.))
            });
            // Removing the only pin puts Анна in the place of Ян at the same coordinates.
            ui.simulate_click(star, Modifiers::default());
            ui.run_until_parked();
            assert!(app.read_with(ui, |a, _| a.friend_groups().starred.is_empty()));
            ui.simulate_event(gpui::MouseDownEvent {
                position: star,
                modifiers: Modifiers::default(),
                button: gpui::MouseButton::Left,
                click_count: 2,
                first_mouse: false,
            });
            ui.simulate_event(gpui::MouseUpEvent {
                position: star,
                modifiers: Modifiers::default(),
                button: gpui::MouseButton::Left,
                click_count: 2,
            });
            ui.run_until_parked();
            assert!(app.read_with(ui, |a, _| {
                a.friend_groups().starred.is_empty() && a.popup == D::None
            }));
            for saved in [true, false] {
                ui.simulate_click(star, Modifiers::default());
                ui.run_until_parked();
                assert!(app.read_with(ui, |a, _| {
                    a.friend_starred(0) == saved
                        && !a.friend_starred(1)
                        && a.popup == D::None
                        && a.page == P::Friends
                }));
            }
            ui.simulate_keystrokes("ctrl-k a");
            assert!(app.read_with(ui, |a, _| a.friend_query() == "a"));
        }
    }

    #[gpui::test]
    fn friend_notification_button_preserves_the_open_card_and_unread(cx: &mut TestAppContext) {
        // Header coordinates for the two default cards without profile data.
        for (i, x, y) in [(0, 581., 225.), (1, 594., 194.)] {
            let (app, ui) = cx.add_window_view(|window, cx| {
                let mut a = Launcher::new(cx.focus_handle(), Instant::now());
                window.focus(&a.focus, cx);
                a.rt = runtime::Runtime::preview();
                a.motion = false;
                a.goto(P::Friends);
                a.rt.contacts.truncate(2);
                for (n, person) in a.rt.contacts.iter_mut().enumerate() {
                    person.id = 41;
                    person.store = if n == 0 { Store::Steam } else { Store::Epic };
                    person.linked_steam = None;
                    person.game.clear();
                    person.app = 0;
                }
                a.rt.messenger.incoming(a.rt.contacts[i].store, 41);
                a.preview_friend_stars(&[i]);
                a.popup = D::Friend(i);
                a
            });
            ui.simulate_resize(gpui::size(px(920.), px(700.)));
            ui.run_until_parked();
            for muted in [true, false] {
                ui.simulate_click(point(px(x), px(y)), Modifiers::default());
                ui.run_until_parked();
                app.read_with(ui, |a, _| {
                    assert_eq!(a.friend_muted(i), muted, "contact {i}");
                    assert!(a.popup == D::Friend(i) && a.friend_starred(i));
                    assert!(!a.friend_muted(1 - i));
                    assert_eq!(a.friend_unread(i), 1);
                });
            }
        }
    }

    #[gpui::test]
    fn epic_alias_search_uses_the_active_roster_only(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.preview_epic_friend(cx);
            let D::Friend(i) = a.popup else {
                panic!("missing friend")
            };
            a.popup = D::None;
            assert_eq!(a.friend_label(i), "Мира  ·  Mira");
            assert!(a.contact_matches(i, "мира epic mira"));
            assert!(!a.contact_matches(i, "steam мира"));
            assert!(!a.contact_matches(usize::MAX, "мира"));
            a.preview_friend_search("EPIC Мира mi");
            assert_eq!(a.friend_groups().total, 1);
            a.rt.contacts[i].store = Store::Steam;
            assert_eq!(a.friend_label(i), "Mira");
            assert!(!a.contact_matches(i, "мира"));
            a.rt.contacts[i].store = Store::Epic;
            a.rt.epic_live = true;
            assert_eq!(a.friend_label(i), "Mira");
            a.rt.epic_live = false;
            a.rt.egs.id = "c".repeat(32);
            assert!(!a.contact_matches(i, "мира"));
            assert_eq!(a.friend_label(i), "Mira");
        });
    }

    #[gpui::test]
    fn friend_presence_tabs_keep_the_query_and_escape_resets_both(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let mut a = Launcher::new(cx.focus_handle(), Instant::now());
            window.focus(&a.focus, cx);
            a.rt = runtime::Runtime::preview();
            a.rt.prefs.top_nav = true;
            a.motion = false;
            a.goto(P::Friends);
            a
        });
        ui.simulate_resize(gpui::size(px(1120.), px(700.)));
        ui.simulate_keystrokes("ctrl-k e p i c");
        ui.run_until_parked();
        let tab = app.read_with(ui, |a, _| {
            let [side, top] = a.studio.inset;
            let width = 1120. - side - 2. * a.studio.pad;
            let center = if width >= 1000. { 126. } else { 172. };
            point(px(side + a.studio.pad + 220.), px(top + center))
        });
        ui.simulate_click(tab, Modifiers::default());
        ui.run_until_parked();
        assert!(app.read_with(ui, |a, _| !a.editing
            && a.friend_presence() == Presence::Playing
            && a.friend_query() == "epic"));
        ui.simulate_keystrokes("escape");
        assert!(app.read_with(ui, |a, _| a.page == P::Friends && a.friend_search.is_none()));
    }

    #[gpui::test]
    fn friend_presence_combines_games_names_and_sources(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.rt = runtime::Runtime::preview();
            a.goto(P::Friends);
            a.games[0].title = "Лунная станция".into();
            let mut person = a.rt.contacts[0].clone();
            person.name = "Лис".into();
            person.store = Store::Steam;
            person.availability = Availability::Online;
            person.game = a.games[0].key.to_string();
            a.rt.contacts = vec![person; 7];
            a.rt.contacts[1].store = Store::Epic;
            a.rt.contacts[2].availability = Availability::Offline;
            a.rt.contacts[3].availability = Availability::Private;
            a.rt.contacts[4].availability = Availability::Unknown;
            a.rt.contacts[5].game = "Солнечный ветер".into();
            a.rt.contacts[6].app = 991234;
            a.rt.hidden_steam.insert(991234);

            a.preview_friends_playing();
            let result = a.friend_groups();
            assert_eq!(
                (result.total, result.online, result.playing, result.offline),
                (7, 4, 3, 1)
            );
            assert_eq!(result.sessions[&0], vec![0, 1]);
            assert_eq!(result.other_games, vec![5]);
            assert!(result.remaining.iter().all(Vec::is_empty));
            a.preview_friend_search("  лИс   лУн  ");
            let result = a.friend_groups();
            assert_eq!(result.sessions[&0], vec![0, 1]);
            assert_eq!(result.total, 2);
            a.preview_friend_search("стаНЦ Epic Лис");
            assert_eq!(a.friend_groups().sessions[&0], vec![1]);
            a.preview_friend_search("ветер Steam");
            assert_eq!(a.friend_groups().other_games, vec![5]);
            a.act(A::FilterFriends(Some(Store::Epic)), cx);
            assert_eq!(a.friend_groups().total, 0);
            a.act(A::Clear, cx);
            assert!(a.friend_presence() == Presence::Playing && a.friend_query().is_empty());
            assert_eq!(a.friend_groups().sessions[&0], vec![1]);

            a.act(A::FilterFriends(None), cx);
            a.scroll = 72.;
            a.target = 90.;
            a.set_friend_presence(Presence::Offline);
            assert!(!a.editing && a.scroll == 0. && a.target == 0.);
            let result = a.friend_groups();
            assert_eq!(result.remaining, [vec![], vec![2], vec![]]);
            assert!(result.sessions.is_empty() && result.other_games.is_empty());
            assert_eq!(result.total, 7);
            a.set_friend_presence(Presence::Online);
            assert_eq!(a.friend_groups().remaining, [vec![6], vec![], vec![]]);
            a.set_friend_presence(Presence::All);
            assert!(a.friend_search.is_none());
            assert_eq!(a.friend_groups().remaining[2], vec![3, 4]);
            a.preview_friend_search("лун");
            assert_eq!(a.friend_groups().total, 2);
            a.preview_friends_playing();
            a.rt.egs.generation += 1;
            a.reconcile_friend_search();
            assert!(a.friend_presence() == Presence::All && a.friend_query().is_empty());
        });
    }

    #[gpui::test]
    fn friend_search_combines_words_service_and_groups(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.rt = runtime::Runtime::preview();
            a.goto(P::Friends);
            let mut person = a.rt.contacts[0].clone();
            person.name = "Северный Лис".into();
            person.store = Store::Epic;
            person.game = a.games[0].key.to_string();
            a.rt.contacts = vec![person; 5];
            a.rt.contacts[1].availability = Availability::Offline;
            a.rt.contacts[2].availability = Availability::Private;
            a.rt.contacts[3].store = Store::Steam;
            a.rt.contacts[3].game.clear();
            a.rt.contacts[4].name = "Южный Лис".into();
            a.preview_friend_search("  лИс   EPic сЕв ");
            let result = a.friend_groups();
            assert_eq!(result.online, 1);
            assert_eq!(result.sessions[&0], vec![0]);
            assert_eq!(result.remaining, [vec![], vec![1], vec![2]]);
            a.act(A::FilterFriends(Some(Store::Steam)), cx);
            let result = a.friend_groups();
            assert!(result.sessions.is_empty() && result.remaining.iter().all(Vec::is_empty));
            let _ = a.other(540., 500., cx);
            a.act(A::Clear, cx);
            assert_eq!(a.friend_groups().remaining[0], vec![3]);
            assert!(a.editing && a.friend_query().is_empty());
        });
    }

    #[gpui::test]
    fn friend_search_shortcuts_and_account_isolation(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let mut a = Launcher::new(focus, Instant::now());
            a.rt = runtime::Runtime::preview();
            a.rt.prefs.top_nav = true;
            a.motion = false;
            a.query = "library".into();
            a.store_query = "shop".into();
            a.goto(P::Friends);
            a
        });
        ui.simulate_keystrokes("ctrl-k e p i c enter");
        assert!(app.read_with(ui, |a, _| a.page == P::Friends
            && !a.editing
            && a.friend_query() == "epic"));
        ui.simulate_keystrokes("ctrl-f n i k o");
        assert!(app.read_with(ui, |a, _| a.friend_query() == "niko"));
        ui.simulate_keystrokes("escape");
        app.update(ui, |a, _| {
            assert!(a.page == P::Friends && !a.editing && a.friend_search.is_none());
            assert_eq!(a.query, "library");
            assert_eq!(a.store_query, "shop");
            for step in 0..5 {
                a.preview_friend_search("local");
                assert_eq!(a.friend_query(), "local");
                match step {
                    0 => a.rt.steam.generation += 1,
                    1 => a.rt.egs.id = "a".repeat(32),
                    2 => a.rt.egs.generation += 1,
                    3 => a.rt.profile_key += 1,
                    _ => a.goto(P::Shop),
                }
                a.reconcile_friend_search();
                assert!(a.friend_search.is_none() && !a.editing);
            }
            assert_eq!(a.store_query, "shop");
        });
    }
}
