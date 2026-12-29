//! Big Picture retains controller navigation while its child window has focus.
use super::*;
use crate::gamepad::{Button, Poller};

const COLUMNS: usize = 11;
const KEYS: usize = COLUMNS * 4;
const RU: &str = "йцукенгшщзхфывапролджэячсмитьбюёъ1234567890?";
const EN: &str = "qwertyuiop!asdfghjkl.,zxcvbnm-_@:1234567890?";

// Networking can change what Start or Enter means between input polls.
// Only act on a binding the player has already seen in this conversation.
#[derive(Clone, Copy, PartialEq, Eq)]
struct EpicControls {
    peer: Peer,
    revision: u64,
    typing: bool,
    searching: bool,
    finding: bool,
    send: bool,
    filter: bool,
    earlier: Option<bool>,
}

#[derive(Default)]
pub(super) struct Pad {
    watching: bool,
    pub(super) connected: bool,
    pub(super) sony: bool,
    pub(super) typing: bool,
    index: usize,
    latin: bool,
    upper: bool,
    displayed: Option<EpicControls>,
}

impl Pad {
    pub(super) fn tips(&self, width: f32, pairs: &[(Button, &'static str)]) -> Div {
        use crate::controls::Hints;
        let guide = if self.sony {
            Hints::PlayStation
        } else {
            Hints::Xbox
        };
        let narrow = width < 414.;
        let scale = if narrow { 0.53 } else { 0.63 };
        let mut line = div()
            .flex()
            .items_center()
            .gap(px(if narrow { 7. } else { 13. }))
            .line_height(px(22.))
            .text_size(px(if narrow { 11. } else { 12. }));
        for &(key, text) in pairs {
            let pair = div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(crate::view::pad_cap(key, guide, scale, false));
            line = line.child(pair.child(text));
        }
        line
    }

    fn letters(&self) -> impl Iterator<Item = char> {
        let upper = self.upper;
        (if self.latin { EN } else { RU }).chars().map(move |c| {
            if upper {
                c.to_uppercase().next().unwrap_or(c)
            } else {
                c
            }
        })
    }

    fn move_key(&mut self, button: Button) {
        self.index = match button {
            Button::Up => (self.index + KEYS - COLUMNS) % KEYS,
            Button::Down => (self.index + COLUMNS) % KEYS,
            Button::Left | Button::Right => {
                let column = self.index % COLUMNS;
                let step = if button == Button::Left {
                    COLUMNS - 1
                } else {
                    1
                };
                self.index - column + (column + step) % COLUMNS
            }
            _ => self.index,
        };
    }
}

impl Messenger {
    fn epic_controls(&self) -> Option<EpicControls> {
        let peer = self.selected.filter(|p| p.0 == Store::Epic)?;
        let history = self.epic.as_ref();
        if self.voice.is_some()
            || self.closing_panel()
            || (history.is_some_and(epic::History::pending) && !(self.searching && self.pad.typing))
        {
            return None;
        }
        Some(EpicControls {
            peer,
            revision: self.revision,
            typing: self.pad.typing,
            searching: self.searching,
            finding: self.find.is_some(),
            send: history.is_some_and(epic::History::ready),
            filter: history.is_some_and(epic::History::needs_filter),
            earlier: history.and_then(epic::History::more),
        })
    }

    pub(super) fn remember_epic_controls(&mut self) {
        self.pad.displayed = self.epic_controls();
    }

    pub(super) fn epic_controls_shown(&self) -> bool {
        self.pad
            .displayed
            .is_some_and(|shown| self.epic_controls() == Some(shown))
    }

    pub(super) fn earlier_epic_label(&self, filtered: bool) -> &'static str {
        match (self.pad.connected, filtered) {
            (true, true) => "← · Ещё с фильтрами Epic",
            (true, false) => "← · Предыдущие сообщения",
            (false, true) => "Ctrl + PgUp · Ещё с фильтрами Epic",
            (false, false) => "Ctrl + PgUp · Предыдущие сообщения",
        }
    }

    pub(super) fn earlier_epic_key(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = self
            .pad
            .displayed
            .filter(|s| !s.typing && !s.searching && self.epic_controls_shown())
        else {
            return;
        };
        let Some(filtered) = shown.earlier else {
            return;
        };
        let list = &self.thread.scroll;
        let viewport = list.viewport_bounds();
        if !list
            .bounds_for_item(0)
            .is_some_and(|b| b.top() >= viewport.top() && b.bottom() <= viewport.bottom())
        {
            // Reveal the offer first. Navigation alone cannot grant consent.
            list.scroll_to(ListOffset::default());
            cx.notify();
            return;
        }
        self.earlier_epic(shown.peer, filtered, cx);
    }

    pub(super) fn watch_controller(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.pad.watching
            || cfg!(any(test, feature = "previews"))
            || !self.owner.read(cx).rt.couch.active
        {
            return;
        }
        self.pad.watching = true;
        let weak = cx.weak_entity();
        w.spawn(cx, async move |cx| {
            let mut input = Poller::default();
            loop {
                let Ok(Some(wait)) = cx.update(|window, cx| {
                    let mut connected = false;
                    let keep = weak
                        .update(cx, |chat, cx| {
                            if !chat.owner.read(cx).rt.couch.active {
                                chat.pad = Pad::default();
                                cx.notify();
                                return false;
                            }
                            let config = chat.owner.read(cx).rt.prefs.controls;
                            config.configure(&mut input);
                            let left_held = input.held(Button::Left);
                            let mut buttons = input.poll(
                                window.is_window_active() && window.visibility().is_visible(),
                            );
                            connected = input.connected();
                            let sony = config.hints(false, input.playstation())
                                == crate::controls::Hints::PlayStation;
                            if sony != chat.pad.sony {
                                chat.pad.sony = sony;
                                cx.notify();
                            }
                            if chat.pad.connected != connected {
                                chat.pad.connected = connected;
                                chat.pad.typing = false;
                                cx.notify();
                            }
                            // Never let two controllers compose and send in one frame.
                            if buttons.len() == 1 && chat.focus.is_focused(window) {
                                chat.owner.update(cx, |app, _| app.rt.updater.activity());
                                let button = buttons.remove(0);
                                let repeat_consent = button == Button::Left
                                    && left_held
                                    && matches!(chat.selected, Some((Store::Epic, _)))
                                    && !chat.pad.typing;
                                if !repeat_consent {
                                    chat.pad_input(button, window, cx);
                                }
                            }
                            true
                        })
                        .unwrap_or(false);
                    keep.then_some(if connected { 16 } else { 180 })
                }) else {
                    break;
                };
                cx.background_executor()
                    .timer(Duration::from_millis(wait))
                    .await;
            }
        })
        .detach();
    }

    pub(super) fn cycle(&mut self, previous: bool, cx: &mut Context<Self>) {
        let app = self.owner.read(cx);
        let rows = self.roster(app);
        if rows.is_empty() {
            return;
        }
        let at = rows
            .iter()
            .position(|&i| self.selected == Some(app.peer(i)));
        let next = at.map_or(0, |at| {
            if previous {
                (at + rows.len() - 1) % rows.len()
            } else {
                (at + 1) % rows.len()
            }
        });
        self.choose(app.peer(rows[next]), cx);
    }

    pub(super) fn scroll_page(&mut self, up: bool) {
        let list = &self.thread.scroll;
        let past_last = list.logical_scroll_top().item_ix == list.item_count();
        let distance = if up && past_last {
            -1.85
        } else if up {
            -0.85
        } else {
            0.85
        };
        list.scroll_by(list.viewport_bounds().size.height * distance);
        if self.find.is_none() && up && list.logical_scroll_top().item_ix < 3 {
            self.thread.request_older();
        }
    }

    pub(super) fn pad_input(&mut self, button: Button, w: &mut Window, cx: &mut Context<Self>) {
        use Button::*;
        if self
            .owner
            .update(cx, |app, cx| app.incoming_pad(button, cx))
        {
            return;
        }
        if self.thread.reactions.picker.is_some() {
            use reactions::{Action::*, COLUMNS, PAGE};
            self.reaction_action(
                match button {
                    A => Choose,
                    X => Retry,
                    B | Back => Close,
                    Left => Move(-1),
                    Right => Move(1),
                    Up => Move(-(COLUMNS as i32)),
                    Down => Move(COLUMNS as i32),
                    LB => Move(-(PAGE as i32)),
                    RB => Move(PAGE as i32),
                    LT => Target(-1),
                    RT => Target(1),
                    _ => return,
                },
                cx,
            );
            return;
        }
        if self.find.is_some() {
            match button {
                B | Back => self.close_find(),
                Up | LT | A => self.navigate_find(true, cx),
                Down | RT => self.navigate_find(false, cx),
                LB | RB => self.cycle(button == LB, cx),
                Left if matches!(self.selected, Some((Store::Epic, _))) => {
                    self.earlier_epic_key(cx)
                }
                X if self.thread.more || self.thread.error.is_some() => self.thread.retry(),
                _ => return,
            }
            cx.notify();
            return;
        }
        if button == Start
            && matches!(self.selected, Some((Store::Epic, _)))
            && !self.epic_controls_shown()
        {
            cx.notify();
            return;
        }
        if !self.pad.typing {
            match button {
                Left if matches!(self.selected, Some((Store::Epic, _))) => {
                    self.earlier_epic_key(cx)
                }
                Start if matches!(self.selected, Some((Store::Epic, _))) => {
                    if let Some(peer) = self.selected {
                        if self.epic.as_ref().is_some_and(epic::History::needs_filter) {
                            self.load_filtered_history(peer, cx);
                        } else {
                            self.load_epic_history(peer, cx);
                        }
                    }
                }
                Start => self.reaction_action(reactions::Action::Open, cx),
                B | Back => w.remove_window(),
                LB | RB => self.cycle(button == LB, cx),
                Up | Down | LT | RT => self.scroll_page(matches!(button, Up | LT)),
                A if self.selected.is_some() => {
                    self.clear_search();
                    self.pad.typing = true;
                }
                Y => {
                    if let Some(peer) = self.selected {
                        self.profile(peer, cx);
                    }
                }
                X => {
                    if let Some(peer) = self.selected {
                        if self
                            .owner
                            .read(cx)
                            .pending_message(peer)
                            .is_some_and(|p| p.error.is_some())
                        {
                            self.recover(peer, cx);
                        } else if self.thread.read_error {
                            self.thread.cancel_read();
                        } else if self.thread.error.is_some() {
                            self.thread.retry();
                        } else {
                            self.searching = true;
                            self.search.select_all();
                            self.search_step(0, cx);
                            self.pad.typing = true;
                        }
                    }
                }
                _ => {}
            }
        } else if let Some(peer) = self.selected {
            match button {
                Left | Right | Up | Down => self.pad.move_key(button),
                B | Back => {
                    if self.searching {
                        self.clear_search();
                    }
                    self.pad.typing = false;
                }
                LB => self.pad.latin = !self.pad.latin,
                RB => self.pad.upper = !self.pad.upper,
                X if self.searching => {
                    self.search.erase(false, false);
                    self.search_step(0, cx);
                }
                LT | RT if self.searching => {
                    self.search_step(if button == LT { -1 } else { 1 }, cx)
                }
                X | LT => {
                    if let Some(draft) = self.drafts.get_mut(&peer) {
                        draft.erase(false, button == LT);
                    }
                }
                RT => {
                    if let Some(draft) = self.drafts.get_mut(&peer) {
                        let ok = draft.replace("\n", 512);
                        self.hint = (!ok).then_some("В сообщении может быть до 512 знаков");
                    }
                }
                A | Y => {
                    let ch = if button == Y {
                        ' '
                    } else {
                        self.pad.letters().nth(self.pad.index).unwrap_or(' ')
                    };
                    if self.searching {
                        self.search.replace(&ch.to_string(), 64);
                        self.search_step(0, cx);
                    } else if let Some(draft) = self.drafts.get_mut(&peer) {
                        let ok = draft.replace(&ch.to_string(), 512);
                        self.hint = (!ok).then_some("В сообщении может быть до 512 знаков");
                    }
                }
                Start if self.searching => self.accept_search(cx),
                Start => {
                    self.pad.typing = false;
                    if peer.0 != Store::Epic {
                        self.submit(peer, cx);
                    } else if self.epic.as_ref().is_some_and(epic::History::ready) {
                        self.send_epic(peer, cx);
                    } else if !self.epic.as_ref().is_some_and(epic::History::pending) {
                        self.submit(peer, cx);
                    }
                }
            }
        }
        cx.notify();
    }

    pub(super) fn keyboard(&self, peer: Peer, width: f32, top: f32, height: f32) -> Div {
        let pitch = ((width - 30.) / COLUMNS as f32).min(55.);
        let row = pitch.clamp(36., 46.);
        let span = pitch * COLUMNS as f32;
        let total = row * 4. + 59.;
        let mut keys = rect(
            (width - span) / 2.,
            top + (height - total) / 2.,
            span,
            total,
        );
        for (i, ch) in self.pad.letters().enumerate() {
            let selected = i == self.pad.index;
            keys = keys.child(
                rect(
                    (i % COLUMNS) as f32 * pitch,
                    (i / COLUMNS) as f32 * row,
                    pitch - 4.,
                    row - 4.,
                )
                .bg(rgb(if selected { WHITE } else { 0x303030 }))
                .rounded(px(9.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(17.))
                .text_color(rgb(if selected { BG } else { WHITE }))
                .child(ch.to_string()),
            );
        }
        let lang = if self.pad.latin { "РУС" } else { "EN" };
        let submit = if self.searching {
            "Выбрать"
        } else if peer.0 == Store::Epic && self.epic.as_ref().is_some_and(epic::History::pending) {
            "Подождите"
        } else if peer.0 == Store::Epic && !self.epic.as_ref().is_some_and(epic::History::ready) {
            "Скопировать"
        } else {
            "Отправить"
        };
        use Button::*;
        let context = if self.searching {
            (RT, "Друг")
        } else {
            (RT, "Строка")
        };
        keys.child(
            rect(0., row * 4. + 4., span, 55.)
                .flex()
                .flex_col()
                .gap(px(4.))
                .items_center()
                .child(self.pad.tips(
                    span,
                    &[(A, "Ввод"), (X, "Стереть"), (Y, "Пробел"), (B, "Назад")],
                ))
                .child(
                    self.pad
                        .tips(span, &[(LB, lang), (RB, "Аа"), context, (Start, submit)]),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Button, Pad, COLUMNS, EN, KEYS, RU};

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn epic_start_requires_the_displayed_action_and_dialog(cx: &mut gpui::TestAppContext) {
        use super::{epic::History, runtime, Instant, Launcher, Store};
        use gpui::AppContext;
        let peer = (Store::Epic, 41);
        let owner = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.rt = runtime::Runtime::preview();
            app.rt.contacts[1].id = peer.1;
            app
        });
        owner.update(cx, |app, cx| app.open_messenger(peer.0, peer.1, cx));
        cx.run_until_parked();
        let handle = owner.read_with(cx, |app, _| app.rt.messenger.window.unwrap());
        handle
            .update(cx, |chat, w, cx| {
                assert_eq!(chat.selected, Some(peer));
                chat.remember_epic_controls();
                assert!(chat.epic_controls_shown());
                assert!(chat.earlier_epic_label(true).contains("фильтрами"));
                assert!(!chat.earlier_epic_label(false).contains("фильтрами"));
                // A stale header cannot confirm loading another filtered page.
                let mut stale = chat.pad.displayed.unwrap();
                stale.earlier = Some(true);
                chat.pad.displayed = Some(stale);
                assert!(!chat.epic_controls_shown());
                chat.remember_epic_controls();
                // A load response is not consent to run the new filtered action.
                chat.epic = Some(History::preview_filtered(&chat.thread));
                assert!(!chat.epic_controls_shown());
                chat.remember_epic_controls();
                assert!(chat.epic_controls_shown());

                chat.pad.typing = true;
                chat.drafts.get_mut(&peer).unwrap().text = "Черновик".into();
                chat.remember_epic_controls();
                // The on-screen keyboard still offers Copy. Do not send instead.
                chat.epic = Some(History::preview(&chat.thread));
                assert!(!chat.epic_controls_shown());
                chat.pad_input(Button::Start, w, cx);
                assert!(chat.pad.typing);
                assert_eq!(chat.drafts[&peer].text, "Черновик");
                chat.remember_epic_controls();
                assert!(chat.epic_controls_shown());
                chat.select(Some(peer), owner.read(cx));
                chat.pad.typing = true;
                chat.epic = Some(History::preview(&chat.thread));
                assert!(!chat.epic_controls_shown());
            })
            .unwrap();
    }

    #[test]
    fn keyboard_wraps_and_covers_both_alphabets() {
        assert_eq!(RU.chars().count(), KEYS);
        assert_eq!(EN.chars().count(), KEYS);
        let mut pad = Pad::default();
        pad.move_key(Button::Left);
        assert_eq!(pad.index, COLUMNS - 1);
        pad.move_key(Button::Up);
        assert_eq!(pad.index, KEYS - 1);
        pad.upper = true;
        assert!(pad.letters().any(|c| c == 'Ё'));
        pad.latin = true;
        assert!(pad.letters().any(|c| c == 'Z'));
    }
}
