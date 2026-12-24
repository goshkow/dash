use super::*;
use GameAction as G;

pub(super) fn contextual(button: Button, i: usize, cx: &mut Cx) -> Button {
    button.on_mouse_down(
        MouseButton::Right,
        cx.listener(move |a, e: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            a.studio.menu_at = (e.position.x.into(), e.position.y.into());
            a.studio.menu_more = false;
            a.studio.hover = None;
            a.act(A::Show(D::Context(i)), cx);
        }),
    )
}

impl Launcher {
    pub(super) fn context_menu(&self, i: usize, w: f32, h: f32, cx: &mut Cx) -> Div {
        let g = &self.games[i];
        let pending = self.rt.starting.contains(&g.uid);
        let private = self.rt.prefs.private.contains(&g.uid);
        let action = |a| A::Ui(Cmd::Game(i, a));
        let mut rows = vec![];
        if pending {
            rows.push(("Отменить запуск", "x", action(G::Cancel)));
        } else if let Some(index) = self.transfer_for(g) {
            let (name, icon) = self.rt.transfers[index].phase.command();
            rows.push((name, icon, A::Ui(Cmd::Transfer(index))));
        } else if !self.is_playing(g) {
            rows.push((
                if !g.owned {
                    "В магазин"
                } else if g.installed() {
                    "Играть"
                } else {
                    "Установить"
                },
                if g.installed() { "play" } else { "download" },
                action(G::Launch),
            ));
        }
        rows.push(("Об игре", "info", A::Go(P::Game(i))));
        if g.owned {
            rows.push((
                if g.favorite {
                    "Убрать из избранного"
                } else {
                    "В избранное"
                },
                if g.favorite { "heart_on" } else { "heart" },
                A::Favorite(i),
            ));
            rows.push(("Папки", "folder", A::Show(D::Albums(i))));
            rows.push(("Скрыть из библиотеки", "eye-off", action(G::Hide)));
            rows.push((
                if private {
                    "Показывать активность"
                } else {
                    "Приватная в DASH"
                },
                if private { "check" } else { "lock" },
                action(G::Private),
            ));
            if g.installed() {
                rows.push(("Локальные файлы", "folder", action(G::Files)));
            }
        }
        if g.store != Store::Local {
            rows.push((
                if g.store == Store::Steam {
                    "Открыть в Steam"
                } else {
                    "Открыть в Epic Games"
                },
                g.store.icon(),
                action(G::Client),
            ));
        }
        if g.owned {
            rows.push(("Свойства", "gear", action(G::Properties)));
            if g.installed() && !pending && !self.is_playing(g) {
                rows.push((
                    if g.store == Store::Local {
                        "Убрать ярлык"
                    } else {
                        "Удалить игру"
                    },
                    "bin",
                    A::Show(D::Delete(i)),
                ));
            }
        }
        let (mx, my) = self.studio.menu_at;
        let width = 258.;
        let height = rows.len() as f32 * 37. + 16.;
        let (x, y) = (mx.clamp(8., w - width - 8.), my.clamp(32., h - height - 8.));
        let offset = 6. * (1. - self.popup_opacity());
        let mut menu = panel(x, y + offset, width, height, 16.)
            .occlude()
            .bg(rgb(0x252525))
            .border_color(rgba(0xffffff16))
            .shadow_lg();
        let mut group_y = y;
        for (n, (title, ic, cmd)) in rows.into_iter().enumerate() {
            let group = matches!(cmd, A::Show(D::Albums(_)));
            let active = group && self.studio.menu_more;
            let primary = n == 0 && !self.is_playing(g);
            let col = if primary {
                BG
            } else if ic == "bin" {
                0xffaaaa
            } else {
                WHITE
            };
            let top = 7. + n as f32 * 37.;
            if group {
                group_y += top;
            }
            let row = rect(7., top, width - 16., 35.)
                .rounded(px(9.))
                .bg(rgb(if primary {
                    WHITE
                } else if active {
                    0x393939
                } else {
                    0x252525
                }))
                .child(glyph(11., 17.5, ic, 17., col))
                .child(label(39., 17.5, width - 68., title, 14., MED, col))
                .when(group, |el| {
                    el.child(glyph(width - 44., 17.5, "right", 16., SOFT))
                });
            menu = menu.child(
                click(format!("menu-{n}"), row, cmd, cx)
                    .on_hover(cx.listener(move |a, inside: &bool, _, cx| {
                        if *inside && a.studio.menu_more != group {
                            a.studio.menu_more = group;
                            cx.notify();
                        }
                    }))
                    .hover(move |e| e.bg(rgb(if primary { 0xdddddd } else { 0x393939 }))),
            );
        }
        let mut layer = rect(0., 0., w, h)
            .child(
                click("dismiss-menu", rect(0., 0., w, h).occlude(), A::Dismiss, cx)
                    .cursor_default()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|app, _, _, cx| app.act(A::Dismiss, cx)),
                    ),
            )
            .child(menu);
        if self.studio.menu_more {
            let shelves: Vec<_> = self
                .studio
                .shelves
                .iter()
                .enumerate()
                .filter(|(_, s)| s.special == 0)
                .collect();
            let sh = ((shelves.len() + 1) as f32 * 38. + 16.)
                .min(h - 56.)
                .min(385.);
            let sx = if x + width + 245. < w {
                x + width - 1.
            } else {
                x - 240.
            };
            let mut list = div()
                .id("context-groups")
                .absolute()
                .left(px(7.))
                .top(px(7.))
                .w(px(226.))
                .h(px(sh - 14.))
                .overflow_y_scroll();
            for (n, s) in shelves {
                let yes = s.items.contains(&i);
                list = list.child(
                    click(
                        format!("context-member-{n}"),
                        div()
                            .relative()
                            .rounded(px(9.))
                            .w(px(224.))
                            .h(px(37.))
                            .mb(px(1.))
                            .child(glyph(9., 18., if yes { "x" } else { "plus" }, 16., SOFT))
                            .child(label(35., 18., 181., s.name.clone(), 14., MED, WHITE)),
                        action(G::Group(n)),
                        cx,
                    )
                    .hover(|el| el.bg(rgb(0x383838))),
                );
            }
            list = list.child(
                click(
                    "create-from-card",
                    div()
                        .relative()
                        .w(px(224.))
                        .h(px(37.))
                        .rounded(px(9.))
                        .child(glyph(9., 18., "plus", 16., WHITE))
                        .child(label(35., 18., 180., "Новая папка", 14., MED, WHITE)),
                    action(G::Create),
                    cx,
                )
                .hover(|s| s.bg(rgb(0x383838))),
            );
            layer = layer.child(
                panel(sx, group_y.min(h - sh - 10.), 241., sh, 14.)
                    .occlude()
                    .shadow_lg()
                    .child(list),
            );
        }
        layer
    }
}
