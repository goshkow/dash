//! Guide menu inside the existing Big Picture window. Bind contact and game
//! actions to the identity shown when the panel opened, never to a row index.
use super::*;
use crate::couch::{settings::Group, ChatTarget, Tab};
use crate::gamepad::Button as Pad;
use crate::library::downloads::{percent, rate_label, Phase, Transfer};
use crate::view::{font, icon, pad_cap};
use std::cmp::Reverse;

const INK: u32 = 0x15161a;
const SUB: u32 = 0xb9bec8;
const MEDIUM: FontWeight = FontWeight::SEMIBOLD;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(super) enum Pick {
    #[default]
    Start,
    Library,
    Shop,
    Alerts,
    Settings,
    List,
    Chat(usize),
    Downloads,
    Close,
}

use Pick::*;
const MENU: [Pick; 5] = [Start, Library, Shop, Alerts, Settings];

#[derive(Default)]
pub(super) struct State {
    owner: Option<(u64, u64, u64)>,
    ticket: usize,
    selected: Pick,
    resume: Option<(u64, String)>,
    failed: bool,
    alerts: bool,
    people: Vec<ChatTarget>,
    _clock: Option<Task<()>>,
}

impl State {
    pub(super) fn focus(&self) -> (usize, Pick) {
        (self.ticket, self.selected)
    }

    fn step(&mut self, button: Pad) {
        let last = self.people.len() + 1;
        let left = MENU.iter().position(|&p| p == self.selected);
        let row = left.unwrap_or(match self.selected {
            Chat(n) => n + 1,
            Downloads => last,
            _ => 0,
        });
        let (left, row) = match button {
            Pad::Left | Pad::LB => (true, if self.selected == Downloads { 4 } else { row }),
            Pad::Right | Pad::RB => (false, row.min(last)),
            Pad::Up => (left.is_some(), row.saturating_sub(1)),
            Pad::Down => (left.is_some(), row + 1),
            Pad::LT => (left.is_some(), 0),
            Pad::RT => (left.is_some(), 4),
            _ => return,
        };
        self.selected = if left {
            MENU[row.min(MENU.len() - 1)]
        } else if row == 0 {
            List
        } else if row >= last {
            Downloads
        } else {
            Chat(row - 1)
        };
    }
}

impl Launcher {
    pub(crate) fn quick_open(&self) -> bool {
        self.rt.couch.active && self.console.quick.owner == Some(self.couch_identity())
    }

    pub(crate) fn close_quick_panel(&mut self) {
        self.console.quick = State {
            ticket: self.console.quick.ticket.wrapping_add(1),
            ..Default::default()
        };
    }

    fn quick_people(&self, alerts: bool) -> Vec<ChatTarget> {
        let mut contacts: Vec<_> = self
            .rt
            .contacts
            .iter()
            .enumerate()
            .filter_map(|(i, f)| {
                let (store, id) = self.peer(i);
                let unread = self.rt.messenger.unread(store, id);
                (!alerts || unread > 0)
                    .then_some((Reverse((unread, f.playing(), f.availability.online())), i))
            })
            .collect();
        if contacts.len() > 3 {
            contacts.select_nth_unstable(3);
            contacts.truncate(3);
        }
        contacts.sort_unstable();
        contacts
            .into_iter()
            .map(|(_, i)| ChatTarget::new(self, i))
            .collect()
    }

    pub(crate) fn refresh_quick_people(&mut self) {
        let people = self.quick_people(self.console.quick.alerts);
        let q = &mut self.console.quick;
        if people != q.people {
            if let Chat(n) = q.selected {
                q.selected = people
                    .iter()
                    .position(|target| q.people.get(n) == Some(target))
                    .map_or(List, Chat);
            }
            q.ticket = q.ticket.wrapping_add(1);
            q.people = people;
        }
    }

    pub(crate) fn toggle_quick_panel(&mut self, cx: &mut Cx) {
        let close = self.quick_open();
        self.close_quick_panel();
        if close || !self.rt.couch.active || self.agreement.is_some() || self.popup != D::None {
            cx.notify();
            return;
        }
        let resume = self.last_focused_game();
        let clock = (!self.demo).then(|| {
            cx.spawn(async move |owner, cx| loop {
                let seconds = 60 - jiff::Zoned::now().second() as u64;
                cx.background_executor()
                    .timer(Duration::from_secs(seconds.max(1)))
                    .await;
                if !owner
                    .update(cx, |a, cx| {
                        if !a.quick_open() {
                            return false;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            })
        });
        self.console.quick = State {
            owner: Some(self.couch_identity()),
            ticket: self.console.quick.ticket,
            people: self.quick_people(false),
            resume,
            _clock: clock,
            ..Default::default()
        };
        cx.notify();
    }

    fn quick_running(&self) -> Option<usize> {
        let (_, uid) = self.console.quick.resume.as_ref()?;
        self.games
            .iter()
            .position(|g| &g.uid == uid && self.public_game(g) && self.is_playing(g))
    }

    fn quick_choose(&mut self, pick: Pick, ticket: usize, cx: &mut Cx) {
        if !self.quick_open() || self.console.quick.ticket != ticket {
            return;
        }
        if self.agreement.is_some() || self.popup != D::None || pick == Close {
            self.close_quick_panel();
        } else if pick == Alerts {
            let alerts = !self.console.quick.alerts;
            let people = self.quick_people(alerts);
            let q = &mut self.console.quick;
            q.ticket = q.ticket.wrapping_add(1);
            q.alerts = alerts;
            q.people = people;
            q.selected = if !alerts {
                Alerts
            } else if q.people.is_empty() {
                List
            } else {
                Chat(0)
            };
        } else if pick == Start && self.console.quick.resume.is_some() {
            let stamp = self.console.quick.resume.as_ref().map(|r| r.0);
            if self
                .quick_running()
                .filter(|&i| self.running_game_stamp(i) == stamp)
                .is_some_and(|i| self.resume_running_game(i, cx))
                || self.popup != D::None
            {
                self.close_quick_panel();
            } else {
                self.console.quick.failed = true;
            }
        } else {
            let q = &self.console.quick;
            let alerts = q.alerts;
            let chat = match pick {
                Chat(i) => q.people.get(i).copied(),
                _ => None,
            };
            self.close_quick_panel();
            match pick {
                Start => self.couch_tab(Tab::Home, cx),
                Library => self.couch_tab(Tab::Library, cx),
                Shop => self.couch_tab(Tab::Store, cx),
                Downloads => self.couch_tab(Tab::Downloads, cx),
                List if !alerts => self.couch_tab(Tab::Friends, cx),
                Settings | List => {
                    if !self.can_open_couch_chat() {
                        self.couch_tab(self.rt.couch.tab, cx);
                    }
                    let group = if pick == List {
                        Group::Chats
                    } else {
                        Group::Pad
                    };
                    self.couch_settings(group, 0, false);
                }
                Chat(_) => {
                    if !self.can_open_couch_chat() {
                        self.couch_tab(Tab::Friends, cx);
                    }
                    if let Some(target) = chat.filter(|t| t.index(self).is_some()) {
                        self.open_couch_chat(target, cx);
                    } else {
                        self.couch_tab(Tab::Friends, cx);
                    }
                }
                Alerts | Close => unreachable!(),
            }
        }
        cx.notify();
    }

    pub(crate) fn quick_pad(&mut self, button: Pad, cx: &mut Cx) -> bool {
        if !self.quick_open() {
            return false;
        }
        self.rt.updater.activity();
        let q = &mut self.console.quick;
        let pick = match button {
            Pad::A => q.selected,
            Pad::B | Pad::Back | Pad::Start => Close,
            Pad::X => Alerts,
            Pad::Y => Settings,
            _ => {
                q.step(button);
                cx.notify();
                return true;
            }
        };
        let ticket = q.ticket;
        self.quick_choose(pick, ticket, cx);
        true
    }
}

fn glass(x: f32, y: f32, w: f32, h: f32, s: f32) -> Div {
    rect(x, y, w, h)
        .occlude()
        .rounded(px(22. * s))
        .border_1()
        .border_color(rgba(0xffffff29))
        .bg(rgba(0x191b20ed))
        .shadow_lg()
}

fn line() -> Div {
    div().flex().items_center()
}

fn ink(active: bool) -> u32 {
    if active {
        INK
    } else {
        WHITE
    }
}

impl Launcher {
    fn quick_button(&self, id: usize, pick: Pick, node: Div, cx: &mut Cx) -> Stateful<Div> {
        let ticket = self.console.quick.ticket;
        node.id(("quick-button", id))
            .cursor_pointer()
            .when(self.console.quick.selected == pick, |b| b.bg(rgb(WHITE)))
            .when(self.console.quick.selected != pick, |b| {
                b.hover(|b| b.bg(rgba(0xffffff1c)))
            })
            .on_click(cx.listener(move |a, _, _, cx| {
                cx.stop_propagation();
                a.quick_choose(pick, ticket, cx);
            }))
    }

    fn quick_menu(&self, x: f32, y: f32, s: f32, cx: &mut Cx) -> Div {
        let q = &self.console.quick;
        let mut menu = glass(x, y, 397. * s, 420. * s, s)
            .child(
                rect(27. * s, 20. * s, 345. * s, 38. * s)
                    .flex()
                    .items_center()
                    .child(font("Быстрый доступ", 22. * s, MEDIUM, WHITE)),
            )
            .child(rect(26. * s, 70. * s, 345. * s, 1.).bg(rgba(0xffffff1a)));
        let unread = self.rt.messenger.total_unread();
        for (i, pick) in MENU.into_iter().enumerate() {
            let active = q.selected == pick;
            let (glyph, name) = match pick {
                Start if q.resume.is_some() => ("play", "Вернуться в игру"),
                Start => ("home", "Главная"),
                Library => ("library", "Библиотека"),
                Shop => ("bag", "Магазин"),
                Alerts if q.alerts => ("people", "Друзья"),
                Alerts => (
                    if self.rt.prefs.disable_chat_alerts {
                        "bell-off"
                    } else {
                        "bell"
                    },
                    "Уведомления",
                ),
                Settings => ("gear", "Настройки"),
                _ => unreachable!(),
            };
            let mut text = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(font(name, 19. * s, MEDIUM, ink(active)).truncate());
            if pick == Start && q.resume.is_some() {
                let caption = if q.failed {
                    "Окно игры недоступно".to_owned()
                } else {
                    self.quick_running().map_or_else(
                        || "Игра завершена".to_owned(),
                        |i| self.games[i].title.clone(),
                    )
                };
                text = text.child(
                    font(
                        caption,
                        14. * s,
                        FontWeight::NORMAL,
                        if active { 0x4c505a } else { SUB },
                    )
                    .truncate(),
                );
            }
            let button = rect(14. * s, (84. + 64. * i as f32) * s, 367. * s, 59. * s)
                .rounded(px(14. * s))
                .flex()
                .items_center()
                .px(px(15. * s))
                .gap(px(16. * s))
                .child(icon(glyph, 22. * s, ink(active)))
                .child(text)
                .when(pick == Alerts && !q.alerts && unread > 0, |row| {
                    row.child(view::nav_unread(unread, 22. * s))
                })
                .when(active, |row| row.child(icon("right", 17. * s, INK)));
            menu = menu.child(self.quick_button(i, pick, button, cx));
        }
        menu
    }

    fn quick_friends(&self, x: f32, y: f32, s: f32, cx: &mut Cx) -> Div {
        let q = &self.console.quick;
        let active = q.selected == List;
        let online = self
            .rt
            .contacts
            .iter()
            .filter(|p| p.availability.online())
            .count();
        let (title, detail) = if q.alerts {
            ("Уведомления", "Настроить".to_owned())
        } else {
            ("Друзья", format!("В сети · {online}"))
        };
        let header = rect(12. * s, 12. * s, 514. * s, 52. * s)
            .rounded(px(13. * s))
            .flex()
            .items_center()
            .px(px(15. * s))
            .gap(px(12. * s))
            .child(font(title, 22. * s, MEDIUM, ink(active)).flex_1())
            .child(font(
                detail,
                16. * s,
                MEDIUM,
                if active { INK } else { SUB },
            ))
            .child(icon("right", 17. * s, ink(active)));
        let mut panel = glass(x, y, 540. * s, 282. * s, s)
            .child(self.quick_button(6, List, header, cx))
            .child(rect(26. * s, 70. * s, 486. * s, 1.).bg(rgba(0xffffff1a)));
        if q.people.is_empty() {
            let (symbol, text) = if q.alerts && self.rt.messenger.total_unread() != 0 {
                ("bell", "Чаты временно недоступны")
            } else if q.alerts {
                ("bell", "Нет непрочитанных сообщений")
            } else if self.rt.loading || self.rt.steam_busy || self.rt.epic_busy {
                ("people", "Загружаем друзей…")
            } else {
                ("people", "Список друзей пуст")
            };
            return panel.child(
                rect(0., 74. * s, 538. * s, 198. * s)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(13. * s))
                    .child(icon(symbol, 38. * s, SUB))
                    .child(font(text, 17. * s, MEDIUM, SUB)),
            );
        }
        for (n, target) in q.people.iter().enumerate() {
            let pick = Chat(n);
            let active = q.selected == pick;
            let mut row = rect(12. * s, (79. + n as f32 * 64.) * s, 514. * s, 61. * s)
                .rounded(px(13. * s))
                .flex()
                .items_center()
                .px(px(15. * s))
                .gap(px(14. * s));
            if let Some(i) = self
                .peer_index(target.peer)
                .filter(|&i| ChatTarget::new(self, i) == *target)
            {
                let p = &self.rt.contacts[i];
                let (status, color) = self.contact_status(i);
                let unread = self.rt.messenger.unread(target.peer.0, target.peer.1);
                row = row
                    .child(self.avatar(i, 42. * s, true))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(font(p.name.clone(), 17. * s, MEDIUM, ink(active)).truncate())
                            .child(
                                font(
                                    status,
                                    14.5 * s,
                                    FontWeight::NORMAL,
                                    if active { 0x424953 } else { color },
                                )
                                .truncate(),
                            ),
                    )
                    .when(unread > 0, |d| d.child(view::nav_unread(unread, 22. * s)))
                    .child(icon(
                        p.store.icon(),
                        19. * s,
                        if active { INK } else { SUB },
                    ));
            } else {
                row = row.child(font("Контакт недоступен", 17. * s, MEDIUM, ink(active)));
            }
            panel = panel.child(self.quick_button(7 + n, pick, row, cx));
        }
        panel
    }

    fn quick_download(
        &self,
        x: f32,
        y: f32,
        s: f32,
        download: Option<(&Transfer, &str, Option<f32>)>,
        cx: &mut Cx,
    ) -> Stateful<Div> {
        let active = self.console.quick.selected == Downloads;
        let mut head = line()
            .w_full()
            .gap(px(12. * s))
            .child(icon("download", 21. * s, ink(active)))
            .child(font("Загрузки", 21. * s, MEDIUM, ink(active)).flex_1());
        let mut body = glass(x, y, 540. * s, 120. * s, s)
            .px(px(27. * s))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(11. * s));
        let mut label = "Очередь пуста".to_owned();
        let mut bar = None;
        if let Some((t, status, progress)) = download {
            label = format!("{status} · {}", t.title);
            if t.phase == Phase::Downloading && t.speed > 0 {
                head = head.child(font(
                    rate_label(t.speed, self.rt.prefs.network_bits),
                    16. * s,
                    MEDIUM,
                    if active { INK } else { SUB },
                ));
            }
            if let Some(value) = progress {
                head = head.child(font(percent(value), 16. * s, MEDIUM, ink(active)));
                bar = Some(
                    div()
                        .w_full()
                        .h(px(5. * s))
                        .rounded_full()
                        .bg(rgba(if active { 0x10121729 } else { 0xffffff24 }))
                        .child(
                            div()
                                .h_full()
                                .w(relative(value.clamp(0., 1.)))
                                .rounded_full()
                                .bg(rgb(if active { INK } else { 0x9bd3ff })),
                        ),
                );
            }
        }
        body = body
            .child(head.child(icon("right", 17. * s, ink(active))))
            .child(
                font(
                    label,
                    16. * s,
                    FontWeight::NORMAL,
                    if active { 0x424953 } else { SUB },
                )
                .w_full()
                .truncate(),
            )
            .children(bar);
        self.quick_button(10, Downloads, body, cx)
    }

    pub(crate) fn quick_panel(
        &self,
        w: f32,
        h: f32,
        download: Option<(&Transfer, &str, Option<f32>)>,
        cx: &mut Cx,
    ) -> Div {
        let s = (w / 1110.).min(h / 720.).min(1.85);
        let x = (w - 956. * s) * 0.5;
        let y = (h - 420. * s) * 0.5;
        let now = jiff::Zoned::now();
        let date = format!("{:02}.{:02}.{}", now.day(), now.month(), now.year());
        let time = format!("{:02}:{:02}", now.hour(), now.minute());
        let clock = rect(39. * s, 0., 300. * s, 86. * s)
            .flex()
            .items_center()
            .gap(px(15. * s))
            .child(font(time, 23. * s, MEDIUM, WHITE))
            .child(font(date, 16. * s, FontWeight::NORMAL, SUB));
        let logo = rect((w - 124. * s) * 0.5, 28. * s, 124. * s, 30. * s).child(
            svg()
                .path("dash-srez.svg")
                .w(px(124. * s))
                .h(px(30. * s))
                .text_color(rgb(WHITE)),
        );
        let close = rect(w - 169. * s, 21. * s, 132. * s, 44. * s)
            .rounded(px(13. * s))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(10. * s))
            .bg(rgba(0xffffff11))
            .child(icon("x", 15. * s, WHITE))
            .child(font("Закрыть", 16. * s, MEDIUM, WHITE));
        let top = rect(0., 0., w, 86. * s)
            .bg(rgba(0x141519e9))
            .border_b_1()
            .border_color(rgba(0xffffff1e))
            .child(clock)
            .child(logo)
            .child(self.quick_button(11, Close, close, cx));
        let state = &self.rt.couch;
        let hints = self
            .rt
            .prefs
            .controls
            .hints(state.keyboard, state.playstation);
        let mut dock = line()
            .rounded(px(19. * s))
            .border_1()
            .border_color(rgba(0xffffff29))
            .bg(rgba(0x191b20f7))
            .shadow_lg()
            .p(px(7. * s))
            .gap(px(3. * s));
        for (pad, text) in [
            (Pad::A, "Выбрать"),
            (
                Pad::X,
                if self.console.quick.alerts {
                    "Друзья"
                } else {
                    "Уведомления"
                },
            ),
            (Pad::Y, "Настройки"),
            (Pad::B, "Закрыть"),
        ] {
            let ticket = self.console.quick.ticket;
            dock = dock.child(
                line()
                    .id(("quick-hint", pad as usize))
                    .rounded(px(13. * s))
                    .h(px(43. * s))
                    .px(px(14. * s))
                    .gap(px(9. * s))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgba(0xffffff1c)))
                    .on_click(cx.listener(move |a, _, _, cx| {
                        cx.stop_propagation();
                        if ticket == a.console.quick.ticket {
                            a.quick_pad(pad, cx);
                        }
                    }))
                    .child(pad_cap(pad, hints, s, false))
                    .child(font(text, 16. * s, MEDIUM, WHITE)),
            );
        }
        let content = div()
            .relative()
            .size_full()
            .bg(rgba(0x06080bbe))
            .child(top)
            .child(self.quick_menu(x, y, s, cx))
            .child(self.quick_friends(x + 416. * s, y, s, cx))
            .child(self.quick_download(x + 416. * s, y + 300. * s, s, download, cx))
            .child(
                rect(0., h - 96. * s, w, 72. * s)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(dock),
            );
        let panel = rect(0., 0., w, h).occlude().overflow_hidden();
        if self.motion && !self.demo {
            panel.child(content.with_animation(
                "quick-enter",
                Animation::new(Duration::from_millis(210)),
                move |node, t| {
                    let left = (1. - t).powi(3);
                    node.top(px(left * 14. * s)).opacity(1. - left)
                },
            ))
        } else {
            panel.child(content)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;

    #[gpui::test]
    fn quick_shortcut_owns_keyboard_until_closed_and_preserves_focus(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let mut a = Launcher::new(focus, Instant::now());
            a.rt = runtime::Runtime::preview();
            a.motion = false;
            a
        });
        ui.simulate_resize(size(px(1024.), px(640.)));
        ui.simulate_keystrokes("f11 right");
        let before = app.read_with(ui, |a, _| a.rt.couch.index());
        ui.simulate_keystrokes("shift-tab right down");
        assert!(app.read_with(ui, |a, _| a.quick_open()
            && a.console.quick.selected == Chat(0)));
        ui.simulate_keystrokes("escape");
        assert!(app.read_with(ui, |a, _| !a.quick_open()
            && a.rt.couch.active
            && a.rt.couch.index() == before));
        ui.simulate_keystrokes("shift-tab down enter");
        assert!(app.read_with(ui, |a, _| !a.quick_open() && a.rt.couch.tab == Tab::Library));
    }

    #[gpui::test]
    fn quick_remote_reaches_empty_downloads_and_chat_preferences(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            assert!(!a.quick_pad(Pad::A, cx));
            a.begin_couch(cx);
            a.toggle_quick_panel(cx);
            let ticket = a.console.quick.ticket;
            for button in [Pad::Right, Pad::Down, Pad::A] {
                assert!(a.quick_pad(button, cx));
            }
            assert!(!a.quick_open());
            assert_eq!(a.rt.couch.tab, Tab::Downloads);
            a.toggle_quick_panel(cx);
            a.quick_choose(Library, ticket, cx);
            assert!(a.quick_open());
            a.quick_pad(Pad::X, cx);
            assert!(a.console.quick.alerts && a.console.quick.people.is_empty());
            a.quick_pad(Pad::A, cx);
            assert_eq!(
                a.rt.couch
                    .sheet
                    .as_ref()
                    .and_then(|s| s.settings.as_ref())
                    .map(|p| p.group),
                Some(Group::Chats)
            );
            a.toggle_quick_panel(cx);
            a.quick_pad(Pad::Y, cx);
            assert_eq!(
                a.rt.couch
                    .sheet
                    .as_ref()
                    .and_then(|s| s.settings.as_ref())
                    .map(|p| p.group),
                Some(Group::Pad)
            );
        });
    }

    #[gpui::test]
    fn quick_unread_chat_keeps_identity_after_roster_change(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            a.rt = runtime::Runtime::preview();
            for (i, person) in a.rt.contacts.iter_mut().enumerate() {
                person.id = 900 + i as u64;
            }
            let peer = a.peer(2);
            a.begin_couch(cx);
            a.toggle_quick_panel(cx);
            a.quick_pad(Pad::X, cx);
            assert_eq!(a.console.quick.selected, List);
            a.rt.messenger.incoming(peer.0, peer.1);
            a.refresh_quick_people();
            a.quick_pad(Pad::Down, cx);
            assert_eq!(a.console.quick.selected, Chat(0));
            let other = a.peer(0);
            a.rt.messenger.incoming(other.0, other.1);
            a.rt.messenger.incoming(other.0, other.1);
            a.refresh_quick_people();
            assert_eq!(a.console.quick.selected, Chat(1));
            a.rt.contacts.swap(0, 2);
            a.quick_pad(Pad::A, cx);
            assert_eq!(
                a.rt.couch.chat.as_ref().map(|chat| chat.target.peer),
                Some(peer)
            );
        });
    }

    #[gpui::test]
    fn quick_resume_rejects_replaced_windows_and_profile_switches(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            a.begin_couch(cx);
            a.rt.playing.insert(a.games[0].uid.clone());
            a.set_test_running_game_stamp(0, Some(41));
            a.toggle_quick_panel(cx);
            assert_eq!(a.quick_running(), Some(0));
            a.set_test_running_game_stamp(0, Some(42));
            a.quick_pad(Pad::A, cx);
            assert!(a.quick_open() && a.console.quick.failed && a.popup == D::None);
            a.rt.steam.generation += 1;
            assert!(!a.quick_open());
            assert!(!a.quick_pad(Pad::A, cx));
        });
    }
}
