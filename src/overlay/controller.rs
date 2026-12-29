//! Controller events are logical button edges from DASH's existing poller.
//! Keyboard and pointer users keep the same panel and the same draft.
use super::*;
use crate::gamepad::Button;
use crate::gamepad::Button::{Back, Down, Left, Right, Start, Up, A, B, LB, LT, RB, RT, X, Y};
use workspace::Win;
mod actions;
mod keyboard;
#[cfg(all(test, feature = "previews"))]
mod tests;
mod view;

#[derive(Default)]
pub(super) struct Pad {
    pub(super) sony: bool,
    pub(super) visible: bool,
    mouse: Option<Point<Pixels>>,
    menu: Option<actions::Menu>,
    moving: Option<(Win, Point<Pixels>)>,
    keyboard: keyboard::Keyboard,
    pub(super) about: ScrollHandle,
    pub(super) notes: ScrollHandle,
    pub(super) downloads: ScrollHandle,
    pub(super) time: ScrollHandle,
    #[cfg(feature = "previews")]
    previewed: bool,
}

impl Pad {
    pub(super) fn modal(&self) -> bool {
        self.menu.is_some() || self.keyboard.open() || self.moving.is_some()
    }

    pub(super) fn hide(&mut self) {
        self.visible = false;
        self.menu = None;
        self.moving = None;
        self.keyboard.close();
    }
}

fn key_event(name: &str) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: Keystroke {
            key: name.to_owned(),
            key_char: None,
            modifiers: Modifiers::default(),
        },
        is_held: false,
        prefer_character_input: false,
    }
}

fn direction(key: Button) -> Option<&'static str> {
    Some(match key {
        Up => "up",
        Down => "down",
        Left => "left",
        Right => "right",
        LT => "pageup",
        RT => "pagedown",
        _ => return None,
    })
}

impl Panel {
    pub(super) fn pad_keyboard_event(
        &mut self,
        e: &KeyDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.pad.visible {
            return false;
        }
        let was_modal = self.pad.modal();
        self.pad.hide();
        if was_modal {
            self.workspace.cancel_exit();
            self.notes.deleting = None;
        }
        cx.notify();
        // Dismissing a controller sheet must never also send, accept or delete.
        was_modal && matches!(e.keystroke.key.as_str(), "enter" | "escape")
    }

    pub(super) fn pad_pointer(&mut self, pos: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        if let Some(pos) = pos {
            if let Some(old) = self.pad.mouse {
                if f32::from(pos.x - old.x).abs() + f32::from(pos.y - old.y).abs() < 3. {
                    return;
                }
            }
            self.pad.mouse = Some(pos);
        }
        if self.pad.visible {
            if self.pad.modal() {
                self.workspace.cancel_exit();
                self.notes.deleting = None;
            }
            self.pad.hide();
            cx.notify();
        }
    }

    fn pad_window(&self) -> Option<Win> {
        if self.workspace.active {
            self.workspace.top()
        } else if self.album.open() {
            Some(Win::Photos)
        } else if self.reading.open {
            Some(Win::Guides)
        } else {
            Some(Win::from_tab(self.tab))
        }
    }

    fn pad_windows(&self, app: &Launcher) -> Vec<Win> {
        [
            Win::About,
            Win::Awards,
            Win::Guides,
            Win::Friends,
            Win::Notes,
            Win::Downloads,
            Win::Time,
            Win::Photos,
        ]
        .into_iter()
        .filter(|win| match win {
            Win::About => self.workspace.active,
            Win::Photos => self.album_owner(app).is_some(),
            Win::Guides => self.guide_app(app).is_some(),
            _ => true,
        })
        .collect()
    }

    fn pad_open(&mut self, win: Win, w: &mut Window, cx: &mut Context<Self>) {
        if !self.pad_windows(self.owner.read(cx)).contains(&win) {
            return;
        }
        if !self.workspace.active && self.chat.dialog.as_ref().is_some_and(|d| !d.can_switch()) {
            return;
        }
        if self.workspace.active {
            self.activate(&Intent::OpenWin(win), w, cx);
        } else if let Some(tab) = win.tab() {
            if self.pad_window() != Some(win) {
                self.activate(&Intent::Tab(tab), w, cx);
            }
        } else if win == Win::Guides {
            self.close_album(w, cx);
            self.chat.close();
            self.activate(&Intent::Guide(reading::Command::Open), w, cx);
        } else if win == Win::Photos {
            self.reading.close();
            self.chat.close();
            self.activate(&self.album.action(album::Command::Open), w, cx);
        }
        self.pad_select_first(w, cx);
    }

    fn pad_select_first(&mut self, w: &Window, cx: &mut Context<Self>) {
        if self.pad_window() == Some(Win::Friends)
            && self.chat.dialog.is_none()
            && self.friends.selected.is_none()
        {
            self.friend_key(&key_event("down"), w, cx);
        }
    }

    fn pad_cycle(&mut self, reverse: bool, w: &mut Window, cx: &mut Context<Self>) {
        let windows = self.pad_windows(self.owner.read(cx));
        if windows.is_empty() {
            return;
        }
        let next = match windows
            .iter()
            .position(|&win| Some(win) == self.pad_window())
        {
            Some(i) if reverse => (i + windows.len() - 1) % windows.len(),
            Some(i) => (i + 1) % windows.len(),
            None => 0,
        };
        self.pad_open(windows[next], w, cx);
    }

    fn window_origin(&self, win: Win, w: &Window) -> Point<Pixels> {
        let size = w.viewport_size();
        let r = self
            .workspace
            .peek_rect(win, size.width.into(), size.height.into());
        point(px(r.x), px(r.y))
    }

    fn move_window(&mut self, button: Button, w: &Window) {
        let Some((win, original)) = self.pad.moving else {
            return;
        };
        if self.pad_window() != Some(win) || !self.workspace.active {
            self.pad.moving = None;
            return;
        }
        let size = w.viewport_size();
        let (vw, vh) = (f32::from(size.width), f32::from(size.height));
        let start = self.window_origin(win, w);
        let mut end = start;
        match button {
            Up => end.y -= px(24.),
            Down => end.y += px(24.),
            Left => end.x -= px(24.),
            Right => end.x += px(24.),
            LT => end.x -= px(100.),
            RT => end.x += px(100.),
            B => {
                self.pad.moving = None;
                end = original;
            }
            _ => {
                self.pad.moving = None;
                return;
            }
        }
        self.workspace.start_drag(win, start, vw, vh);
        self.workspace.move_drag(end, vw, vh);
        self.workspace.end_drag();
    }

    fn pad_back(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let win = self.pad_window();
        match win {
            Some(Win::Friends) if self.chat.dialog.is_some() => {
                self.chat_key(&key_event("escape"), w, cx)
            }
            Some(Win::Friends)
                if self.friends.engaged()
                    && (!self.friends.editor.text.is_empty()
                        || self.friends.in_game
                        || self.friends.unread_only) =>
            {
                self.friends = friends::Directory::default();
                self.pad_select_first(w, cx);
            }
            Some(Win::Awards)
                if self.achievements.reading() || !self.achievements.editor.text.is_empty() =>
            {
                self.award_key(&key_event("escape"), w, cx);
            }
            Some(Win::Photos) => {
                self.album_key(&key_event("escape"), w, cx);
                if self.workspace.active && !self.album.open() {
                    self.workspace.close(Win::Photos);
                }
            }
            Some(Win::Guides) => self.activate(&Intent::Guide(reading::Command::Back), w, cx),
            Some(Win::Notes) if self.notes.deleting.is_some() => {
                self.activate(&Intent::CancelDelete, w, cx)
            }
            Some(win) if self.workspace.active => self.activate(&Intent::CloseWin(win), w, cx),
            _ => self.activate(&Intent::Resume, w, cx),
        }
    }

    pub(crate) fn pad_button(
        &mut self,
        button: Button,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.focus.is_focused(w)
            || self.session.game(self.owner.read(cx)).is_none()
            || self.workspace.closing_overlay.is_some()
            || (!cfg!(any(test, feature = "previews")) && !w.is_window_active())
        {
            return false;
        }
        self.pad.visible = true;
        self.pad.mouse = Some(w.mouse_position());
        cx.notify();
        if let Some(ticket) = self.workspace.confirm_exit.filter(|_| !self.pad.modal()) {
            // Switching input devices while the pointer prompt is open must
            // neither confirm exit nor send this button to the window below.
            if matches!(button, B | Start | Back) {
                self.activate(&Intent::CancelExit, w, cx);
            } else {
                self.pad_confirm_exit(ticket);
            }
        } else if self.pad.moving.is_some() {
            self.move_window(button, w);
        } else if self.pad.keyboard.open() {
            self.keyboard_button(button, w, cx);
        } else if self.pad.menu.is_some() {
            self.menu_button(button, w, cx);
        } else if self.owner.read(cx).incoming_alert().is_some() && matches!(button, Y | Back | A) {
            self.pad_actions(true, cx);
        } else if matches!(button, LB | RB) {
            self.pad_cycle(button == LB, w, cx);
        } else if button == Start {
            self.activate(&Intent::Resume, w, cx);
        } else if button == B {
            self.pad_back(w, cx);
        } else if button == Back || self.pad_window().is_none() {
            self.pad_actions(false, cx);
        } else if button == Y {
            self.pad_select_first(w, cx);
            self.pad_actions(true, cx);
        } else if button == A
            && self.pad_window() == Some(Win::Friends)
            && self.chat.dialog.is_none()
            && self.friends.selected.is_none()
        {
            self.pad_select_first(w, cx);
        } else {
            self.pad_content(button, w, cx);
        }
        true
    }

    fn pad_content(&mut self, button: Button, w: &mut Window, cx: &mut Context<Self>) {
        let Some(win) = self.pad_window() else { return };
        let direction = direction(button);
        match win {
            Win::Friends if self.chat.dialog.is_some() => {
                let d = self.chat.dialog.as_ref().unwrap();
                if d.call_prompt.is_some() || !d.invite.can_check() {
                    if button == A {
                        self.pad_actions(true, cx);
                    }
                } else if button == X && !d.draft.editor.text.trim().is_empty() {
                    self.pad_review_message(cx);
                } else if matches!(button, A | X) {
                    self.open_keyboard(cx);
                } else if let Some(name) = direction {
                    self.chat_key(&key_event(name), w, cx);
                }
            }
            Win::Friends => match button {
                X => self.open_keyboard(cx),
                Left => self.activate(&Intent::FriendsInGame(!self.friends.in_game), w, cx),
                Right => self.activate(&Intent::FriendsUnread(!self.friends.unread_only), w, cx),
                A => self.friend_key(&key_event("enter"), w, cx),
                _ => {
                    if let Some(name) = direction {
                        self.friend_key(&key_event(name), w, cx);
                    }
                }
            },
            Win::Awards => match button {
                Left | Right if !self.achievements.reading() => {
                    self.activate(&self.achievements.cycle_filter(button == Right), w, cx)
                }
                X if !self.achievements.reading() => self.open_keyboard(cx),
                _ => {
                    if let Some(name) = direction.or_else(|| (button == A).then_some("enter")) {
                        self.award_key(&key_event(name), w, cx);
                    }
                }
            },
            Win::Guides => {
                use reading::Command as Guide;
                if matches!(button, LT | RT) {
                    self.guide_key(
                        &key_event(if button == LT { "pageup" } else { "pagedown" }),
                        cx,
                    );
                    return;
                }
                let b = &self.reading;
                let command = match button {
                    Up => Guide::Move(-1),
                    Down => Guide::Move(1),
                    Left => Guide::Step(-1),
                    Right => Guide::Step(1),
                    A if b.error.is_some() => Guide::Retry,
                    A => Guide::Activate,
                    X if b.image.is_some() => Guide::Activate,
                    X if b.article.is_some() => Guide::Contents,
                    X => Guide::Language,
                    _ => return,
                };
                self.activate(&Intent::Guide(command), w, cx);
            }
            Win::Photos => {
                let name = match button {
                    X => {
                        let _ = self.capture_game_frame(w, cx);
                        return;
                    }
                    A => "enter",
                    LT if self.album.gallery.selected.is_some() => "left",
                    RT if self.album.gallery.selected.is_some() => "right",
                    _ => {
                        if let Some(name) = direction {
                            name
                        } else {
                            return;
                        }
                    }
                };
                self.album_key(&key_event(name), w, cx);
            }
            Win::Notes if button == X && !self.notes.editor.text.trim().is_empty() => {
                self.activate(&Intent::SaveNote, w, cx)
            }
            Win::Notes if matches!(button, A | X) => self.open_keyboard(cx),
            Win::Time if matches!(button, A | X) => self.activate(
                &Intent::Clock(if button == A {
                    clock::Command::ToggleTimer
                } else {
                    clock::Command::ToggleWatch
                }),
                w,
                cx,
            ),
            Win::Time if matches!(button, Left | Right) => {
                let time = clock::read(self.owner.read(cx), &self.session);
                if let Some(n) = clock::PRESETS.iter().position(|&p| p == time.minutes) {
                    let step = if button == Right {
                        1
                    } else {
                        clock::PRESETS.len() - 1
                    };
                    self.activate(
                        &Intent::Clock(clock::Command::Select(
                            clock::PRESETS[(n + step) % clock::PRESETS.len()],
                        )),
                        w,
                        cx,
                    );
                }
            }
            Win::About | Win::Downloads | Win::Time | Win::Notes => {
                if matches!(button, A | X) {
                    self.pad_actions(true, cx);
                } else if let Some(name) = direction {
                    let scroll = match win {
                        Win::Notes => &self.pad.notes,
                        Win::Downloads => &self.pad.downloads,
                        Win::Time => &self.pad.time,
                        _ => &self.pad.about,
                    };
                    reading::scroll_text(scroll, name);
                }
            }
        }
    }
}
