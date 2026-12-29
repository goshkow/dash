use super::*;
use crate::messenger::reactions::{Action, COLUMNS, PAGE};
use dash_cm::reactions::{Actors, Kind, Stamp};
use std::sync::Arc;

fn reaction_icon() -> Div {
    let ink = rgb(0xc3cbd6);
    div()
        .relative()
        .size(px(16.))
        .rounded_full()
        .border_1()
        .border_color(ink)
        .child(rect(4., 4., 2., 2.).rounded_full().bg(ink))
        .child(rect(8., 4., 2., 2.).rounded_full().bg(ink))
        .child(
            rect(3., 7., 8., 4.)
                .rounded_b(px(4.))
                .border_b_1()
                .border_color(ink),
        )
}

// A reaction can only name a Steam asset. Never navigate to a URL contained
// in a conversation or attach an account token to an image request.
fn image_path(kind: &Kind) -> Option<String> {
    let code = kind.name.trim_matches(':');
    if code.is_empty()
        || code.len() > 96
        || !code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return None;
    }
    let folder = if kind.sticker { "sticker" } else { "emoticon" };
    Some(format!("/economy/{folder}/{code}"))
}

struct Picture;

impl Asset for Picture {
    type Source = Kind;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;
    fn load(
        key: Kind,
        _: &mut App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        async move {
            use image::{ImageFormat, ImageReader};
            let fail = || ImageCacheError::Asset("steam-reaction".into());
            if cfg!(any(test, feature = "previews")) {
                return Err(fail());
            }
            const LIMIT: usize = 1024 * 1024;
            let data = crate::native::fetch_progress(
                "community.fastly.steamstatic.com",
                &image_path(&key).ok_or_else(fail)?,
                false,
                Some(LIMIT + 1),
                |_| {},
            )
            .filter(|bytes| bytes.len() <= LIMIT)
            .ok_or_else(fail)?;
            let mut reader = ImageReader::new(std::io::Cursor::new(data))
                .with_guessed_format()
                .map_err(|_| fail())?;
            if !matches!(
                reader.format(),
                Some(ImageFormat::Png | ImageFormat::WebP | ImageFormat::Gif | ImageFormat::Jpeg)
            ) {
                return Err(fail());
            }
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(512);
            limits.max_image_height = Some(512);
            limits.max_alloc = Some(8 * 1024 * 1024);
            reader.limits(limits);
            let image = reader.decode().map_err(|_| fail())?;
            let mut pixels = if image.width() > 60 || image.height() > 60 {
                image.thumbnail(60, 60)
            } else {
                image
            }
            .into_rgba8();
            for pixel in pixels.pixels_mut() {
                pixel.0.swap(0, 2);
            }
            Ok(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
        }
    }
}

fn fallback(kind: &Kind, side: f32) -> Div {
    let symbol = match kind.name.trim_matches(':') {
        "steamthumbsup" => "👍",
        "steamthumbsdown" => "👎",
        "steamhappy" => "😊",
        "steamheart" => "❤️",
        "steamwow" => "😮",
        "steamfacepalm" => "🤦",
        "steamclap" => "👏",
        "steamlaugh" => "😂",
        "steamcry" => "😭",
        "steamsad" => "🙁",
        "steamstar" => "⭐",
        "steamwink" => "😉",
        _ => "",
    };
    let mark = if symbol.is_empty() {
        text(
            kind.name
                .trim_matches(':')
                .chars()
                .take(2)
                .collect::<String>(),
            side * 0.6,
            WHITE,
        )
    } else {
        text(symbol, side * 0.92, WHITE).font_family("Segoe UI Emoji")
    };
    div()
        .size(px(side))
        .flex()
        .items_center()
        .justify_center()
        .child(mark)
}

fn picture(kind: &Kind, side: f32) -> AnyElement {
    if cfg!(any(test, feature = "previews")) || image_path(kind).is_none() {
        return fallback(kind, side).into_any_element();
    }
    let key = kind.clone();
    let label = key.clone();
    img(move |w: &mut Window, cx: &mut App| w.use_asset::<Picture>(&key, cx))
        .size(px(side))
        .object_fit(ObjectFit::Contain)
        .with_fallback(move || fallback(&label, side).into_any_element())
        .into_any_element()
}

fn feedback(
    failed: bool,
    selection: Option<(&Kind, (Actors, bool))>,
) -> (Option<&'static str>, Option<String>) {
    let caption = selection.map(|(kind, (actors, pending))| {
        let action = if pending {
            "Отправка…"
        } else if actors.mine {
            "Убрать"
        } else {
            "Добавить"
        };
        format!("{action} · {}", kind.name.trim_matches(':'))
    });
    (failed.then_some("Сбой коллекции"), caption)
}

impl Messenger {
    pub(super) fn message_meta(
        &self,
        peer: Peer,
        row: &ChatMessage,
        time: String,
        cx: &Context<Self>,
    ) -> Div {
        let target = (row.timestamp, row.ordinal);
        let app = self.owner.read(cx);
        let enabled = app.can_message(peer);
        let mut bar = div()
            .flex()
            .justify_end()
            .items_center()
            .gap(px(5.))
            .mt(px(3.))
            .h(px(23.));
        let board = &self.thread.reactions;
        let mut visible = board.groups(target);
        for (kind, group) in visible.by_ref().take(3) {
            let (actors, pending) = group.shown();
            let kind = kind.clone();
            let pill = div()
                .id(format!(
                    "reaction-{}-{}-{}-{}",
                    target.0, target.1, kind.sticker, kind.name
                ))
                .h(px(23.))
                .rounded(px(11.))
                .flex()
                .gap(px(4.))
                .items_center()
                .px(px(7.))
                .bg(rgb(if actors.mine { 0x445f82 } else { 0x202329 }))
                .child(picture(&kind, 16.))
                .child(text(
                    if pending {
                        "…".into()
                    } else {
                        actors.count().to_string()
                    },
                    12.,
                    WHITE,
                ))
                .when(enabled && !pending, |d| {
                    d.cursor_pointer()
                        .hover(|d| d.bg(rgb(0x536e91)))
                        .on_click(self.chat_click(peer, cx, move |me, _, cx| {
                            me.toggle_reaction(target, kind.clone(), !actors.mine, cx)
                        }))
                });
            bar = bar.child(pill);
        }
        let hidden = visible.count();
        if enabled || app.demo {
            bar = bar.child(
                div()
                    .id(format!("open-reactions-{}-{}", target.0, target.1))
                    .h(px(22.))
                    .min_w(px(22.))
                    .rounded(px(10.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|d| d.bg(rgb(0x59606c)))
                    .when(hidden == 0, |d| {
                        d.opacity(0.)
                            .group_hover("message-bubble", |style| style.opacity(1.))
                            .child(reaction_icon())
                    })
                    .when(hidden != 0, |d| {
                        d.child(text(format!("+{hidden}"), 12., WHITE))
                    })
                    .on_click(
                        self.chat_click(peer, cx, move |me, _, cx| me.open_reactions(target, cx)),
                    ),
            );
        }
        bar.child(text(
            time,
            11.,
            if row.from_local { 0xcddbed } else { SUBTLE },
        ))
    }

    fn reaction_button(
        &self,
        peer: Peer,
        target: Stamp,
        index: usize,
        delta: i32,
        cx: &Context<Self>,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        self.chat_click(peer, cx, move |me, _, cx| {
            if me
                .thread
                .reactions
                .picker
                .as_ref()
                .is_some_and(|p| p.stamp == target && p.cursor / PAGE == index)
            {
                me.reaction_action(Action::Move(delta), cx);
            }
        })
    }

    pub(super) fn reaction_palette(
        &self,
        peer: Peer,
        width: f32,
        height: f32,
        cx: &Context<Self>,
    ) -> Div {
        let board = &self.thread.reactions;
        let Some(picker) = board.picker.as_ref().or(self.panel_motion.picker.as_ref()) else {
            return div();
        };
        let opacity = self.panel_motion.opacity();
        let target = picker.stamp;
        let ix = self
            .thread
            .rows
            .binary_search_by_key(&target, |m| (m.timestamp, m.ordinal))
            .ok();
        let quote = ix
            .map(|i| {
                let body = &self.thread.rows[i].message;
                invite::Invite::parse(body).map_or_else(
                    || body.lines().next().unwrap_or("").to_owned(),
                    |invite| invite.label(),
                )
            })
            .unwrap_or_default();
        let span = (width - 36.).min(408.);
        let cell = (span - 26.) / COLUMNS as f32;
        let page = picker.cursor / PAGE;
        let pages = picker.choices.len().div_ceil(PAGE);
        let mut panel = rect(
            (width - span) / 2.,
            (height - 196.) / 2. + (1. - opacity) * 8.,
            span,
            196.,
        )
        .occlude()
        .bg(rgb(0x26272b))
        .border_1()
        .border_color(rgb(0x4b4d51))
        .rounded(px(19.))
        .child(line(19., 20., span - 72., "Реакция", 16., WHITE).font_weight(MEDIUM))
        .child(line(19., 41., span - 55., quote, 13., SUBTLE))
        .child(
            rect(span - 43., 9., 30., 30.)
                .id("close-reaction-palette")
                .rounded(px(10.))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .hover(|d| d.bg(rgb(EDGE)))
                .child(icon("x", 16., SUBTLE))
                .on_click(
                    self.chat_click(peer, cx, |me, _, cx| me.reaction_action(Action::Close, cx)),
                ),
        );
        let (error, caption) = feedback(
            board.collection_error,
            picker
                .choices
                .get(picker.cursor)
                .map(|kind| (kind, board.status(target, kind))),
        );
        if let Some(error) = error {
            let retry = self.chat_click(peer, cx, move |me, _, cx| {
                if me
                    .thread
                    .reactions
                    .picker
                    .as_ref()
                    .is_some_and(|p| p.stamp == target)
                {
                    me.reaction_action(Action::Retry, cx);
                }
            });
            if picker.choices.is_empty() {
                panel = panel
                    .child(button("reaction-retry", 19., 125., 130., "Повторить").on_click(retry));
            } else {
                panel = panel
                    .child(line(111., 20., span - 258., error, 12., 0xf6c48d))
                    .child(
                        rect(span - 141., 7., 88., 26.)
                            .id("reaction-retry")
                            .cursor_pointer()
                            .rounded(px(9.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(rgb(0x3c3934))
                            .hover(|d| d.bg(rgb(0x524a42)))
                            .child(text("Повторить", 12., WHITE))
                            .on_click(retry),
                    );
            }
        }
        if picker.choices.is_empty() {
            let label = if board.collection_error {
                "Не удалось получить смайлы Steam"
            } else if board.ready() {
                "В коллекции пока нет смайлов или стикеров"
            } else {
                "Загружаем коллекцию Steam…"
            };
            panel = panel.child(line(19., 91., span - 35., label, 15., 0xdddddd));
        }
        for (slot, kind) in picker
            .choices
            .iter()
            .skip(page * PAGE)
            .take(PAGE)
            .enumerate()
        {
            let index = slot + page * PAGE;
            let (actors, pending) = board.status(target, kind);
            let item = kind.clone();
            let revision = self.revision;
            panel = panel.child(
                rect(
                    13. + cell * (slot % COLUMNS) as f32,
                    60. + 44. * (slot / COLUMNS) as f32,
                    cell - 4.,
                    40.,
                )
                .id(("pick-reaction", index))
                .rounded(px(11.))
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(if actors.mine { 0x395676 } else { 0x333439 }))
                .when(index == picker.cursor, |d| {
                    d.border_1().border_color(rgb(0xb9d7fb))
                })
                .child(picture(kind, 25.))
                .on_hover(cx.listener(move |me, hovered: &bool, _, cx| {
                    if *hovered && me.revision == revision {
                        if let Some(menu) = &mut me.thread.reactions.picker {
                            if menu.stamp == target
                                && menu.cursor != index
                                && menu.choices.len() > index
                            {
                                menu.cursor = index;
                                cx.notify();
                            }
                        }
                    }
                }))
                .when(!pending, |d| {
                    d.cursor_pointer()
                        .on_click(self.chat_click(peer, cx, move |me, _, cx| {
                            if me.thread.reactions.picker.as_ref().is_some_and(|p| {
                                p.stamp == target && p.choices.get(index) == Some(&item)
                            }) {
                                me.toggle_reaction(target, item.clone(), !actors.mine, cx);
                            }
                        }))
                }),
            );
        }
        if let Some(caption) = caption {
            panel = panel.child(line(
                18.,
                169.,
                span - if pages > 1 { 144. } else { 36. },
                caption,
                13.,
                0xd8d8dc,
            ));
        }
        if pages > 1 {
            panel = panel.child(
                rect(span - 102., 153., 50., 30.)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(text(format!("{} / {pages}", page + 1), 12., SUBTLE)),
            );
            for (id, x, delta, icon_name, enabled) in [
                (
                    "prev-reaction",
                    span - 130.,
                    -(PAGE as i32),
                    "left",
                    page > 0,
                ),
                (
                    "next-reaction",
                    span - 48.,
                    PAGE as i32,
                    "right",
                    page + 1 < pages,
                ),
            ] {
                panel = panel.child(
                    rect(x, 153., 30., 30.)
                        .id(id)
                        .rounded(px(10.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(icon_name, 16., if enabled { WHITE } else { 0x68696e }))
                        .when(enabled, |d| {
                            d.cursor_pointer()
                                .hover(|d| d.bg(rgb(0x46484f)))
                                .on_click(self.reaction_button(peer, target, page, delta, cx))
                        }),
                );
            }
        }
        rect(0., 0., width, height)
            .opacity(opacity)
            .child(
                rect(0., 0., width, height)
                    .id("dismiss-reactions")
                    .occlude()
                    .bg(rgba(0x08080882))
                    .on_click(
                        self.chat_click(peer, cx, |me, _, cx| {
                            me.reaction_action(Action::Close, cx)
                        }),
                    ),
            )
            .child(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::{feedback, image_path, Actors, Kind};
    #[test]
    fn a_failed_collection_preserves_both_the_retry_and_selected_action() {
        let kind = Kind {
            sticker: false,
            name: "test".into(),
        };
        for (mine, action) in [(true, "Убрать"), (false, "Добавить")] {
            let actors = Actors { mine, theirs: true };
            let (error, caption) = feedback(true, Some((&kind, (actors, false))));
            assert!(error.is_some());
            assert!(caption.unwrap().starts_with(action));
        }
        assert_eq!(feedback(true, None), (Some("Сбой коллекции"), None));
    }

    #[test]
    fn reaction_images_are_limited_to_steam_asset_names() {
        let item = |name: &str| Kind {
            name: name.into(),
            sticker: false,
        };
        assert_eq!(
            image_path(&item(":Cat_2:")).as_deref(),
            Some("/economy/emoticon/Cat_2")
        );
        for bad in [
            "..",
            "hi/there",
            "x%2fy",
            ":../:",
            "https://example.com",
            "\\evil",
            "  ",
        ] {
            assert!(image_path(&item(bad)).is_none());
        }
    }
}
