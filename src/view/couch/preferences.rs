//! Settings for the ten-foot interface. Fit one complete category and keep
//! the section selector and control hints stationary between pages.
use super::*;
use crate::couch::settings::{Edit, Group, Panel, Press as SettingPress};

pub(super) fn switch(x: f32, y: f32, s: f32, on: bool, focus: bool) -> Div {
    rect(x, y - 14. * s, 49. * s, 28. * s)
        .rounded_full()
        .bg(rgb(if on {
            if focus {
                0x17754b
            } else {
                0x39885e
            }
        } else if focus {
            0x8c949e
        } else {
            0x535c6a
        }))
        .child(
            rect(if on { 24. } else { 3. } * s, 3. * s, 22. * s, 22. * s)
                .rounded_full()
                .bg(rgb(WHITE)),
        )
}

impl Launcher {
    pub(super) fn couch_preferences(
        &self,
        l: Layout,
        sheet: &Sheet,
        p: &Panel,
        cx: &mut Cx,
    ) -> Div {
        let s = l.scale.min(l.h / 735.).min(l.w / 1270.);
        let w = (l.w - 2. * l.pad).min(1220. * s);
        let x = (l.w - w) * 0.5;
        let y = (l.h - 666. * s) * 0.5;
        let side = 275. * s;
        let main = side + 48. * s;
        let right = w - main;
        let hints = self.couch_hints();
        let mut view =
            rect(0., 0., l.w, l.h)
                .occlude()
                .bg(rgb(0x0e1118))
                .child(rect(0., 0., l.w, l.h).bg(linear_gradient(
                    128.,
                    linear_color_stop(rgba(0x31486698), 0.),
                    linear_color_stop(rgba(0x0d111980), 0.66),
                )));
        let mut shell = rect(x, y, w, 666. * s)
            .child(
                rect(0., 0., side, 62. * s).flex().items_center().child(
                    svg()
                        .path("dash-srez.svg")
                        .w(px(100. * s))
                        .h(px(26. * s))
                        .text_color(rgb(WHITE)),
                ),
            )
            .child(rect(0., 77. * s, w, 1.).bg(rgba(0xffffff29)))
            .child(rect(0., 585. * s, w, 1.).bg(rgba(0xffffff29)));
        let head = if p.nested() {
            format!("{}   /   {}", p.group.label().1, sheet.title)
        } else {
            sheet.title.clone()
        };
        shell = shell.child(label(main, 31. * s, right, head, 32. * s, BOLD, WHITE));
        let mut tabs = rect(0., 100. * s, side, 460. * s);
        for (i, group) in Group::ALL.into_iter().enumerate() {
            let (symbol, text) = group.label();
            let current = group == p.group;
            let col = if current { WHITE } else { SILVER };
            let tab = rect(0., i as f32 * 65. * s, side, 58. * s)
                .rounded(px(15. * s))
                .when(current, |r| {
                    r.bg(rgba(0xffffff22)).child(
                        rect(0., 15. * s, 4. * s, 28. * s)
                            .rounded_full()
                            .bg(rgb(ICE)),
                    )
                })
                .child(glyph(
                    22. * s,
                    29. * s,
                    symbol,
                    23. * s,
                    if current { ICE } else { SILVER },
                ))
                .child(label(
                    63. * s,
                    29. * s,
                    side - 74. * s,
                    text,
                    20. * s,
                    if current { BOLD } else { MED },
                    col,
                ));
            tabs = tabs.child(control(
                format!("tv-pref-tab-{}-{i}", sheet.id),
                tab,
                Press::Preference(sheet.id, SettingPress::Section(group)),
                cx,
            ));
        }
        shell = shell.child(tabs);
        let pitch = 92. * s;
        let count = sheet.choices.len().min(5);
        let first = sheet
            .selected
            .saturating_sub(3)
            .min(sheet.choices.len() - count);
        let mut list = rect(main, 100. * s, right, pitch * 5.);
        for (n, (symbol, title, order)) in sheet.choices.iter().enumerate().skip(first).take(count)
        {
            let Order::Preference(cmd) = *order else {
                continue;
            };
            let info = &p.rows[n];
            let focus = n == sheet.selected;
            let ink = if focus { NIGHT } else { WHITE };
            let muted = if focus { 0x455165 } else { SILVER };
            let mut item = rect(0., pitch * (n - first) as f32, right, 82. * s)
                .rounded(px(16. * s))
                .bg(if focus {
                    rgb(0xf4f7fc)
                } else {
                    rgba(0xffffff10)
                });
            let mut left = 24. * s;
            if p.group == Group::Accounts {
                if let Some(path) = &info.avatar {
                    item = item.child(rect(20. * s, 17. * s, 48. * s, 48. * s).child(art::framed(
                        img(path.clone()),
                        48. * s,
                        48. * s,
                        11. * s,
                    )));
                } else {
                    item = item.child(glyph(30. * s, 41. * s, symbol, 28. * s, ink));
                }
                left = 86. * s;
            }
            let reserved = match cmd {
                Edit::Toggle(..) => 100.,
                Edit::Step(..) => 259.,
                _ if info.value.is_empty() => 70.,
                _ => 235.,
            } * s;
            // The sheet can stay open while messages arrive. Resolve by slot,
            // keeping both the value and its action arrow in fixed positions.
            let unread = info
                .account_slot
                .map_or(0, |slot| self.rt.account_unread(slot));
            let text_w = right - left - reserved - if unread > 0 { 58. * s } else { 0. };
            item = item.children(players::account_badge(
                unread,
                right - reserved,
                41. * s,
                26. * s,
            ));
            item = item.child(label(
                left,
                if info.note.is_empty() { 41. } else { 28. } * s,
                text_w,
                title.clone(),
                21. * s,
                MED,
                ink,
            ));
            if !info.note.is_empty() {
                item = item.child(label(
                    left,
                    56. * s,
                    text_w,
                    info.note.clone(),
                    16. * s,
                    REG,
                    muted,
                ));
            }
            if matches!(cmd, Edit::Step(..)) {
                let value = label(
                    right - 202. * s,
                    41. * s,
                    144. * s,
                    info.value.clone(),
                    18. * s,
                    MED,
                    ink,
                )
                .text_center();
                item = item.child(value);
                for (arrow, offset, forward) in [("left", 251., false), ("right", 55., true)] {
                    let btn = rect(right - offset * s, 18. * s, 46. * s, 46. * s)
                        .rounded_full()
                        .bg(if focus {
                            rgba(0x14203813)
                        } else {
                            rgba(0xffffff11)
                        })
                        .child(glyph(13. * s, 23. * s, arrow, 20. * s, ink));
                    item = item.child(control(
                        format!("tv-pref-arrow-{}-{n}-{forward}", sheet.id),
                        btn,
                        Press::Preference(sheet.id, SettingPress::Step(n, forward)),
                        cx,
                    ));
                }
            } else if let Edit::Toggle(_, on) = cmd {
                item = item.child(switch(right - 75. * s, 41. * s, s, on, focus));
            } else {
                let arrow = match cmd {
                    _ if info.checked => Some("check"),
                    Edit::Desktop(_) => Some("external"),
                    Edit::Pick(_) | Edit::Activate(_) => Some("right"),
                    _ => None,
                };
                if !info.value.is_empty() {
                    let dx = if arrow.is_some() { 55. } else { 25. };
                    item = item.child(
                        label(
                            right - (dx + 170.) * s,
                            41. * s,
                            170. * s,
                            info.value.clone(),
                            18. * s,
                            MED,
                            ink,
                        )
                        .text_right(),
                    );
                }
                if let Some(name) = arrow {
                    item = item.child(glyph(right - 43. * s, 41. * s, name, 21. * s, ink));
                }
            }
            list = list.child(control(
                format!("tv-pref-item-{}-{n}", sheet.id),
                item,
                Press::Sheet(sheet.id, Some(n)),
                cx,
            ));
        }
        if sheet.choices.len() > count {
            let track = 5. * pitch - 10. * s;
            let size = track * count as f32 / sheet.choices.len() as f32;
            let at = (track - size) * first as f32 / (sheet.choices.len() - count) as f32;
            list = list.child(
                rect(right + 12. * s, 0., 4. * s, track)
                    .rounded_full()
                    .bg(rgba(0xffffff19))
                    .child(rect(0., at, 4. * s, size).rounded_full().bg(rgb(SILVER))),
            );
        }
        shell = if self.motion && !self.demo {
            shell.child(list.with_animation(
                format!("tv-pref-{:?}-{}", p.group, p.nested()),
                Animation::new(std::time::Duration::from_millis(180)).with_easing(motion::smooth),
                move |node, t| {
                    node.top(px(s * (100. + (1. - t) * 9.)))
                        .opacity(0.6 + 0.4 * t)
                },
            ))
        } else {
            shell.child(list)
        };
        let mut footer = rect(0., 606. * s, w, 54. * s)
            .flex()
            .items_center()
            .justify_between();
        let mut section = row().gap(px(12. * s));
        for (key, next) in [(Pad::LB, false), (Pad::RB, true)] {
            let dest = p.group.step(next);
            section = section.child(control(
                format!("tv-pref-dir-{}-{key:?}", sheet.id),
                cap(key, hints, s, false),
                Press::Preference(sheet.id, SettingPress::Section(dest)),
                cx,
            ));
        }
        footer = footer.child(section.child(font("Разделы", 17. * s, MED, SILVER)));
        let mut actions = row().gap(px(30. * s));
        if p.loading {
            actions = actions.child(font("Синхронизация профиля…", 17. * s, MED, ICE));
        } else if let Some((_, _, Order::Preference(cmd))) = sheet.choices.get(sheet.selected) {
            if !matches!(cmd, Edit::None) {
                actions = actions.child(control(
                    format!("tv-pref-ok-{}-{}", sheet.id, sheet.selected),
                    hint_node(Pad::A, cmd.hint(), hints, s, false),
                    Press::Sheet(sheet.id, Some(sheet.selected)),
                    cx,
                ));
            }
        }
        footer = footer.child(actions.child(control(
            format!("tv-pref-back-{}", sheet.id),
            hint_node(Pad::B, "Назад", hints, s, false),
            Press::Sheet(sheet.id, None),
            cx,
        )));
        let painted = sheet.on_paint(first, count);
        view = view.child(shell.child(footer)).child(
            canvas(|_, _, _| (), move |_, _, _, _| painted())
                .absolute()
                .top_0()
                .left_0()
                .size(px(1.)),
        );
        view
    }
}
