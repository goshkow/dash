use super::super::*;
use crate::profile::avatar_file::{Crop, Phase};
use crate::profile::editor::Tab;

const BLUE: u32 = 0x67c1f5;
const LARGE: f32 = 184.;

fn control(
    id: &'static str,
    [x, y, w]: [f32; 3],
    title: &'static str,
    primary: bool,
    enabled: bool,
    cx: &mut Cx,
    action: impl Fn(&mut Launcher, &mut Cx) + 'static,
) -> Button {
    let d = rect(x, y, w, 36.)
        .rounded(px(7.))
        .bg(if primary {
            rgb(0x1571b7)
        } else {
            rgba(0xffffff16)
        })
        .flex()
        .items_center()
        .justify_center()
        .child(font(title, 14., MED, WHITE))
        .id(id);
    if !enabled {
        return d.opacity(0.45);
    }
    d.cursor_pointer()
        .hover(move |el| el.bg(rgb(if primary { 0x2186ce } else { 0x3b4c5d })))
        .active(|el| el.opacity(0.72))
        .on_click(cx.listener(move |me, _, _, cx| {
            cx.stop_propagation();
            if me.editor_open()
                && me.popup == D::None
                && me.rt.decorations.editor.tab == Tab::Avatar
                && me.rt.decorations.editor.discard.is_none()
                && !me.wardrobe_open()
            {
                action(me, cx);
            }
        }))
}

impl Launcher {
    fn avatar_sample(&self, side: f32, cx: &mut Cx) -> Div {
        let state = &self.rt.decorations.editor.avatar;
        let owner = self.rt.steam.id.unwrap_or_default();
        let mut photo = rect(0., 0., side, side).bg(rgb(0x1b2838));
        if let Some(image) = state.preview() {
            photo = photo.child(art::framed(img(image), side, side, 0.));
        } else if let Some(existing) = self.steam_portrait_with_radius(owner, side, 0.) {
            photo = photo.child(existing);
        } else {
            photo = photo.child(glyph(side * 0.25, side * 0.5, "person", side * 0.5, SOFT));
        }
        if side != LARGE || !state.dirty() || !matches!(state.phase, Phase::Idle | Phase::Cropping)
        {
            return photo;
        }
        photo
            .cursor(if state.dragging.is_some() {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|me, e: &MouseDownEvent, _, cx| {
                    me.rt.decorations.editor.avatar.dragging =
                        Some((e.position.x.into(), e.position.y.into()));
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|me, e: &MouseMoveEvent, _, cx| {
                if e.pressed_button == Some(MouseButton::Left) {
                    me.pan_avatar_file(e.position.x.into(), e.position.y.into(), LARGE, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|me, _, _, cx| {
                    if me.rt.decorations.editor.avatar.dragging.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|me, _, _, cx| {
                    if me.rt.decorations.editor.avatar.dragging.take().is_some() {
                        cx.notify();
                    }
                }),
            )
    }

    pub(super) fn avatar_panel(&self, w: f32, cx: &mut Cx) -> (Div, f32) {
        let state = &self.rt.decorations.editor.avatar;
        let draft = state.dirty();
        let idle = state.phase == Phase::Idle;
        let wide = w >= 620.;
        let x = if wide { 8. } else { (w - 332.) / 2. };
        let (ax, ay) = if wide { (364., 65.) } else { (0., 278.) };
        let aw = w - ax;
        let bottom = if wide {
            276.
        } else {
            ay + if draft { 156. } else { 125. }
        };
        let note = if draft {
            68.
        } else if state.error.is_some() || state.preview().is_some() {
            36.
        } else {
            0.
        };
        let wardrobe = bottom + note + 14.;
        let h = wardrobe + if w < 415. { 124. } else { 81. };
        let name = if self.rt.steam.name.is_empty() {
            self.rt.steam.id.unwrap_or_default().to_string()
        } else {
            self.rt.steam.name.clone()
        };
        let title = if draft {
            "Предпросмотр"
        } else {
            "Текущий аватар"
        };
        let mut panel = rect(0., 0., w, h).child(label(
            0.,
            14.,
            w,
            format!("{title} · {name}"),
            16.,
            MED,
            WHITE,
        ));
        for (i, (dx, side, caption)) in [
            (0., LARGE, "184 × 184"),
            (212., 64., "64 × 64"),
            (294., 32., "32 × 32"),
        ]
        .into_iter()
        .enumerate()
        {
            panel = panel
                .child(
                    rect(x + dx, 229. - side, side, side)
                        .id(("avatar-size", i))
                        .child(self.avatar_sample(side, cx)),
                )
                .child(
                    label(
                        x + dx + side * 0.5 - 32.,
                        249.,
                        64.,
                        caption,
                        12.,
                        REG,
                        SOFT,
                    )
                    .text_align(TextAlign::Center),
                );
        }
        let choose = match state.phase {
            Phase::Choosing => "Открываем файл…",
            _ if draft => "Выбрать другой файл",
            _ => "Выбрать изображение",
        };
        panel = panel.child(control(
            "avatar-pick",
            [ax, ay, aw],
            choose,
            !draft,
            idle,
            cx,
            Launcher::pick_avatar_file,
        ));
        if draft {
            let crop = state.crop();
            let edit = idle || state.phase == Phase::Cropping;
            let y = ay + 77.;
            panel = panel
                .child(label(
                    ax,
                    ay + 57.,
                    aw,
                    "Сдвиньте фото в большом квадрате",
                    13.,
                    REG,
                    SOFT,
                ))
                .child(control(
                    "avatar-minus",
                    [ax, y, 36.],
                    "−",
                    false,
                    edit && crop.zoom > 1.,
                    cx,
                    |app, cx| adjust(app, -0.25, cx),
                ))
                .child(
                    label(
                        ax + 36.,
                        y + 18.,
                        68.,
                        format!("{:.0}%", crop.zoom * 100.),
                        14.,
                        MED,
                        WHITE,
                    )
                    .text_align(TextAlign::Center),
                )
                .child(control(
                    "avatar-plus",
                    [ax + 104., y, 36.],
                    "+",
                    false,
                    edit && crop.zoom < 4.,
                    cx,
                    |app, cx| adjust(app, 0.25, cx),
                ))
                .child(control(
                    "avatar-reset",
                    [ax + 151., y, aw - 151.],
                    "Сбросить",
                    false,
                    edit && crop != Crop::default(),
                    cx,
                    |app, cx| app.crop_avatar_file(Crop::default(), cx),
                ))
                .child(label(
                    ax,
                    y + 57.,
                    aw,
                    "Файл для Steam · JPG, 512 × 512",
                    12.,
                    REG,
                    SOFT,
                ));
        } else {
            for (i, hint) in [
                "Рекомендуем квадрат от 184 × 184",
                "JPG, PNG, GIF или WebP до 16 МБ",
                "Из анимации берём первый кадр",
            ]
            .into_iter()
            .enumerate()
            {
                panel = panel.child(label(
                    ax,
                    ay + 60. + 22. * i as f32,
                    aw,
                    hint,
                    13.,
                    REG,
                    SOFT,
                ));
            }
        }
        if let Some(error) = state.error {
            panel = panel.child(label(0., bottom + 7., w, error, 13., MED, 0xffaaa3));
        } else if !draft && state.preview().is_some() {
            panel = panel.child(label(
                0.,
                bottom + 7.,
                w,
                "Аватар сохранён в Steam",
                14.,
                MED,
                GREEN,
            ));
        }
        if draft {
            let revision = self.editor_revision();
            let serial = state.serial;
            let caption = if state.saving() {
                "Сохраняем…"
            } else {
                "Сохранить в Steam"
            };
            panel = panel
                .child(control(
                    "avatar-cancel",
                    [w - 284., bottom + 24., 100.],
                    "Отмена",
                    false,
                    !state.saving(),
                    cx,
                    |app, cx| app.rt.decorations.editor.avatar.discard(cx),
                ))
                .child(control(
                    "avatar-save",
                    [w - 174., bottom + 24., 174.],
                    caption,
                    true,
                    idle,
                    cx,
                    move |app, cx| app.save_avatar_file(revision, serial, cx),
                ));
        }
        panel = panel
            .child(rect(0., wardrobe, w, 1.).bg(rgba(0xffffff1c)))
            .child(label(
                0.,
                wardrobe + 24.,
                w,
                "Предметы Steam",
                14.,
                MED,
                BLUE,
            ));
        let slot_w = if w < 415. { w } else { (w - 10.) / 2. };
        let frame = if w < 415. {
            [0., wardrobe + 85., w]
        } else {
            [slot_w + 10., wardrobe + 41., slot_w]
        };
        panel = panel
            .child(control(
                "avatar-animated",
                [0., wardrobe + 41., slot_w],
                "Анимированный аватар",
                false,
                idle,
                cx,
                |app, cx| app.open_editor_slot(Slot::Avatar, cx),
            ))
            .child(control(
                "avatar-frame",
                frame,
                "Рамка аватара",
                false,
                idle,
                cx,
                |app, cx| app.open_editor_slot(Slot::Frame, cx),
            ));
        (panel, h)
    }
}

fn adjust(app: &mut Launcher, delta: f32, cx: &mut Cx) {
    let mut crop = app.rt.decorations.editor.avatar.crop();
    crop.zoom = (crop.zoom + delta).clamp(1., 4.);
    app.crop_avatar_file(crop, cx);
}
