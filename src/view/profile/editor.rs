//! Profile editing stays inside the same DASH surface as the public profile.
use super::*;
use crate::profile::editor::{Destination, Tab};

mod avatar;
mod exhibits;
mod formatting;
mod general;
mod group;
mod markup;
mod modifier;
mod privacy;
mod style;

fn header_name(tab: Tab) -> &'static str {
    match tab {
        Tab::General => "Основные сведения",
        Tab::Avatar => "Аватар и рамка",
        Tab::Exhibits => "Управление витринами",
        _ => tab.label(),
    }
}

impl Launcher {
    fn editor_section(&self, w: f32, viewport: std::ops::Range<f32>, cx: &mut Cx) -> (Div, f32) {
        let tab = self.rt.decorations.editor.tab;
        match tab {
            Tab::General => {
                let (name, hn) = if self.rt.steam.persona.is_some() && self.editor_can_rename() {
                    self.steam_name_panel(w, 0., cx)
                } else {
                    (
                        rect(0., 0., w, 44.)
                            .rounded(px(7.))
                            .bg(rgba(0xffffff0b))
                            .child(label(
                                12.,
                                22.,
                                w - 24.,
                                self.rt.steam.name.clone(),
                                16.,
                                MED,
                                WHITE,
                            )),
                        44.,
                    )
                };
                if self.name_edit().is_some() {
                    return (name, hn);
                }
                let (info, hi) = self.general_panel(w, cx);
                let height = hn + hi + 18.;
                (
                    rect(0., 0., w, height)
                        .child(name)
                        .child(info.top(px(hn + 18.))),
                    height,
                )
            }
            Tab::Avatar => self.avatar_panel(w, cx),
            Tab::Group | Tab::Location => self.group_panel(w, tab == Tab::Location, cx),
            Tab::Badge => self.badge_panel(w, cx),
            Tab::Theme => self.theme_panel(w, cx),
            Tab::Privacy => self.privacy_panel(w, cx),
            Tab::Exhibits => self.exhibits_panel(w, viewport, cx),
            Tab::Modifier => self.modifier_panel(w, cx),
            Tab::Background | Tab::Mini => unreachable!("wardrobe uses its own page"),
        }
    }

    pub(super) fn steam_editor_page(&self, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let state = &self.rt.decorations.editor;
        let rev = self.editor_revision();
        let full = w.min(1040.);
        let x = ((w - full) / 2.).floor();
        let compact = full < 665.;
        let gap = if compact { 10. } else { 18. };
        let nav = if compact {
            full
        } else {
            (full * 0.252).clamp(190., 240.)
        };
        let pad = if full < 800. { 16. } else { 24. };
        let panel_w = if compact { full } else { full - nav - gap };
        let inside = panel_w - pad * 2.;
        let top = 28.;
        let mut frame = rect(x, 0., full, h)
            .child(visitor::profile_back("editor-back", 0., top, cx))
            .child(label(
                visitor::BACK_SPACE,
                top + 18.,
                full - visitor::BACK_SPACE,
                "Редактировать профиль",
                if compact { 20. } else { 25. },
                MED,
                WHITE,
            ));

        let cols = if compact {
            if full >= 530. {
                3
            } else {
                2
            }
        } else {
            1
        };
        let name_h = if compact { 0. } else { 84. };
        let row_h = if compact { 35. } else { 39. };
        let side_h = name_h + Tab::ALL.len().div_ceil(cols) as f32 * row_h + 18.;
        let y = top + 60.;
        let mut side = rect(0., y, nav, side_h)
            .rounded(px(12.))
            .bg(rgba(0x101822ed));
        if !compact {
            let face = self
                .steam_portrait(self.rt.steam.id.unwrap_or_default(), 48.)
                .unwrap_or_else(|| {
                    rect(0., 0., 48., 48.)
                        .bg(rgb(0x233d51))
                        .rounded(px(8.))
                        .child(glyph(11., 24., "steam", 26., WHITE))
                });
            side = side
                .child(rect(18., 18., 48., 48.).child(face))
                .child(label(
                    80.,
                    32.,
                    nav - 94.,
                    self.rt.steam.name.clone(),
                    16.,
                    MED,
                    WHITE,
                ))
                .child(label(80., 54., nav - 94., "Steam", 13., REG, 0x93afc5))
                .child(rect(16., name_h, nav - 32., 1.).bg(rgba(0xffffff19)));
        }
        let cell = (nav - 16.) / cols as f32;
        for (i, tab) in Tab::ALL.into_iter().enumerate() {
            let selected = tab == state.tab;
            let tx = 8. + (i % cols) as f32 * cell;
            let ty = 9. + name_h + (i / cols) as f32 * row_h;
            let tile = rect(tx, ty, cell - 2., row_h - 3.)
                .rounded(px(7.))
                .when(selected, |d| {
                    d.bg(rgba(0x4d95c551)).child(
                        rect(0., 6., 3., row_h - 15.)
                            .rounded(px(1.5))
                            .bg(rgb(0x67c1f5)),
                    )
                })
                .child(label(
                    if compact { 9. } else { 14. },
                    (row_h - 3.) / 2.,
                    cell - 22.,
                    tab.label(),
                    if compact { 13. } else { 14. },
                    if selected { MED } else { REG },
                    if selected { WHITE } else { 0xc3d3e2 },
                ));
            let disabled =
                state.saving() || self.name_edit().is_some_and(|e| e.step == Step::Sending);
            side = side.child(tile.id(format!("edit-section-{i}")).when(
                !selected && !disabled,
                |d| {
                    d.cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff17)))
                        .on_click(cx.listener(move |me, _, _, cx| {
                            if me.editor_revision() == rev {
                                me.navigate_editor(Destination::Tab(tab), false, cx);
                            }
                        }))
                },
            ));
        }
        frame = frame.child(side);
        let panel_x = if compact { 0. } else { nav + gap };
        let panel_y = y + if compact { side_h + gap } else { 0. };
        let body_top = pad + 53.;
        let visible = self.scroll - panel_y - body_top;
        let (body, body_h) = self.editor_section(inside, visible..visible + h, cx);
        let panel_h = body_h + pad * 2. + 53.;
        let section = rect(panel_x, panel_y, panel_w, panel_h)
            .rounded(px(12.))
            .bg(rgba(0x101822ed))
            .child(label(
                pad,
                pad + 10.,
                inside,
                header_name(state.tab),
                21.,
                MED,
                WHITE,
            ))
            .child(rect(pad, pad + 35., inside, 1.).bg(rgba(0x8dbfe040)))
            .child(body.left(px(pad)).top(px(body_top)));
        frame = frame.child(section);
        if let Some(dest) = state.discard {
            let dw = (full - 24.).min(454.);
            let mut dialog = rect((full - dw) * 0.5, (h * 0.36).min(248.), dw, 157.)
                .occlude()
                .bg(rgb(0x192735))
                .rounded(px(15.))
                .child(label(
                    22.,
                    32.,
                    dw - 44.,
                    "Не сохранять изменения?",
                    20.,
                    MED,
                    WHITE,
                ))
                .child(label(
                    22.,
                    65.,
                    dw - 44.,
                    "Черновик этого раздела будет удалён.",
                    15.,
                    REG,
                    SOFT,
                ));
            for (i, caption) in ["Остаться", "Не сохранять"].into_iter().enumerate()
            {
                let bw = (dw - 52.) / 2.;
                dialog = dialog.child(
                    rect(20. + (bw + 12.) * i as f32, 96., bw, 40.)
                        .rounded(px(8.))
                        .bg(rgb(if i == 0 { 0x357cb2 } else { 0x354557 }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(font(caption, 14., MED, WHITE))
                        .id(format!("edit-leave-{i}"))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(0x4583b6)))
                        .on_click(cx.listener(move |me, _, _, cx| {
                            if me.editor_revision() == rev
                                && me.rt.decorations.editor.discard == Some(dest)
                            {
                                if i == 0 {
                                    me.rt.decorations.editor.discard = None;
                                } else {
                                    me.navigate_editor(dest, true, cx);
                                }
                                cx.notify();
                            }
                        })),
                );
            }
            frame = frame.child(
                rect(-x, self.scroll, w, h)
                    .occlude()
                    .bg(rgba(0x040910aa))
                    .child(dialog.left(px((w - dw) * 0.5))),
            );
        }
        (
            rect(0., 0., w, h).child(frame),
            (panel_y + panel_h).max(y + side_h) + 40.,
        )
    }
}
