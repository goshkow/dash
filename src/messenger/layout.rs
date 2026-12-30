use super::invite::InviteLabel;
use super::*;
use crate::voice::State as CallState;
use std::ops::Range;
mod reaction_bar;

const CAPTION: f32 = 38.;
const HEAD: f32 = 112.;
const BOTTOM: f32 = 90.;
const SUBTLE: u32 = 0xb0b0b0;
const EDGE: u32 = 0x343434;
const MEDIUM: FontWeight = FontWeight::SEMIBOLD;
const STAR: u32 = 0xffd184;

struct ChatHint(&'static str);

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Recovery {
    pub(super) peer: u64,
    copied: bool,
    confirming: bool,
}

// A stale button must not act on a different profile, draft or confirmation.
#[derive(Clone, PartialEq, Eq)]
struct MissingDraft {
    profile: u64,
    account: (String, u64),
    state: Recovery,
    next: u64,
    text: String,
}

#[derive(Clone, Copy)]
enum RecoveryAction {
    Next,
    Copy,
    Delete,
}

impl Render for ChatHint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(13.))
            .py(px(9.))
            .rounded(px(9.))
            .bg(rgb(0x303030))
            .shadow_md()
            .child(text(self.0, 14., WHITE).font_weight(MEDIUM))
    }
}

fn text(value: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .text_size(px(size))
        .line_height(px((size * 1.4).ceil()))
        .text_color(rgb(color))
        .child(value.into())
}

fn line(x: f32, y: f32, width: f32, value: impl Into<SharedString>, size: f32, color: u32) -> Div {
    text(value, size, color)
        .absolute()
        .left(px(x))
        .top(px((y - size * 0.7).round()))
        .w(px(width.max(0.)))
        .truncate()
}

fn icon(name: &str, size: f32, color: u32) -> Svg {
    svg()
        .path(format!("icons/{name}.svg"))
        .size(px(size))
        .text_color(rgb(color))
}

pub(crate) fn headset(color: u32) -> Div {
    let ink = rgb(color);
    div()
        .relative()
        .size(px(18.))
        .flex_none()
        .child(
            rect(1., 0., 16., 12.)
                .rounded_t(px(8.))
                .border_t_2()
                .border_l_2()
                .border_r_2()
                .border_color(ink),
        )
        .child(rect(1., 8., 5., 7.).rounded(px(2.)).bg(ink))
        .child(rect(12., 8., 5., 6.).rounded(px(2.)).bg(ink))
        .child(
            rect(9., 12., 8., 6.)
                .rounded_br(px(5.))
                .border_b_2()
                .border_r_2()
                .border_color(ink),
        )
        .child(rect(7., 15., 5., 3.).rounded_full().bg(ink))
}

const INVITE_RADIUS: f32 = 16.;

fn invite_artwork(key: &'static str, w: f32, h: f32) -> Img {
    // GPUI's overflow clip is rectangular. Give the sprite its own concentric
    // arc inside the one-pixel stroke so bright art cannot bleed past the rim.
    art::invite_picture(key, (w - 2.).max(0.), (h - 2.).max(0.), INVITE_RADIUS - 1.)
        .absolute()
        .top(px(1.))
        .left(px(1.))
}

fn invite_banner(game: Option<&Game>, w: f32, h: f32) -> Div {
    let r = INVITE_RADIUS;
    // Both fades cover the full image so corners stay aligned at fractional DPI.
    let shade = |angle, start, end| {
        rect(0., 0., w, h).rounded(px(r)).bg(linear_gradient(
            angle,
            linear_color_stop(rgba(0x12171ff7), start),
            linear_color_stop(rgba(0x12171f00), end),
        ))
    };
    let mut banner = rect(0., 0., w, h)
        .relative()
        .flex_none()
        .rounded(px(r))
        .overflow_hidden()
        .bg(rgb(game.map_or(0x355778, |g| g.color)));
    if let Some(key) = game
        .map(|g| g.library_art(art::Kind::Small))
        .filter(|key| *key != "custom")
    {
        banner = banner.child(invite_artwork(key, w, h));
    }
    // Clip each layer to the same bounds. Painting the outside corners a
    // guessed chat color leaves squares on translucent and selected rows.
    banner
        .child(shade(90., 0.12, 0.93))
        .child(shade(0., 0.02, 0.74))
        .child(
            rect(0., 0., w, h)
                .rounded(px(r))
                .border_1()
                .border_color(rgba(0xffffff21)),
        )
}

// Shared compact card. Each host adds only the actions it can revalidate.
pub(crate) fn compact_invite(
    app: &Launcher,
    m: &ChatMessage,
    width: f32,
    scale: f32,
    stamp: Option<String>,
) -> Option<Div> {
    let invite = invite::Invite::parse(&m.message)?;
    let game = invite
        .app
        .and_then(|id| invite::matching_game(app, id))
        .map(|(_, game)| game);
    let s = scale;
    let inset = 16. * s;
    let w = width.floor();
    let h = 112. * s;
    let safe = w - 2. * inset;
    let (label, name) = if let Some(g) = game {
        (
            if m.from_local {
                "Приглашение отправлено"
            } else {
                invite.title()
            },
            g.title.as_str(),
        )
    } else {
        (
            if m.from_local {
                "Отправлено через Steam"
            } else {
                "Steam"
            },
            invite.title(),
        )
    };
    Some(
        invite_banner(game, w, h)
            .child(rect(inset, 15. * s, 17. * s, 17. * s).child(icon("steam", 17. * s, 0xd7e9ff)))
            .child(
                line(
                    inset + 24. * s,
                    24. * s,
                    safe - 24. * s,
                    label,
                    14. * s,
                    0xd7e9ff,
                )
                .font_weight(MEDIUM),
            )
            .child(
                line(inset, 56. * s, safe, name.to_owned(), 21. * s, WHITE)
                    .font_weight(FontWeight::BOLD),
            )
            .when_some(stamp, |d, stamp| {
                d.child(line(inset, 88. * s, safe, stamp, 13. * s, 0xd7e9ff))
            }),
    )
}

// Shared date separator and bubble shell for desktop messenger and overlay chat.
pub(crate) fn date_divider(date: jiff::civil::Date, today: jiff::civil::Date) -> Div {
    let value = if date == today {
        "Сегодня".to_owned()
    } else {
        date.strftime("%d.%m.%Y").to_string()
    };
    div()
        .flex()
        .w_full()
        .h(px(39.))
        .items_center()
        .justify_center()
        .child(text(value, 12., SUBTLE).font_weight(MEDIUM))
}

pub(crate) fn chat_bubble(
    body: impl IntoElement,
    bg_color: u32,
    max_w: impl Into<Length> + Clone,
    stamp: Option<(String, u32)>,
) -> Div {
    div()
        .max_w(max_w)
        .rounded(px(15.))
        .bg(rgb(bg_color))
        .px(px(14.))
        .py(px(8.))
        .child(body)
        .when_some(stamp, |d, (time, color)| {
            d.child(text(time, 12., color).mt(px(3.)).text_right())
        })
}

fn button(id: &'static str, x: f32, y: f32, width: f32, title: &'static str) -> Stateful<Div> {
    rect(x, y, width, 34.)
        .id(id)
        .rounded(px(11.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .bg(rgb(0x2d2d2d))
        .hover(|e| e.bg(rgb(0x404040)))
        .child(text(title, 13., WHITE).font_weight(MEDIUM))
}

// The game and the desktop window share one Messenger. Keep the rendered
// call ID on every action, independently of the current text recipient.
#[derive(Clone, Copy)]
struct CallHeader {
    id: u64,
    contact: usize,
    state: CallState,
    deafened: bool,
    speaking: bool,
}

impl CallHeader {
    fn status(self, short: bool) -> (String, u32) {
        match self.state {
            CallState::Starting => ("Подключение…".into(), 0xb7dcff),
            CallState::Calling => ("Вызов…".into(), 0xb7dcff),
            CallState::Live { since, muted } => {
                let elapsed = since.elapsed().as_secs();
                let (label, color) = if self.deafened {
                    ("Звук выключен", 0xffce88)
                } else if muted {
                    (if short { "Микр. выкл." } else { "Микрофон выключен" }, 0xffce88)
                } else {
                    ("На связи", 0x8ae6b3)
                };
                (format!("{:02}:{:02} · {label}", elapsed / 60, elapsed % 60), color)
            }
            CallState::Failed(_) | CallState::Ended => ("Звонок завершён".into(), SUBTLE),
        }
    }

    fn buttons(self, width: f32, cx: &Context<Messenger>) -> Div {
        let id = self.id;
        let live = matches!(self.state, CallState::Live { .. });
        let size = if width >= 188. { 38. } else { ((width - 16.) / 3.).floor() };
        let end = if live { (size + 8.) * 2. } else { 0. };
        let mut row = rect(0., 0., width, 34.).child(
            rect(end, 0., width - end, 34.)
                .id("end-steam-call")
                .role(Role::Button)
                .aria_label("Завершить звонок")
                .rounded(px(11.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(7.))
                .cursor_pointer()
                .bg(rgb(0xb23946))
                .hover(|d| d.bg(rgb(0xce4753)))
                .tooltip(|_, cx| cx.new(|_| ChatHint("Завершить звонок")).into())
                .when(!(96.0..116.0).contains(&(width - end)), |d| {
                    d.child(icon("phone-end", 19., WHITE))
                })
                .when(width - end >= 96., |d| {
                    d.child(text("Завершить", 13., WHITE).font_weight(MEDIUM))
                })
                .on_click(cx.listener(move |me, _, _, cx| {
                    me.apply_overlay_control(id, None, cx);
                })),
        );
        if let CallState::Live { muted, .. } = self.state {
            let deafened = self.deafened;
            let mic_hint = if deafened {
                "Сначала включите звук в наушниках"
            } else if muted {
                "Включить микрофон"
            } else {
                "Выключить микрофон"
            };
            let sound_hint = if deafened {
                "Включить звук"
            } else {
                "Выключить звук и микрофон"
            };
            let control = |key: &'static str, x: f32, symbol: &str, off: bool, hint: &'static str| {
                rect(x, 0., size, 34.)
                    .id(key)
                    .role(Role::Button)
                    .aria_label(hint)
                    .rounded(px(11.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(if off { 0x604525 } else { 0x333a42 }))
                    .tooltip(move |_, cx| cx.new(|_| ChatHint(hint)).into())
                    .child(icon(symbol, 19., if off { 0xffce88 } else { WHITE }))
            };
            let mic = control(
                "mute-steam-call",
                0.,
                if muted || deafened { "mic-off" } else { "mic" },
                muted || deafened,
                mic_hint,
            );
            row = row
                .child(if deafened {
                    mic.opacity(0.55)
                } else {
                    mic.cursor_pointer()
                        .hover(|d| d.bg(rgb(0x48515b)))
                        .on_click(cx.listener(move |me, _, _, cx| {
                            me.apply_overlay_control(id, Some(!muted), cx);
                        }))
                })
                .child(
                    control(
                        "deafen-steam-call",
                        size + 8.,
                        if deafened { "headphones-off" } else { "headphones" },
                        deafened,
                        sound_hint,
                    )
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(0x48515b)))
                    .on_click(cx.listener(move |me, _, _, cx| {
                        me.apply_deafen(id, !deafened, cx);
                    })),
                );
        }
        row
    }
}

fn titlebar(width: f32) -> Div {
    let mut bar = rect(0., 0., width, CAPTION).child(
        rect(0., 0., width - 126., CAPTION)
            .window_control_area(WindowControlArea::Drag)
            .child(
                rect(20., 12., 66., 16.).child(
                    svg()
                        .path("dash-srez.svg")
                        .w(px(66.))
                        .h(px(16.))
                        .text_color(rgb(WHITE)),
                ),
            ),
    );
    for (i, (name, area)) in [
        ("min", WindowControlArea::Min),
        ("max", WindowControlArea::Max),
        ("x", WindowControlArea::Close),
    ]
    .into_iter()
    .enumerate()
    {
        let close = name == "x";
        bar = bar.child(
            rect(width - 126. + i as f32 * 42., 0., 42., CAPTION)
                .id(("messenger-caption", i))
                .occlude()
                .window_control_area(area)
                .flex()
                .items_center()
                .justify_center()
                .hover(move |d| d.bg(rgb(if close { 0xd83642 } else { 0x353535 })))
                .when(close, |d| {
                    d.on_click(|_, w, cx| {
                        cx.stop_propagation();
                        w.remove_window();
                    })
                })
                .child(icon(name, 16., 0xd4d4d4)),
        );
    }
    bar
}

impl Messenger {
    fn invite_card(
        &self,
        invite: invite::Invite,
        row: &ChatMessage,
        peer: Peer,
        width: f32,
        shortcut: bool,
        cx: &Context<Self>,
    ) -> Div {
        let app = self.owner.read(cx);
        let known = self.library_invite(app, row, invite);
        let game = known.map(|(i, _)| &app.games[i]);
        let action = known.filter(|_| !row.from_local).map(|(_, target)| target);
        if shortcut {
            self.thread.visible_invite.set(action);
        }
        let w = width.min(466.).floor();
        let compact = w < 420.;
        let inset = if compact { 15. } else { 18. };
        let reactions = self
            .thread
            .reactions
            .groups((row.timestamp, row.ordinal))
            .take(3)
            .count();
        let mut h = match (action.is_some(), compact) {
            (true, false) => 146.,
            (true, true) => 134.,
            (false, _) => 102.,
        };
        // The reaction bar can hold three pills, a picker and the timestamp.
        // Give it a separate line only when it would run into the action.
        let action_y = h - inset - 36.;
        if action.is_some() && (reactions >= 2 || (compact && reactions == 1)) {
            h += 28.;
        }
        let name = app
            .peer_index(peer)
            .map(|i| app.rt.contacts[i].name.as_str());
        let caption = match (game, row.from_local, name) {
            (None, false, Some(name)) => format!("От {name}"),
            (None, _, _) => "Steam".into(),
            (_, true, _) => "Вы отправили приглашение".into(),
            (_, false, Some(name)) if invite.remote => format!("{name} приглашает в Remote Play"),
            (_, false, Some(name)) => format!("{name} приглашает в игру"),
            _ => invite.title().to_owned(),
        };
        let title = game.map_or_else(|| invite.title().to_owned(), |g| g.title.clone());
        let size = if title.chars().count() > 22 {
            20.
        } else if compact {
            23.
        } else {
            26.
        };
        let card = invite_banner(game, w, h)
            .child(rect(inset, inset, 18., 18.).child(icon("steam", 18., 0xd7e9ff)))
            .child(
                line(
                    inset + 25.,
                    inset + 9.,
                    w - 2. * inset - 25.,
                    caption,
                    13.,
                    0xd7e9ff,
                )
                .font_weight(MEDIUM),
            )
            .child(
                line(inset, inset + 40., w - 2. * inset, title, size, WHITE)
                    .font_weight(FontWeight::BOLD),
            );
        let Some(target) = action else {
            return card;
        };
        let label = self.invite_caption(app, target);
        let button = div()
            .id(format!("invite-game-{}-{}", row.timestamp, row.ordinal))
            .role(Role::Button)
            .aria_label(label)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .px(px(if compact { 12. } else { 15. }))
            .h(px(36.))
            .rounded(px(10.))
            .cursor_pointer()
            .bg(rgb(WHITE))
            .hover(|d| d.bg(rgb(0xdce9f6)))
            .child(icon("play", 14., BG))
            .child(
                text(label, if compact { 13. } else { 14. }, BG)
                    .font_weight(MEDIUM)
                    .whitespace_nowrap(),
            )
            .on_click(self.chat_click(peer, cx, move |me, _, cx| {
                me.open_invite(target, cx);
            }));
        card.child(
            rect(inset, action_y, w - 2. * inset, 36.)
                .flex()
                .items_center()
                .gap(px(12.))
                .child(button)
                .when(shortcut && reactions == 0 && !compact, |bar| {
                    bar.child(text("Ctrl + G", 12., 0xd7e0eb))
                }),
        )
    }

    fn contact(&self, app: &Launcher, i: usize, width: f32, cx: &Context<Self>) -> Div {
        let f = &app.rt.contacts[i];
        let peer = app.peer(i);
        let unread = app.rt.messenger.unread(peer.0, peer.1);
        let active = Some(peer) == self.selected;
        let highlighted = self.searching && self.highlight == Some(peer);
        let (detail, color) = if self.epic_posting(peer) {
            ("Отправляем…".to_owned(), SUBTLE)
        } else if self.epic_unconfirmed(peer) {
            ("Проверьте отправку".to_owned(), 0xf6c48d)
        } else if let Some(item) = app.pending_message(peer) {
            if item.error.is_some() {
                ("Не отправлено".to_owned(), 0xf6c48d)
            } else {
                ("Отправляем…".to_owned(), SUBTLE)
            }
        } else if app.peer_typing(peer) {
            ("Печатает…".to_owned(), 0x9bd5ff)
        } else if self.drafts.get(&peer).is_some_and(|d| !d.text.is_empty()) && !active {
            ("Черновик".to_string(), 0xf6c48d)
        } else if let Some(last) = self.epic_roster_row(app, peer) {
            // Epic text is plain text, never an actionable Steam invite.
            let prefix = if last.sent { "Вы · " } else { "" };
            let body = last
                .text
                .chars()
                .take(80)
                .collect::<String>()
                .replace(['\r', '\n'], " ");
            (format!("{prefix}{body}"), SUBTLE)
        } else if let Some(last) = app.history(peer).last() {
            let prefix = if last.from_local { "Вы · " } else { "" };
            (
                format!(
                    "{prefix}{}",
                    invite::Invite::parse(&last.message)
                        .map(|invite| invite.label())
                        .as_deref()
                        .unwrap_or(&last.message)
                        .chars()
                        .take(80)
                        .collect::<String>()
                        .replace(['\r', '\n'], " ")
                ),
                SUBTLE,
            )
        } else {
            app.contact_status(i)
        };
        let end = if unread == 0 {
            width - 12.
        } else {
            width - 44.
        };
        let last = self.roster_activity(app, peer);
        let time = (last != 0 && unread == 0 && width > 200.)
            .then(|| {
                let zone = jiff::tz::TimeZone::system();
                let date = jiff::Timestamp::from_second(last.try_into().ok()?)
                    .ok()?
                    .to_zoned(zone.clone());
                let today = jiff::Timestamp::now().to_zoned(zone).date();
                Some(
                    if date.date() == today {
                        date.strftime("%H:%M")
                    } else {
                        date.strftime("%d.%m")
                    }
                    .to_string(),
                )
            })
            .flatten();
        let muted = app.friend_muted(i);
        let name_w =
            end - 61. - if time.is_some() { 45. } else { 0. } - if muted { 19. } else { 0. };
        div().relative().w_full().h(px(66.)).child(
            rect(0., 1., width, 62.)
                .id(format!("conversation-{}-{}", peer.0.icon(), peer.1))
                .cursor_pointer()
                .rounded(px(14.))
                .when(active, |d| d.bg(rgb(0x343434)))
                .when(highlighted, |d| d.bg(rgb(0x344962)))
                .when(!active && !highlighted, |d| {
                    d.hover(|e| e.bg(rgb(0x282828)))
                })
                .on_click(cx.listener(move |me, _, _, cx| me.choose(peer, cx)))
                .child(rect(10., 11., 40., 40.).child(app.avatar(i, 40., true)))
                .when(app.friend_starred(i), |d| {
                    // Opposite the presence dot. Leave the timestamp, unread
                    // count and full name column available on narrow windows.
                    d.child(
                        rect(6., 7., 18., 18.)
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(rgb(0x302a20))
                            .child(icon("star_on", 13., STAR)),
                    )
                })
                .child(line(61., 20., name_w, app.friend_label(i), 15., WHITE).font_weight(MEDIUM))
                .when(muted, |d| {
                    // Keep the unread number, timestamp and presence dot intact.
                    d.role(Role::Button)
                        .aria_label(format!(
                            "{} · {} · Уведомления отключены · Непрочитанных сообщений: {unread}",
                            app.friend_label(i),
                            peer.0.label(),
                        ))
                        .child(
                            rect(61. + name_w + 3., 13., 14., 14.)
                                .child(icon("bell-off", 14., SUBTLE)),
                        )
                })
                .when_some(time, |d, t| {
                    d.child(line(end - 36., 20., 39., t, 12., SUBTLE))
                })
                .child(rect(61., 35., 14., 14.).child(icon(f.store.icon(), 14., 0xcacaca)))
                .child(line(80., 42., end - 80., detail, 13., color))
                .when(unread > 0, |d| {
                    d.child(
                        rect(width - 39., 19., 30., 23.)
                            .rounded_full()
                            .bg(rgb(WHITE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                text(
                                    if unread > 99 {
                                        "99+".into()
                                    } else {
                                        unread.to_string()
                                    },
                                    12.,
                                    BG,
                                )
                                .font_weight(MEDIUM),
                            ),
                    )
                }),
        )
    }

    fn call_banner(&self, app: &Launcher, call: CallHeader, width: f32, cx: &Context<Self>) -> Div {
        let id = call.id;
        let peer = app.peer(call.contact);
        let name = app.friend_label(call.contact);
        let (status, color) = call.status(true);
        let phone_color = if call.speaking { 0x68e49e } else { color };
        rect(10., 142., width, 92.)
            .rounded(px(13.))
            .bg(rgb(0x212e2e))
            .child(
                rect(4., 4., width - 8., 44.)
                    .id("return-steam-call")
                    .role(Role::Button)
                    .aria_label(format!("Вернуться к звонку · {name}"))
                    .rounded(px(10.))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(0x2e4140)))
                    .tooltip(|_, cx| cx.new(|_| ChatHint("Вернуться к звонку")).into())
                    .child(rect(7., 13., 18., 18.).child(icon("phone", 18., phone_color)))
                    .child(line(33., 12., width - 48., name, 14., WHITE).font_weight(MEDIUM))
                    .child(line(33., 32., width - 48., status, 12., color))
                    .on_click(cx.listener(move |me, _, _, cx| {
                        if me
                            .overlay_call_snapshot(me.owner.read(cx))
                            .is_some_and(|(current, _, _)| current == id)
                        {
                            me.choose(peer, cx);
                        }
                    })),
            )
            .child(call.buttons(width - 16., cx).left(px(8.)).top(px(50.)))
    }

    fn missing_draft(&self, app: &Launcher) -> Option<MissingDraft> {
        let rt = &app.rt;
        if rt.epic_live
            || rt.egs.id.is_empty()
            || rt.egs.session.is_none()
            || rt.profile_key == 0
            || rt.profile_key != rt.selected_profile_key()
            || rt.login.active()
            || app.changing_profile()
            || self.accounts.changed(app, Store::Epic)
        {
            return None;
        }
        let mut ids = self
            .drafts
            .iter()
            .filter_map(|(&peer, draft)| {
                (peer.0 == Store::Epic
                    && peer.1 != 0
                    && !draft.text.trim().is_empty()
                    && !self.epic_posting(peer)
                    && app.peer_index(peer).is_none())
                .then_some(peer.1)
            })
            .collect::<Vec<_>>();
        ids.sort_unstable();
        let first = *ids.first()?;
        let index = ids.binary_search(&self.recovery.peer).unwrap_or(0);
        let peer = ids[index];
        let state = if self.recovery.peer == peer {
            self.recovery
        } else {
            Recovery {
                peer,
                ..Default::default()
            }
        };
        Some(MissingDraft {
            profile: rt.profile_key,
            account: self.accounts.epic.clone(),
            state,
            next: ids.get(index + 1).copied().unwrap_or(first),
            text: self.drafts[&(Store::Epic, peer)].text.clone(),
        })
    }

    fn recover_missing(
        &mut self,
        shown: &MissingDraft,
        action: RecoveryAction,
        cx: &mut Context<Self>,
    ) {
        if self.missing_draft(self.owner.read(cx)).as_ref() != Some(shown) {
            return;
        }
        let peer = shown.state.peer;
        self.recovery = match action {
            RecoveryAction::Next => Recovery {
                peer: shown.next,
                ..Default::default()
            },
            RecoveryAction::Copy => {
                cx.write_to_clipboard(ClipboardItem::new_string(shown.text.clone()));
                Recovery {
                    peer,
                    copied: true,
                    confirming: false,
                }
            }
            RecoveryAction::Delete if shown.state.confirming => {
                self.drafts.remove(&(Store::Epic, peer));
                Default::default()
            }
            RecoveryAction::Delete => Recovery {
                confirming: true,
                ..shown.state
            },
        };
        cx.notify();
    }

    fn recovery_card(&self, draft: MissingDraft, y: f32, width: f32, cx: &Context<Self>) -> Div {
        use RecoveryAction::*;
        let click = |action| {
            let shown = draft.clone();
            cx.listener(move |me, event: &ClickEvent, _, cx| {
                if event.click_count() == 1 {
                    me.recover_missing(&shown, action, cx);
                }
            })
        };
        let copy = if draft.state.copied {
            "Скопировано"
        } else {
            "Скопировать"
        };
        let delete = if draft.state.confirming {
            "Точно?"
        } else {
            "Удалить"
        };
        let preview = draft.text.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut card = rect(10., y, width, 90.)
            .rounded(px(13.))
            .bg(rgb(0x282a2f))
            .child(rect(11., 9., 16., 16.).child(icon("epic", 16., WHITE)))
            .child(line(32., 17., width - 62., "Черновик без контакта", 11., SUBTLE))
            .child(line(11., 39., width - 22., preview, 13., WHITE));
        if draft.next != draft.state.peer {
            card = card.child(
                rect(width - 29., 4., 25., 26.)
                    .id("next-missing-draft")
                    .role(Role::Button)
                    .aria_label("Следующий черновик")
                    .cursor_pointer()
                    .rounded(px(7.))
                    .hover(|d| d.bg(rgb(0x404040)))
                    .child(rect(5., 5., 16., 16.).child(icon("right", 16., WHITE)))
                    .on_click(click(Next)),
            );
        }
        for (id, x, span, title, action, color) in [
            ("copy-missing-draft", 8., width - 88., copy, Copy, WHITE),
            (
                "delete-missing-draft",
                width - 74.,
                66.,
                delete,
                Delete,
                0xffb3ad,
            ),
        ] {
            card = card.child(
                rect(x, 54., span, 28.)
                    .id(id)
                    .role(Role::Button)
                    .aria_label(title)
                    .cursor_pointer()
                    .rounded(px(8.))
                    .bg(rgb(0x373a41))
                    .hover(|d| d.bg(rgb(0x494d56)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(text(title, 12., color))
                    .on_click(click(action)),
            );
        }
        card
    }

    fn sidebar(
        &self,
        app: &Launcher,
        side: f32,
        height: f32,
        ongoing: Option<CallHeader>,
        cx: &Context<Self>,
    ) -> Div {
        let rows = self.roster(app);
        let count = rows.len();
        let width = side - 20.;
        let filled = !self.search.text.is_empty();
        if self.reveal {
            let target = self.highlight.filter(|_| self.searching).or(self.selected);
            if let Some(position) = rows.iter().position(|&i| target == Some(app.peer(i))) {
                self.list.scroll_to_item(position, ScrollStrategy::Nearest);
            }
        }
        let mut panel = rect(0., 0., side, height)
            .bg(rgb(0x1d1d1d))
            .border_r_1()
            .border_color(rgb(0x2a2a2a))
            .child(line(19., 65., side - 35., "Сообщения", 23., WHITE).font_weight(MEDIUM))
            .when(self.index_error, |d| {
                d.child(
                    rect(side - 46., 48., 32., 32.)
                        .id("refresh-message-list")
                        .rounded_full()
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(|item| item.bg(rgb(0x404040)))
                        .child(icon("history", 18., 0xf6c48d))
                        .on_click(cx.listener(|me, _, _, cx| {
                            me.indexed = None;
                            me.owner.update(cx, |app, cx| {
                                app.rt.messenger.preload = None;
                                app.preload_chats(cx);
                            });
                            cx.notify();
                        })),
                )
            })
            .child(
                rect(14., 92., side - 28., 39.)
                    .id("messenger-search")
                    .rounded(px(12.))
                    .bg(rgb(0x292929))
                    .border_1()
                    .border_color(rgb(if self.searching { 0x707070 } else { EDGE }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|me, e, w, cx| me.start_edit(true, e, w, cx)),
                    )
                    .child(rect(11., 10., 17., 17.).child(icon("search", 17., SUBTLE)))
                    .child(
                        rect(36., 6., side - if filled { 104. } else { 78. }, 25.)
                            .child(self.search.field("Найти друга", self.searching, 14.)),
                    )
                    .when(filled, |d| {
                        d.child(
                            rect(side - 61., 5., 27., 27.)
                                .id("clear-messenger-search")
                                .rounded_full()
                                .cursor_pointer()
                                .flex()
                                .justify_center()
                                .items_center()
                                .hover(|e| e.bg(rgb(0x414141)))
                                .child(icon("x", 14., WHITE))
                                .on_click(cx.listener(|me, _, _, cx| {
                                    me.clear_search();
                                    cx.notify();
                                })),
                        )
                    }),
            );
        let mut list_top = 142.;
        if let Some(call) = ongoing {
            panel = panel.child(self.call_banner(app, call, width, cx));
            list_top += 100.;
        }
        if let Some(draft) = self.missing_draft(app) {
            panel = panel.child(self.recovery_card(draft, list_top, width, cx));
            list_top += 98.;
        }
        if count == 0 {
            panel = panel.child(line(
                19.,
                list_top + 22.,
                side - 34.,
                if filled {
                    "Никого не нашли"
                } else {
                    "Нет доступных друзей"
                },
                14.,
                SUBTLE,
            ));
        } else {
            let items = uniform_list(
                "chats",
                count,
                cx.processor(move |me, range: Range<usize>, _, cx| {
                    let app = me.owner.read(cx);
                    range
                        .filter_map(|pos| {
                            let i = *rows.get(pos)?;
                            app.rt.contacts.get(i)?;
                            Some(me.contact(app, i, width, cx))
                        })
                        .collect()
                }),
            )
            .track_scroll(&self.list)
            .size_full();
            panel = panel.child(
                rect(10., list_top, width, height - list_top - 9.)
                    .overflow_hidden()
                    .child(items),
            );
        }
        panel
    }

    // A click can complete after the contact changed, including a reconnect to
    // a different account with the same friend. Bind it to the rendered view.
    fn chat_click(
        &self,
        peer: Peer,
        cx: &Context<Self>,
        action: impl Fn(&mut Self, Peer, &mut Context<Self>) + 'static,
    ) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
        let revision = self.revision;
        let view = cx.weak_entity();
        move |_, _, app| {
            let _ = view.update(app, |me, cx| {
                if me.revision == revision
                    && me.selected == Some(peer)
                    && !me.closing_panel()
                    && !me.accounts.changed(me.owner.read(cx), peer.0)
                {
                    action(me, peer, cx);
                }
            });
        }
    }

    fn heading(&self, app: &Launcher, i: usize, width: f32, cx: &Context<Self>) -> Div {
        let friend = &app.rt.contacts[i];
        let peer = app.peer(i);
        let voice = self.voice_friend(app, peer).is_some();
        let searchable = self.can_find();
        let compact = width < 595.;
        let voice_w = if compact { 38. } else { 142. };
        let voice_x = width - 116. - voice_w;
        let copy_x = width - 152.;
        let find_x = if voice {
            voice_x - 44.
        } else if searchable && peer.0 == Store::Epic {
            copy_x - 44.
        } else {
            copy_x
        };
        let star = app.friend_star_action(i);
        let notifications = app.friend_mute_action(i);
        let star_x = find_x - 44.;
        let next = if star.is_some() { star_x } else { find_x };
        let bell_x = next - 44.;
        let end = if notifications.is_some() {
            bell_x
        } else {
            next
        } - 14.;
        // At minimum window width the roster already shows the avatar.
        // Give that space to the name and presence, leaving actions anchored.
        let show_photo = width >= 490.;
        let left = if show_photo { 79. } else { 19. };
        let status_w = end - left - 22.;
        let (status, color) = if app.peer_typing(peer) {
            ("Печатает…".to_owned(), 0x9bd5ff)
        } else {
            app.contact_status(i)
        };
        let mut heading = rect(0., CAPTION, width, HEAD - CAPTION)
            .border_b_1()
            .border_color(rgb(0x2b2b2b))
            .when(show_photo, |d| {
                d.child(rect(19., 11., 46., 46.).child(app.avatar(i, 46., true)))
            })
            .child(line(left, 21., end - left, app.friend_label(i), 18., WHITE).font_weight(MEDIUM))
            .child(rect(left, 39., 16., 16.).child(icon(peer.0.icon(), 16., 0xcccccc)))
            .child(line(
                left + 22.,
                47.,
                status_w,
                if status_w < 130. {
                    status
                } else {
                    format!("{} · {status}", peer.0.label())
                },
                13.,
                color,
            ));
        for (control, x, favorite) in [(notifications, bell_x, false), (star, star_x, true)] {
            let Some(action) = control else { continue };
            let (symbol, ink, hint) = if !favorite {
                let (symbol, hint) = app.notification_icon(i);
                (symbol, WHITE, hint)
            } else if app.friend_starred(i) {
                ("star_on", STAR, "Убрать из избранного DASH")
            } else {
                ("star", WHITE, "Добавить в избранное DASH")
            };
            let toggle = self.chat_click(peer, cx, move |me, _, cx| {
                let changed = me.owner.update(cx, |app, cx| {
                    let before = app.friend_stars_version();
                    app.social_action(action, cx);
                    app.friend_stars_version() != before
                });
                if changed {
                    // Only the roster may scroll; never reselect the
                    // conversation or reset a draft, search or history.
                    if favorite {
                        me.reveal = true;
                    }
                    cx.notify();
                }
            });
            let key = if favorite { "star" } else { "notify" };
            heading = heading.child(
                rect(x, 16., 36., 34.)
                    .id(format!(
                        "chat-{key}-{}-{}-{}-{}",
                        peer.0.icon(),
                        peer.1,
                        self.revision,
                        app.friend_stars_version()
                    ))
                    .role(Role::Button)
                    .aria_label(format!("{hint} · {}", friend.name))
                    .rounded(px(11.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(0x2d2d2d))
                    .hover(|d| d.bg(rgb(0x404040)))
                    .tooltip(move |_, cx| cx.new(|_| ChatHint(hint)).into())
                    .child(icon(symbol, 19., ink))
                    .on_click(move |event, w, cx| {
                        if event.click_count() == 1 {
                            toggle(event, w, cx);
                        }
                    }),
            );
        }
        heading
            .when(searchable, |d| {
                let active = self.find.is_some();
                d.child(
                    rect(find_x, 16., 36., 34.)
                        .id("chat-find")
                        .rounded(px(11.))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(rgb(if active { 0x29435e } else { 0x2d2d2d }))
                        .hover(|d| d.bg(rgb(0x404040)))
                        .child(icon("search", 17., if active { 0xc3e6ff } else { WHITE }))
                        .on_click(self.chat_click(peer, cx, |me, _, cx| {
                            if me.find.is_some() {
                                me.close_find();
                            } else {
                                me.begin_find();
                            }
                            cx.notify();
                        })),
                )
            })
            .when(peer.0 == Store::Epic, |d| {
                d.child(
                    rect(copy_x, 16., 38., 34.)
                        .id("copy-epic-name")
                        .rounded(px(11.))
                        .cursor_pointer()
                        .flex()
                        .justify_center()
                        .items_center()
                        .bg(rgb(0x2d2d2d))
                        .hover(|d| d.bg(rgb(0x404040)))
                        .child(
                            rect(11., 8., 11., 13.)
                                .rounded(px(3.))
                                .border_1()
                                .border_color(rgb(SUBTLE)),
                        )
                        .child(
                            rect(15., 12., 11., 13.)
                                .rounded(px(3.))
                                .border_1()
                                .border_color(rgb(WHITE))
                                .bg(rgb(0x2d2d2d)),
                        )
                        .on_click(self.chat_click(peer, cx, |me, peer, cx| {
                            let app = me.owner.read(cx);
                            if let Some(i) = app.peer_index(peer) {
                                let name = app.rt.contacts[i].name.clone();
                                cx.write_to_clipboard(ClipboardItem::new_string(name));
                                me.hint = Some("Имя скопировано");
                                cx.notify();
                            }
                        })),
                )
            })
            .when(voice, |d| {
                let active = self.voice.is_some();
                let color = if active { 0xc3e6ff } else { WHITE };
                d.child(
                    rect(voice_x, 16., voice_w, 34.)
                        .id("chat-voice")
                        .rounded(px(11.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(8.))
                        .cursor_pointer()
                        .bg(rgb(if active { 0x29435e } else { 0x2d2d2d }))
                        .hover(|d| d.bg(rgb(0x404040)))
                        .child(headset(color))
                        .when(!compact, |d| {
                            d.child(text("Голосовой чат", 13., color).font_weight(MEDIUM))
                        })
                        .on_click(self.chat_click(peer, cx, Self::show_voice)),
                )
            })
            .child(
                button("chat-profile", width - 108., 16., 90., "Профиль")
                    .on_click(self.chat_click(peer, cx, Self::profile)),
            )
    }

    fn call_heading(
        &self,
        app: &Launcher,
        call: CallHeader,
        width: f32,
        cx: &Context<Self>,
    ) -> Div {
        let compact = width < 545.;
        let (status, color) = call.status(compact);
        let controls = if matches!(call.state, CallState::Live { .. }) {
            if compact { 188. } else { 216. }
        } else {
            124.
        };
        let left = if compact { 61. } else { 78. };
        let avatar = if compact { 36. } else { 46. };
        let start = width - controls - 16.;
        let span = start - left - 8.;
        rect(0., CAPTION, width, HEAD - CAPTION)
            .bg(rgb(0x1b2025))
            .border_b_1()
            .border_color(rgb(0x343b42))
            .child(
                rect(left - avatar - 11., (68. - avatar) / 2., avatar, avatar)
                    .child(app.avatar(call.contact, avatar, false))
                    .when(call.speaking, |d| {
                        d.child(
                            rect(-3., -3., avatar + 6., avatar + 6.)
                                .rounded_full()
                                .border_2()
                                .border_color(rgb(0x68e49e)),
                        )
                    }),
            )
            .child(
                line(left, 22., span, app.friend_label(call.contact), 17., WHITE)
                    .font_weight(MEDIUM),
            )
            .child(line(left, 46., span, status, 13., color))
            .child(call.buttons(controls, cx).left(px(start)).top(px(17.)))
    }

    fn voice_panel(
        &self,
        app: &Launcher,
        panel: VoicePanel,
        i: usize,
        width: f32,
        height: f32,
        cx: &Context<Self>,
    ) -> Div {
        let peer = panel.peer;
        let span = (width - 36.).min(376.);
        let copy = if panel.copied {
            "Имя скопировано"
        } else {
            "Скопировать имя"
        };
        let opacity = self.panel_motion.opacity();
        let top = HEAD - CAPTION - 10. - (1. - opacity) * 9.;
        let (title, action, error) = match panel.outcome {
            None => ("Звонок в Steam", "Позвонить в DASH", None),
            Some(Ok(())) => ("Звонок завершён", "Позвонить снова", None),
            Some(Err(error)) => ("Не удалось позвонить", "Повторить звонок", Some(error)),
        };
        let extra = if error.is_some() { 45. } else { 0. };
        let confirm = self.chat_click(peer, cx, move |me, peer, cx| {
            if me.voice.is_some_and(|shown| shown.outcome == panel.outcome) {
                me.start_call(peer, cx);
            }
        });
        let card = rect(width - span - 18., top, span, 258. + extra)
            .occlude()
            .rounded(px(18.))
            .bg(rgb(0x26272b))
            .border_1()
            .border_color(rgb(0x494b51))
            .child(rect(18., 16., 20., 20.).child(icon("steam", 20., 0xb7dcff)))
            .child(line(47., 26., span - 97., title, 17., WHITE).font_weight(MEDIUM))
            .when(panel.outcome.is_none(), |d| {
                d.child(
                    rect(184., 16., 45., 20.)
                        .rounded(px(7.))
                        .bg(rgb(0x334557))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(text("БЕТА", 11., 0xc3e6ff).font_weight(MEDIUM)),
                )
            })
            .child(
                rect(span - 44., 10., 32., 32.)
                    .id("close-chat-voice")
                    .rounded(px(10.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|d| d.bg(rgb(0x404040)))
                    .child(icon("x", 16., SUBTLE))
                    .on_click(self.chat_click(peer, cx, Self::dismiss_voice)),
            )
            .child(rect(18., 52., 36., 36.).child(app.avatar(i, 36., false)))
            .child(
                line(
                    64.,
                    70.,
                    span - 232.,
                    app.rt.contacts[i].name.clone(),
                    15.,
                    WHITE,
                )
                .font_weight(MEDIUM),
            )
            .child(
                button("copy-voice-name", span - 158., 53., 138., copy)
                    .bg(rgb(0x36383e))
                    .on_click(self.chat_click(peer, cx, Self::copy_voice_name)),
            )
            .when_some(error, |d, message| {
                d.child(rect(18., 98., span - 38., 42.).child(text(message, 13., 0xffadb4)))
            })
            .child(line(
                18.,
                107. + extra,
                span - 38.,
                "При звонке DASH включит микрофон.",
                13.,
                0xe6e8ed,
            ))
            .child(line(
                18.,
                126. + extra,
                span - 38.,
                "Смена чата или закрытие окна завершит звонок.",
                13.,
                0xd1d3d8,
            ))
            .child(
                rect(18., 148. + extra, span - 38., 38.)
                    .id("start-steam-call")
                    .rounded(px(11.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(9.))
                    .cursor_pointer()
                    .bg(rgb(WHITE))
                    .hover(|d| d.bg(rgb(0xdce9f6)))
                    .child(headset(BG))
                    .child(text(action, 14., BG).font_weight(MEDIUM))
                    .on_click(move |event, w, cx| {
                        if event.click_count() == 1 {
                            confirm(event, w, cx);
                        }
                    }),
            )
            .child(rect(18., 200. + extra, span - 38., 1.).bg(rgb(0x3a3b41)))
            .child(rect(18., 210. + extra, span - 160., 38.).child(text(
                "В браузере может быть открыт другой аккаунт Steam.",
                12.,
                SUBTLE,
            )))
            .child(
                button(
                    "open-steam-web-chat",
                    span - 137.,
                    211. + extra,
                    117.,
                    "Steam Chat ↗",
                )
                .bg(rgb(0x36383e))
                .on_click(self.chat_click(peer, cx, Self::open_web_chat)),
            );
        rect(0., CAPTION, width, height - CAPTION)
            .opacity(opacity)
            .child(
                rect(0., 0., width, height - CAPTION)
                    .id("dismiss-chat-voice")
                    .occlude()
                    .bg(rgba(0x00000042))
                    .on_click(self.chat_click(peer, cx, Self::dismiss_voice)),
            )
            .child(card)
    }

    fn timeline(
        &mut self,
        app: &Launcher,
        peer: Peer,
        width: f32,
        height: f32,
        cx: &Context<Self>,
    ) -> Div {
        let body = height - HEAD - BOTTOM;
        if peer.0 == Store::Steam && self.thread.rows.is_empty() {
            let loading = self.thread.loading;
            let (title, hint) = if loading {
                ("Загружаем переписку…", "Steam")
            } else if let Some(error) = self.thread.error {
                (error, "Попробуйте обновить переписку")
            } else if !app.can_message(peer) && !app.demo {
                (
                    "Чат Steam недоступен",
                    "Проверьте подключение и список друзей",
                )
            } else {
                (
                    "Нет недавних сообщений",
                    "Напишите другу, чтобы начать диалог",
                )
            };
            return rect(0., HEAD, width, body)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(7.))
                .child(icon("steam", 32., SUBTLE))
                .child(text(title, 17., WHITE).font_weight(MEDIUM))
                .child(text(hint, 14., SUBTLE))
                .when(!loading && app.can_message(peer), |d| {
                    d.child(
                        div().relative().w(px(105.)).h(px(42.)).child(
                            button("refresh-messages", 0., 8., 105., "Обновить")
                                .on_click(self.chat_click(peer, cx, Self::refresh_chat)),
                        ),
                    )
                });
        }
        let at_end = self.at_end();
        let scroll = self.thread.scroll.clone();
        let revision = self.revision;
        scroll.set_scroll_handler(cx.listener(move |me, e: &ListScrollEvent, w, cx| {
            // GPUI calls this handler during a mutable borrow of ListState.
            if me.revision != revision || me.selected != Some(peer) {
                return;
            }
            if peer.0 == Store::Steam
                && me.find.is_none()
                && e.visible_range.start < 4
                && !e.is_following_tail
            {
                me.thread.request_older();
            }
            cx.on_next_frame(w, |_, _, cx| cx.notify());
        }));
        let zone = jiff::tz::TimeZone::system();
        let today = jiff::Timestamp::now().to_zoned(zone.clone()).date();
        // ListState is mutably borrowed while GPUI lays out each row.
        self.thread.visible_invite.set(None);
        let shortcut = self.shortcut_row().map(|_| self.thread.rows.len());
        let history = rect(16., 0., width - 32., body).overflow_hidden().child(
            gpui::list(
                scroll,
                cx.processor(move |me, index: usize, _, cx| {
                    me.message_row(
                        peer,
                        index,
                        width,
                        (&zone, today),
                        shortcut == Some(index),
                        cx,
                    )
                    .into_any_element()
                }),
            )
            .size_full(),
        );
        rect(0., HEAD, width, body)
            .child(history)
            .when(!at_end && self.find.is_none(), |d| {
                let unseen = app.rt.messenger.unread(peer.0, peer.1) > 0;
                d.child(
                    button(
                        "latest-message",
                        width - 144.,
                        body - 41.,
                        121.,
                        if unseen {
                            "Новые  ↓"
                        } else {
                            "В конец  ↓"
                        },
                    )
                    .border_1()
                    .border_color(rgb(0x505050))
                    .on_click(self.chat_click(peer, cx, |me, _, cx| {
                        me.thread.to_end();
                        cx.notify();
                    })),
                )
            })
    }

    fn at_end(&self) -> bool {
        self.thread.scroll.is_following_tail()
    }

    fn message_row(
        &self,
        peer: Peer,
        index: usize,
        width: f32,
        calendar: (&jiff::tz::TimeZone, jiff::civil::Date),
        shortcut: bool,
        cx: &Context<Self>,
    ) -> Div {
        if index == 0 {
            if peer.0 == Store::Epic {
                let Some(filtered) = self.epic.as_ref().and_then(epic::History::more) else {
                    return div().w_full().h(px(6.));
                };
                let title = self.earlier_epic_label(filtered);
                return div()
                    .w_full()
                    .h(px(history::HEADER))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .id("epic-older")
                            .rounded(px(9.))
                            .cursor_pointer()
                            .px(px(11.))
                            .py(px(4.))
                            .hover(|d| d.bg(rgb(0x303030)))
                            .on_click(self.chat_click(peer, cx, move |me, peer, cx| {
                                me.earlier_epic(peer, filtered, cx)
                            }))
                            .child(text(title, 13., WHITE)),
                    );
            }
            let mut action = div()
                .w_full()
                .h(px(history::HEADER))
                .flex()
                .items_center()
                .justify_center();
            let failed = self.thread.error;
            if self.thread.loading {
                action = action.child(text("Загружаем сообщения…", 13., SUBTLE));
            } else if self.thread.more || failed.is_some() {
                let title = failed
                    .map(|e| format!("{e} · Повторить"))
                    .unwrap_or_else(|| "Загрузить предыдущие сообщения".into());
                action = action.child(
                    div()
                        .id("load-older")
                        .rounded(px(9.))
                        .cursor_pointer()
                        .px(px(11.))
                        .py(px(4.))
                        .hover(|d| d.bg(rgb(0x303030)))
                        .on_click(self.chat_click(peer, cx, |me, _, cx| {
                            me.thread.retry();
                            cx.notify();
                        }))
                        .child(text(
                            title,
                            13.,
                            if failed.is_some() { 0xf6c48d } else { WHITE },
                        )),
                );
            }
            return action;
        }
        // Share the timeline, never Steam actions or the invitation parser.
        let prior = index.checked_sub(2);
        let (message, own, body, sent_at, prior_time) = if peer.0 == Store::Epic {
            let Some(h) = self.epic.as_ref() else {
                return div();
            };
            let Some(m) = h.rows.get(index - 1) else {
                return div();
            };
            (
                None,
                m.sent,
                &m.text,
                m.timestamp,
                prior.and_then(|i| h.rows.get(i)).map(|r| r.timestamp),
            )
        } else {
            let Some(m) = self.thread.rows.get(index - 1) else {
                return div();
            };
            (
                Some(m),
                m.from_local,
                &m.message,
                m.timestamp as u64,
                prior
                    .and_then(|i| self.thread.rows.get(i))
                    .map(|r| r.timestamp as u64),
            )
        };
        let (zone, today) = calendar;
        let local = |seconds: u64| {
            let seconds = i64::try_from(seconds).ok().filter(|s| *s > 0)?;
            jiff::Timestamp::from_second(seconds)
                .ok()
                .map(|t| t.to_zoned(zone.clone()))
        };
        let stamp = local(sent_at);
        let mut row = div().w_full().pb(px(6.));
        if let Some(date) = stamp.as_ref().map(|t| t.date()) {
            let previous = prior_time.and_then(local).map(|d| d.date());
            if previous != Some(date) {
                row = row.child(date_divider(date, today));
            }
        }
        let selected = self
            .find
            .as_ref()
            .is_some_and(|f| f.selected() == Some(index - 1));
        let matched = self.find.as_ref().is_some_and(|f| f.matches(index - 1));
        let invite = message.and_then(|m| invite::Invite::parse(&m.message));
        let copy: SharedString = invite
            .map_or_else(|| body.clone(), |invite| invite.label())
            .into();
        let max_width = if invite.is_some() {
            (width * 0.89).min(width - 32.)
        } else {
            (width * 0.77).min(620.)
        };
        let body = match invite.zip(message) {
            Some((invite, message)) => {
                self.invite_card(invite, message, peer, max_width, shortcut, cx)
            }
            None if copy.trim().is_empty() => text("Нет текста", 15., WHITE),
            None => text(copy.clone(), 15., WHITE),
        };
        let revision = self.revision;
        let bubble = if invite.is_none() && message.is_none() {
            chat_bubble(
                body,
                if selected {
                    0x285b86
                } else if matched {
                    0x384553
                } else if own {
                    0x344962
                } else {
                    0x2b2b2b
                },
                px(max_width),
                stamp.map(|t| {
                    (
                        t.strftime("%H:%M").to_string(),
                        if own { 0xc3d6e8 } else { SUBTLE },
                    )
                }),
            )
            .id(("message", index))
            .group("message-bubble")
            .relative()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |me, _, _, cx| {
                    if me.revision == revision
                        && me.selected == Some(peer)
                        && !me.accounts.changed(me.owner.read(cx), peer.0)
                    {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()));
                        me.hint = Some("Сообщение скопировано");
                        cx.notify();
                    }
                }),
            )
        } else {
            div()
                .id(("message", index))
                .group("message-bubble")
                .max_w(px(max_width))
                .relative()
                .when(invite.is_none(), |bubble| {
                    bubble
                        .bg(rgb(if selected {
                            0x285b86
                        } else if matched {
                            0x384553
                        } else if own {
                            0x344962
                        } else {
                            0x2b2b2b
                        }))
                        .rounded(px(15.))
                        .px(px(14.))
                        .py(px(8.))
                })
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |me, _, _, cx| {
                        if me.revision == revision
                            && me.selected == Some(peer)
                            && !me.accounts.changed(me.owner.read(cx), peer.0)
                        {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()));
                            me.hint = Some("Сообщение скопировано");
                            cx.notify();
                        }
                    }),
                )
                .child(body)
                .when_some(stamp, |d, t| {
                    let time = t.strftime("%H:%M").to_string();
                    let Some(message) = message else {
                        return d.child(
                            text(time, 12., if own { 0xc3d6e8 } else { SUBTLE })
                                .mt(px(3.))
                                .text_right(),
                        );
                    };
                    let meta = self.message_meta(peer, message, time, cx);
                    d.child(meta.when(invite.is_some(), |bar| {
                        bar.absolute().right(px(14.)).bottom(px(8.))
                    }))
                })
        };
        row.child(
            div()
                .flex()
                .w_full()
                .when(selected, |d| d.bg(rgb(0x1e2d3e)).rounded(px(15.)))
                .when(own, |d| d.justify_end())
                .child(bubble),
        )
    }
    fn epic(
        &mut self,
        app: &Launcher,
        width: f32,
        height: f32,
        peer: Peer,
        cx: &Context<Self>,
    ) -> Div {
        let body = height - HEAD - BOTTOM;
        let linked = app.linked_conversation(peer);
        let allowed = self.can_load_epic(app, peer)
            || (cfg!(feature = "previews") && app.demo && self.epic.is_some());
        let history = self.epic.as_ref();
        let status = history.map(|h| &h.status);
        let ask_filter = history.is_some_and(epic::History::needs_filter);
        let busy = history.is_some_and(|h| h.pending());
        let rows = history.is_some_and(|h| {
            (!h.rows.is_empty() || h.more().is_some())
                && !matches!(&h.status, epic::Status::Unconfirmed(_))
        });
        let mut panel = rect(0., HEAD, width, body).overflow_hidden();
        let top = 46.;
        if let Some(target) = linked {
            panel = panel.child(
                rect(16., 8., 116., 30.)
                    .id("linked-friend-chat")
                    .rounded(px(9.))
                    .bg(rgb(0x2d2d2d))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(0x404040)))
                    .child(rect(10., 7., 16., 16.).child(icon("steam", 16., WHITE)))
                    .child(line(33., 15., 80., "Чат Steam", 13., WHITE).font_weight(MEDIUM))
                    .on_click(self.chat_click(peer, cx, move |me, from, cx| {
                        me.open_linked_chat(from, target, cx)
                    })),
            );
        }
        let help_x = width - if rows { 244. } else { 142. };
        panel = panel.child(
            rect(help_x, 8., 126., 30.)
                .id("epic-chat-help")
                .rounded(px(9.))
                .cursor_pointer()
                .hover(|d| d.bg(rgb(0x313131)))
                .child(line(9., 15., 94., "Справка Epic", 13., SUBTLE))
                .child(rect(105., 9., 12., 12.).child(icon("external", 12., SUBTLE)))
                .on_click(self.chat_click(peer, cx, |me, _, cx| {
                    me.owner.update(cx, |app, cx| {
                        app.open_link(crate::accounts::epic_social::CHAT_HELP.into(), cx)
                    });
                })),
        );

        if rows {
            let refresh = if busy {
                let label = if matches!(status, Some(epic::Status::Sending(_))) {
                    "Отправляем…"
                } else {
                    "Обновляем…"
                };
                line(width - 110., 23., 98., label, 13., SUBTLE).into_any_element()
            } else {
                let d = rect(width - 112., 8., 96., 30.)
                    .rounded(px(9.))
                    .bg(rgb(0x2d2d2d))
                    .child(rect(8., 8., 14., 14.).child(icon("refresh", 14., WHITE)))
                    .child(line(28., 15., 67., "Обновить", 13., WHITE));
                // Screenshots use a local conversation with no Epic session.
                if allowed {
                    d.id("epic-reload")
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(0x404040)))
                        .on_click(self.chat_click(peer, cx, Self::load_epic_history))
                        .into_any_element()
                } else {
                    d.into_any_element()
                }
            };
            return panel.child(refresh).child(
                self.timeline(app, peer, width, height - top, cx)
                    .top(px(top)),
            );
        }

        let (title, hint, label) = match status {
            Some(epic::Status::Loading(_)) => {
                return panel
                    .child(epic::loading_rows(width, body - top, 1., app.motion).top(px(top)));
            }
            Some(epic::Status::Sending(_)) => {
                ("Отправляем сообщение…", "Ждём подтверждения Epic Games", "")
            }
            Some(epic::Status::Unavailable(reason)) if ask_filter => {
                ("Фильтры чата Epic", *reason, "Показать с фильтрами Epic")
            }
            Some(epic::Status::Unavailable(reason)) => {
                ("Переписка недоступна", *reason, "Повторить")
            }
            Some(epic::Status::Unconfirmed(reason)) => {
                ("Проверьте отправку", *reason, "Обновить переписку")
            }
            Some(epic::Status::Ready | epic::Status::Polling(_)) => (
                "Нет недавних сообщений",
                "Напишите другу, чтобы начать диалог.",
                "Обновить",
            ),
            None if !allowed => (
                "Чат Epic Games",
                "Подключите Epic Games и дождитесь обновления списка друзей.",
                "",
            ),
            None => (
                "Чат Epic Games",
                "Откройте последние сообщения. Автозагрузку можно включить в настройках чата.",
                "Загрузить переписку",
            ),
        };
        let span = (width - 34.).min(428.);
        let action = allowed && !busy;
        let card_h = if action { 162. } else { 104. };
        let mut card = rect(
            (width - span) / 2.,
            top + (body - top - card_h) / 2.,
            span,
            card_h,
        )
        .rounded(px(18.))
        .bg(rgb(0x232323))
        .border_1()
        .border_color(rgb(EDGE))
        .child(rect(20., 15., 22., 22.).child(icon("epic", 22., WHITE)))
        .child(line(51., 26., span - 72., title, 17., WHITE).font_weight(MEDIUM))
        .child(
            rect(20., 46., span - 40., 60.)
                .overflow_hidden()
                .child(text(hint, 14., 0xcacaca)),
        );
        if action {
            card = card.child(
                rect(19., 110., span - 38., 34.)
                    .id(if ask_filter {
                        "epic-load-filtered"
                    } else {
                        "epic-load"
                    })
                    .rounded(px(11.))
                    .flex()
                    .justify_center()
                    .items_center()
                    .bg(rgb(WHITE))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(0xdce9f6)))
                    .child(text(label, 14., BG).font_weight(MEDIUM))
                    .on_click(self.chat_click(peer, cx, move |me, peer, cx| {
                        if ask_filter {
                            me.load_filtered_history(peer, cx);
                        } else {
                            me.load_epic_history(peer, cx);
                        }
                    })),
            );
        }
        panel.child(card)
    }

    fn find_bar(
        &self,
        peer: Peer,
        find: &find::Find,
        width: f32,
        height: f32,
        cx: &Context<Self>,
    ) -> Div {
        let span = width - 34.;
        let (current, total) = find.position();
        let status = if find.editor.text.trim().is_empty() {
            String::new()
        } else if total == 0 {
            "Не найдено".to_owned()
        } else {
            format!("{current} / {total}")
        };
        let buttons = span - 114.;
        let mut bar = rect(17., height - BOTTOM, span, BOTTOM).child(
            rect(0., 4., span, 48.)
                .bg(rgb(0x222c36))
                .border_1()
                .border_color(rgb(0x587a96))
                .rounded(px(15.))
                .child(
                    rect(0., 0., buttons, 46.)
                        .id("thread-query")
                        .on_mouse_down(MouseButton::Left, cx.listener(Self::start_find_edit))
                        .child(rect(13., 15., 16., 16.).child(icon("search", 16., 0xb6dafa)))
                        .child(rect(38., 10., buttons - 134., 26.).child(find.editor.field(
                            if width < 550. {
                                "Поиск…"
                            } else {
                                "Найти в переписке…"
                            },
                            true,
                            14.,
                        )))
                        .child(line(buttons - 86., 23., 80., status, 13., 0xb6dafa).text_right()),
                ),
        );
        for (i, glyph) in ["up", "down", "x"].into_iter().enumerate() {
            let enabled = i == 2 || total > 1;
            bar = bar.child(
                rect(buttons + 36. * i as f32, 12., 32., 32.)
                    .id(("find-nav", i))
                    .rounded(px(9.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(glyph, 16., if enabled { WHITE } else { 0x65727c }))
                    .when(enabled, |d| {
                        d.cursor_pointer()
                            .hover(|d| d.bg(rgb(0x394e61)))
                            .on_click(self.chat_click(peer, cx, move |me, _, cx| {
                                if i == 2 {
                                    me.close_find();
                                    cx.notify();
                                } else {
                                    me.navigate_find(i == 0, cx);
                                }
                            }))
                    }),
            );
        }
        let earlier = self.epic.as_ref().and_then(epic::History::more);
        let loading = self.thread.loading
            || self
                .epic
                .as_ref()
                .is_some_and(|h| matches!(&h.status, epic::Status::Loading(_)));
        let failed = self.thread.error.is_some();
        let more = loading || failed || self.thread.more || earlier.is_some();
        let hint = if width >= 655. {
            "Поиск по загруженным сообщениям   ·   Esc — закрыть"
        } else {
            "В загруженных сообщениях"
        };
        bar.child(line(
            5.,
            68.,
            span - if more { 165. } else { 10. },
            hint,
            12.,
            SUBTLE,
        ))
        .when(more, |bar| {
            bar.child(
                rect(span - 156., 55., 152., 26.)
                    .id("find-older")
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(text(
                        if loading {
                            "Загружаем…"
                        } else if failed {
                            "Повторить загрузку"
                        } else if earlier == Some(true) {
                            "Ещё с фильтрами Epic"
                        } else {
                            "Загрузить ещё"
                        },
                        13.,
                        if failed { 0xffc48a } else { 0xa9d6ff },
                    ))
                    .when(!loading, |d| {
                        d.cursor_pointer()
                            .hover(|d| d.opacity(0.82))
                            .on_click(self.chat_click(peer, cx, move |me, peer, cx| {
                                if me.find.is_none() {
                                    return;
                                }
                                if let Some(filtered) = earlier {
                                    me.earlier_epic(peer, filtered, cx);
                                } else if peer.0 == Store::Steam {
                                    me.thread.retry();
                                }
                                cx.notify();
                            }))
                    }),
            )
        })
    }

    fn composer(
        &self,
        app: &Launcher,
        peer: Peer,
        width: f32,
        height: f32,
        window: &Window,
        cx: &Context<Self>,
    ) -> (Div, f32) {
        if let Some(find) = self.find.as_ref() {
            return (self.find_bar(peer, find, width, height, cx), 0.);
        }
        let Some(input) = self.drafts.get(&peer) else {
            return (div(), 0.);
        };
        let epic = peer.0 == Store::Epic;
        let epic_send = epic && self.epic.as_ref().is_some_and(epic::History::ready);
        let epic_pending = epic && self.epic.as_ref().is_some_and(epic::History::pending);
        let too_long = epic_send
            && input.text.trim().encode_utf16().count() > crate::accounts::epic_chat::MAX_CHARS;
        let available = (height - HEAD - BOTTOM - 212.).max(0.);
        let max_lines = 1 + ((available / 21.) as usize).min(3);
        let reacting = self.thread.reactions.picker.is_some();
        let (field, extra) = input.message_field(
            if epic && !epic_send && !epic_pending {
                "Текст для копирования"
            } else {
                "Написать сообщение…"
            },
            !self.searching && !reacting,
            width - 183.,
            max_lines,
            window,
        );
        let pending = app.pending_message(peer);
        let failed = pending.and_then(|item| item.error);
        let expired = failed.is_some();
        let connected = epic || app.can_message(peer);
        let enabled = connected
            && !input.text.trim().is_empty()
            && pending.is_none()
            && !reacting
            && !epic_pending
            && !too_long;
        let action = if epic_pending {
            "Подождите"
        } else if epic && !epic_send {
            "Скопировать"
        } else {
            "Отправить"
        };
        let help_width = width - if expired { 175. } else { 104. };
        let tips = if self.pad.connected
            && !epic_pending
            && !too_long
            && !(epic_send && !input.text.is_empty())
        {
            use crate::gamepad::Button::*;
            if reacting {
                let action = if self.thread.reactions.collection_error {
                    (X, "Повторить")
                } else {
                    (RT, "Сообщение")
                };
                Some(
                    self.pad
                        .tips(help_width, &[(A, "Выбрать"), action, (B, "Закрыть")]),
                )
            } else if pending.is_some() {
                None
            } else if self.thread.read_error {
                Some(self.pad.tips(help_width, &[(X, "Отметить прочитанным")]))
            } else if self.thread.error.is_none() && self.hint.is_none() {
                let extra = if epic && self.epic.as_ref().is_some_and(epic::History::needs_filter) {
                    (Start, "Фильтры Epic")
                } else if epic && self.can_load_epic(app, peer) {
                    (Start, "История")
                } else if epic {
                    (Y, "Профиль")
                } else {
                    (Start, "Реакции")
                };
                Some(self.pad.tips(
                    help_width,
                    &[(RB, "Чаты"), (A, "Ввод"), (X, "Поиск"), extra],
                ))
            } else {
                None
            }
        } else {
            None
        };
        let hint = if reacting && self.thread.reactions.collection_error {
            "Enter · выбрать    F5 · повторить загрузку    Esc · закрыть"
        } else if reacting {
            "Enter · выбрать    PgUp/PgDn · сообщение    Esc · закрыть"
        } else if let Some(error) = failed {
            error
        } else if pending.is_some() {
            "Ждём подтверждения Steam…"
        } else if self.thread.read_error {
            "F5 · отметить прочитанным"
        } else if self.thread.error.is_some() {
            if self.pad.connected {
                if self.pad.sony {
                    "□ · повторить загрузку истории"
                } else {
                    "X · повторить загрузку истории"
                }
            } else {
                "F5 · повторить загрузку истории"
            }
        } else if too_long {
            "Сократите сообщение для отправки в Epic Games"
        } else if let Some(message) = self.hint {
            message
        } else if epic_send
            && input.text.is_empty()
            && self.epic.as_ref().is_some_and(epic::History::stale)
        {
            "Нет связи с Epic. Обновим переписку позже"
        } else if epic_send {
            "Сообщения проверяются по настройкам чата Epic"
        } else if epic_pending {
            "Ждём ответа Epic Games…"
        } else if epic && self.can_load_epic(app, peer) {
            "Черновик для Epic Games    F5 · обновить переписку"
        } else if epic {
            "Черновик для Epic Games"
        } else if !connected && !app.demo {
            "Для отправки подключите Steam"
        } else {
            "Enter · отправить    Shift + Enter · новая строка    Ctrl + R · реакция"
        };
        let hint = if !reacting && pending.is_none() && self.thread.error.is_some() {
            format!("{} · {hint}", self.thread.error.unwrap_or_default())
        } else if !epic
            && !reacting
            && connected
            && !self.pad.connected
            && pending.is_none()
            && self.hint.is_none()
            && !self.thread.read_error
            && !app.rt.steam.name.is_empty()
        {
            format!(
                "Enter · отправить от имени {}    Shift + Enter · новая строка",
                app.rt.steam.name
            )
        } else {
            hint.to_owned()
        };
        let mut composer = rect(17., height - BOTTOM - extra, width - 34., BOTTOM + extra)
            .child(
                rect(0., 4., width - 34., 48. + extra)
                    .id("messenger-compose")
                    .border_1()
                    .border_color(rgb(if self.searching { EDGE } else { 0x484848 }))
                    .rounded(px(16.))
                    .bg(rgb(0x272727))
                    .child(
                        rect(0., 0., width - 160., 46. + extra)
                            .id("chat-input")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|me, e, w, cx| me.start_edit(false, e, w, cx)),
                            )
                            .child(rect(15., 8., width - 183., 30. + extra).child(field)),
                    )
                    .child(
                        rect(width - 154., 6. + extra, 113., 34.)
                            .id(if epic_send {
                                "epic-submit"
                            } else if epic {
                                "epic-copy-draft"
                            } else {
                                "messenger-submit"
                            })
                            .rounded(px(11.))
                            .flex()
                            .justify_center()
                            .items_center()
                            .bg(rgb(if enabled { WHITE } else { 0x393939 }))
                            .when(enabled, |d| {
                                d.cursor_pointer().hover(|e| e.bg(rgb(0xdcdcdc))).on_click(
                                    self.chat_click(peer, cx, move |me, peer, cx| {
                                        if epic_send {
                                            me.send_epic(peer, cx);
                                        } else {
                                            me.submit(peer, cx);
                                        }
                                    }),
                                )
                            })
                            .child(
                                text(action, 13., if enabled { BG } else { 0xbababa })
                                    .font_weight(MEDIUM),
                            ),
                    ),
            )
            .child(if let Some(tips) = tips {
                rect(5., 57. + extra, help_width, 24.)
                    .text_color(rgb(SUBTLE))
                    .child(tips)
            } else {
                line(
                    5.,
                    68. + extra,
                    help_width,
                    hint,
                    12.,
                    if expired { 0xf6c48d } else { SUBTLE },
                )
            });
        if expired {
            composer = composer.child(
                rect(width - 167., 55. + extra, 130., 25.)
                    .id("recover-message")
                    .cursor_pointer()
                    .flex()
                    .justify_end()
                    .items_center()
                    .child(
                        text(
                            if input.text.is_empty() {
                                "Вернуть текст"
                            } else {
                                "Скопировать текст"
                            },
                            13.,
                            WHITE,
                        )
                        .font_weight(MEDIUM),
                    )
                    .on_click(self.chat_click(peer, cx, Self::recover)),
            );
        } else if !input.text.is_empty() {
            composer = composer.child(line(
                width - 99.,
                68. + extra,
                62.,
                if epic_send {
                    format!(
                        "{} / {}",
                        input.text.trim().encode_utf16().count(),
                        crate::accounts::epic_chat::MAX_CHARS
                    )
                } else {
                    format!("{} / 512", input.text.chars().count())
                },
                12.,
                if too_long { 0xf6c48d } else { SUBTLE },
            ));
        }
        (composer, extra)
    }
}

impl Render for Messenger {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.watch_controller(w, cx);
        self.sync_history(cx);
        self.watch_epic_history(w, cx);
        self.sync_find(None, cx);
        self.remember_epic_controls();
        let size = w.viewport_size();
        let (width, height) = (f32::from(size.width), f32::from(size.height));
        let side = (width * 0.31).round().clamp(210., 325.);
        let main = width - side;
        let owner = self.owner.clone();
        let app = owner.read(cx);
        self.update_panel_motion(app, w);
        let call = self.overlay_call_snapshot(app).map(|(id, contact, state)| CallHeader {
            id,
            contact,
            state,
            deafened: self.call.as_ref().is_some_and(ActiveCall::deafened),
            speaking: self.call.as_ref().is_some_and(ActiveCall::speaking),
        });
        let ongoing = call.filter(|c| self.selected != Some(app.peer(c.contact)));
        let mut root = div()
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(rgb(BG))
            .font_family("Segoe UI")
            .text_color(rgb(WHITE))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|me, e: &KeyDownEvent, w, cx| {
                if me.owner.read(cx).rt.couch.active
                    && me.owner.update(cx, |app, cx| app.incoming_key(e, cx))
                {
                    cx.stop_propagation();
                } else if me.closing_panel() {
                    cx.stop_propagation();
                } else if let Some(panel) = me.voice {
                    cx.stop_propagation();
                    if e.keystroke.key == "escape" && !e.is_held {
                        me.dismiss_voice(panel.peer, cx);
                    }
                } else {
                    me.key(e, w, cx);
                }
            }))
            .capture_any_mouse_down(cx.listener(|me, _, _, cx| {
                if me.owner.read(cx).rt.couch.active {
                    me.owner.update(cx, |app, cx| app.unfocus_call(cx));
                }
            }))
            .on_mouse_move(cx.listener(Self::drag))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|me, _, _, _| me.dragging = false),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|me, _, _, _| me.dragging = false),
            )
            .child(self.sidebar(app, side, height, ongoing, cx));
        self.reveal = false;
        let mut conversation = rect(side, 0., main, height);
        if let Some((peer, i)) = self
            .selected
            .and_then(|p| app.peer_index(p).map(|i| (p, i)))
        {
            // Keep alternating replies close enough to read on wide displays.
            let column = main.min(864.);
            let (composer, extra) = self.composer(app, peer, column, height, w, cx);
            let area = height - extra;
            let conversation_body = rect((main - column) * 0.5, 0., column, height)
                .child(if self.pad.typing {
                    self.keyboard(peer, column, HEAD, area - HEAD - BOTTOM)
                } else if peer.0 == Store::Epic {
                    self.epic(app, column, area, peer, cx)
                } else {
                    self.timeline(app, peer, column, area, cx)
                })
                .child(composer);
            let heading = match call.filter(|c| c.contact == i) {
                Some(active) => self.call_heading(app, active, main, cx),
                None => self.heading(app, i, main, cx),
            };
            conversation = conversation.child(heading).child(conversation_body);
            if self.thread.reactions.picker.is_some() || self.panel_motion.picker.is_some() {
                let body = area - HEAD - BOTTOM;
                conversation = conversation.child(
                    rect(0., HEAD, main, body).child(self.reaction_palette(peer, main, body, cx)),
                );
            }
            if self.voice.is_none() && !self.closing_panel() {
                self.acknowledge_visible(w, cx);
            }
        } else {
            conversation = conversation
                .flex()
                .flex_col()
                .justify_center()
                .items_center()
                .gap(px(9.))
                .child(icon("people", 38., SUBTLE))
                .child(text("Выберите собеседника", 19., WHITE).font_weight(MEDIUM))
                .child(text(
                    if app.rt.contacts.is_empty() {
                        "Подключите Steam или Epic Games в DASH"
                    } else {
                        "Найдите друга по имени или сервису"
                    },
                    14.,
                    SUBTLE,
                ));
        }
        root = root.child(conversation);
        if let Some(panel) = self.voice.or(self.panel_motion.voice) {
            let app = owner.read(cx);
            if let Some(i) = self.voice_friend(app, panel.peer) {
                root = root.child(self.voice_panel(app, panel, i, width, height, cx));
            }
        }
        if self.closing_panel() {
            root = root.child(rect(0., CAPTION, width, height - CAPTION).occlude());
        }
        root = root.child(titlebar(width));
        let app = owner.read(cx);
        if self.call.is_none() {
            if let Some((i, token)) = app.incoming_alert() {
                let owner = owner.downgrade();
                root = root.child(crate::incoming::alert(
                    app,
                    i,
                    token,
                    width,
                    CAPTION + 12.,
                    move |answer, _, cx| {
                        let _ = owner.update(cx, |app, cx| app.reply_incoming(token, answer, cx));
                    },
                ));
            }
        }
        root
    }
}

#[cfg(test)]
use ::core::prelude::v1::test;

#[cfg(test)]
#[gpui::test]
fn missing_epic_drafts_follow_contacts_and_reject_stale_profile_clicks(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::AppContext;
    use RecoveryAction::*;

    let (id, roster) = crate::accounts::epic_social::Roster::preview();
    let friend = roster.contacts[0].clone();
    let peer = (Store::Epic, friend.id);
    let other = (Store::Epic, friend.id + 1);
    let steam = (Store::Steam, peer.1);
    let owner = cx.new(|cx| {
        let mut a = Launcher::new(cx.focus_handle(), Instant::now());
        a.demo = false;
        a.rt.egs.id = id;
        a.rt.egs.session = Some(std::sync::Arc::new(egs_api::EpicGames::new()));
        a.rt.profile_key = a.rt.selected_profile_key();
        a.rt.contacts.push(friend.clone());
        a
    });
    let chat = cx.new(|cx| Messenger::build(owner.clone(), cx));
    chat.update(cx, |m, cx| {
        m.validate(owner.read(cx));
        m.select(Some(peer), owner.read(cx));
        m.drafts.get_mut(&peer).unwrap().text = "  Привет!\nКак дела? ".into();
        m.drafts.entry(steam).or_default().text = "Steam".into();
        assert!(m.missing_draft(owner.read(cx)).is_none());
    });
    owner.update(cx, |a, _| a.rt.contacts.clear());
    let stale = chat.update(cx, |m, cx| {
        m.validate(owner.read(cx));
        assert!(m.selected.is_none());
        m.drafts.entry(other).or_default().text = "Второй".into();
        let current = m.missing_draft(owner.read(cx)).unwrap();
        assert_eq!(current.state.peer, peer.1);
        m.recover_missing(&current, Next, cx);
        let second = m.missing_draft(owner.read(cx)).unwrap();
        assert_eq!(second.state.peer, other.1);
        m.recover_missing(&second, Delete, cx);
        let confirm = m.missing_draft(owner.read(cx)).unwrap();
        assert!(confirm.state.confirming && m.drafts.contains_key(&other));
        m.recover_missing(&confirm, Delete, cx);
        assert!(!m.drafts.contains_key(&other));
        let current = m.missing_draft(owner.read(cx)).unwrap();
        m.recover_missing(&current, Copy, cx);
        assert_eq!(
            cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
            Some("  Привет!\nКак дела? ")
        );
        let copied = m.missing_draft(owner.read(cx)).unwrap();
        m.recover_missing(&copied, Delete, cx);
        m.missing_draft(owner.read(cx)).unwrap()
    });
    owner.update(cx, |a, _| a.rt.contacts.push(friend));
    chat.update(cx, |m, cx| {
        m.validate(owner.read(cx));
        m.recover_missing(&stale, Delete, cx);
        assert!(m.missing_draft(owner.read(cx)).is_none());
        assert_eq!(m.drafts[&peer].text, stale.text);
    });
    owner.update(cx, |a, _| {
        a.rt.contacts.clear();
        a.rt.profile_key += 1;
    });
    chat.update(cx, |m, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string("без изменений".into()));
        assert!(m.missing_draft(owner.read(cx)).is_none());
        m.recover_missing(&stale, Copy, cx);
        assert_eq!(
            cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
            Some("без изменений")
        );
        m.validate(owner.read(cx));
        assert!(!m.drafts.contains_key(&peer));
        assert_eq!(m.drafts[&steam].text, "Steam");
    });
}

#[cfg(all(test, feature = "previews"))]
#[gpui::test]
fn game_call_banner_controls_preserve_text_recipient_and_return_to_the_caller(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::{point, px, size, AppContext, Modifiers};

    let caller = (Store::Steam, 41);
    let writer = (Store::Epic, 41);
    let owner = cx.new(|cx| {
        let mut a = Launcher::new(cx.focus_handle(), Instant::now());
        a.demo = true;
        a.rt = runtime::Runtime::preview();
        a.rt.contacts[0].store = caller.0;
        a.rt.contacts[0].id = caller.1;
        a.rt.contacts[1].store = writer.0;
        a.rt.contacts[1].id = writer.1;
        a.rt.messenger.requested = Some(caller);
        a
    });
    let (chat, ui) = cx.add_window_view(|w, cx| Messenger::new(owner.clone(), w, cx));
    ui.simulate_resize(size(px(640.), px(440.)));
    owner.update(ui, |a, cx| {
        let game = a.games[0].uid.clone();
        let token = a.preview_incoming(0);
        a.rt.messenger.game_voice = Some(chat.clone());
        a.connect_overlay_call(caller, &game, Some(token), cx).unwrap();
    });
    chat.update(ui, |me, cx| {
        me.choose(writer, cx);
        me.drafts.get_mut(&writer).unwrap().text = "черновик".into();
    });
    ui.run_until_parked();
    // At minimum width these buttons stay above the contact list. The
    // microphone must remain off until the headphone button restores sound.
    for (x, deafened) in [(104., true), (39., true), (104., false)] {
        ui.simulate_click(point(px(x), px(209.)), Modifiers::default());
        ui.run_until_parked();
        chat.read_with(ui, |me, _| {
            let call = me.call.as_ref().unwrap();
            assert_eq!(call.deafened(), deafened);
            assert!(matches!(call.state, CallState::Live { muted, .. } if muted == deafened));
            assert_eq!(me.selected, Some(writer));
            assert_eq!(me.drafts[&writer].text, "черновик");
        });
    }
    ui.simulate_click(point(px(78.), px(164.)), Modifiers::default());
    ui.run_until_parked();
    chat.read_with(ui, |me, _| {
        assert_eq!(me.selected, Some(caller));
        assert_eq!(me.drafts[&writer].text, "черновик");
    });
    ui.simulate_click(point(px(502.), px(72.)), Modifiers::default());
    ui.run_until_parked();
    chat.update(ui, |me, cx| {
        assert!(me.call.as_ref().unwrap().deafened());
        me.choose(writer, cx);
    });
    ui.run_until_parked();
    ui.simulate_click(point(px(166.), px(209.)), Modifiers::default());
    ui.run_until_parked();
    chat.read_with(ui, |me, _| {
        assert!(me.call.is_none());
        assert_eq!(me.selected, Some(writer));
        assert_eq!(me.drafts[&writer].text, "черновик");
    });
}

#[cfg(all(test, feature = "previews"))]
#[gpui::test]
fn quiet_chat_keeps_draft_selection_and_search_in_both_header_sizes(cx: &mut gpui::TestAppContext) {
    use gpui::{point, px, size, AppContext, Modifiers};

    for (i, store, width, x) in [
        (0, Store::Steam, 640., 372.),
        (0, Store::Steam, 1080., 708.),
        (1, Store::Epic, 640., 418.),
        (1, Store::Epic, 1080., 858.),
    ] {
        let peer = (store, 41);
        let owner = cx.new(|cx| {
            let mut a = Launcher::new(cx.focus_handle(), Instant::now());
            a.rt = runtime::Runtime::preview();
            a.rt.contacts[0].id = 41;
            a.rt.contacts[1].id = 41;
            a.rt.messenger.requested = Some(peer);
            a
        });
        let (chat, ui) = cx.add_window_view(|w, cx| Messenger::new(owner.clone(), w, cx));
        ui.simulate_resize(size(px(width), px(440.)));
        let revision = chat.update(ui, |me, cx| {
            me.drafts.get_mut(&peer).unwrap().text = "черновик".into();
            if store == Store::Steam {
                me.begin_find();
            }
            cx.notify();
            me.revision
        });
        ui.run_until_parked();
        for muted in [true, false] {
            ui.simulate_click(point(px(x), px(71.)), Modifiers::default());
            ui.run_until_parked();
            owner.read_with(ui, |a, _| {
                assert_eq!(a.friend_muted(i), muted, "contact {i}, width {width}");
                assert!(!a.friend_starred(i) && !a.friend_muted(1 - i));
                assert!(a.rt.messenger.pending.is_empty() && a.rt.opened.is_empty());
            });
            chat.read_with(ui, |me, _| {
                assert_eq!(me.revision, revision);
                assert_eq!(me.selected, Some(peer));
                assert_eq!(me.drafts[&peer].text, "черновик");
                assert_eq!(me.find.is_some(), store == Store::Steam);
                assert!(me.voice.is_none());
            });
        }
    }
}

#[cfg(all(test, feature = "previews"))]
#[gpui::test]
fn invitation_has_no_square_corner_mask(cx: &mut gpui::TestAppContext) {
    struct Card(f32, f32, Option<Game>);
    impl Render for Card {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(invite_banner(self.2.as_ref(), self.0, self.1))
        }
    }
    let arc = crate::fixtures::library()
        .into_iter()
        .find(|g| g.key == "arc")
        .unwrap();
    for (width, height, artwork) in [
        (332., 112., true),
        (466., 146., true),
        (377., 100.8, true),
        (382., 134., false),
    ] {
        let (_, ui) = cx.add_window_view(|_, _| Card(width, height, artwork.then(|| arc.clone())));
        ui.simulate_resize(gpui::size(px(700.), px(320.)));
        ui.run_until_parked();
        ui.update(|w, cx| {
            if artwork {
                let key = ("arc", art::Kind::Small);
                assert!(cx.has_asset::<art::Art>(&key));
                let image = cx.fetch_asset::<art::Art>(&key).unwrap().unwrap();
                assert!(w.has_image_atlas_entry(&image));
                // Sprites are not included in painted_quads. Check the image
                // element itself as well as the fades, border and backdrop.
                let mut photo = invite_artwork("arc", width, height);
                let style = photo.style();
                assert_eq!(style.inset.left, Some(px(1.).into()));
                assert_eq!(style.inset.top, Some(px(1.).into()));
                assert_eq!(style.size.width, Some(px(width - 2.).into()));
                assert_eq!(style.size.height, Some(px(height - 2.).into()));
                let r = &style.corner_radii;
                assert_eq!(
                    [r.top_left, r.top_right, r.bottom_right, r.bottom_left],
                    [Some(px(15.).into()); 4]
                );
            }
            let quads = w.painted_quads();
            // GPUI splits a rounded quad into a center and four edge strips.
            // Every layer touching a corner must use the exact same arc.
            let mut corners = [0; 4];
            let bounds = quads[0].bounds;
            let r = px(16.).scale(w.scale_factor());
            for q in &quads {
                assert_eq!(q.bounds, bounds);
                let mask = q.content_mask.bounds;
                let top = mask.top() == bounds.top();
                let bottom = mask.bottom() == bounds.bottom();
                let left = mask.left() == bounds.left();
                let right = mask.right() == bounds.right();
                if !(top || bottom) || !(left || right) {
                    continue;
                }
                for (n, covered) in [top && left, top && right, bottom && left, bottom && right]
                    .into_iter()
                    .enumerate()
                {
                    corners[n] += usize::from(covered);
                }
                let c = q.corner_radii;
                assert_eq!(
                    [c.top_left, c.top_right, c.bottom_right, c.bottom_left],
                    [r; 4]
                );
            }
            assert_eq!(corners, [4; 4], "base, two fades and border only");
        });
    }
}
