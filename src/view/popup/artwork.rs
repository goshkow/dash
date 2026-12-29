use super::*;
use crate::artwork::{Edit, Screen, Slot};
mod gallery;

fn action(edit: Edit) -> A {
    A::Artwork(edit)
}

impl Launcher {
    pub(super) fn artwork_popup(&self, w: f32, h: f32, cx: &mut Cx) -> Div {
        let a = &self.artwork;
        let Some(g) = self.games.get(a.i) else {
            return div();
        };
        let title = if a.screen == Screen::Home {
            "Оформление игры".to_owned()
        } else {
            format!("SteamGridDB   /   {}", a.slot.title())
        };
        let scrim = click(
            "artwork-scrim",
            rect(0., 0., w, h).bg(rgba(0x000000ae)).occlude(),
            A::Dismiss,
            cx,
        )
        .cursor_default();
        let mut d = panel(
            ((w - 820.) * 0.5).round(),
            ((h - 530.) * 0.5).round(),
            820.,
            530.,
            21.,
        )
        .occlude()
        .bg(rgb(0x202020))
        .border_color(rgb(0x414141))
        .child(round("artwork-back", 26., 23., 36., "back", A::Back, cx))
        .child(label(78., 31., 630., title, 22., BOLD, WHITE))
        .child(label(79., 56., 642., g.title.clone(), 14., REG, SOFT))
        .child(round("artwork-close", 758., 23., 36., "x", A::Dismiss, cx));
        d = if a.screen == Screen::Home {
            self.artwork_main(d, g, cx)
        } else {
            self.artwork_gallery(d, cx)
        };
        if a.busy || a.error.is_some() {
            d = d.child(label(
                26.,
                508.,
                768.,
                a.error.unwrap_or(a.status),
                13.,
                MED,
                if a.error.is_some() { 0xffaca6 } else { SOFT },
            ));
        }
        rect(0., 0., w, h).child(scrim).child(d)
    }

    fn artwork_main(&self, mut d: Div, g: &Game, cx: &mut Cx) -> Div {
        let a = &self.artwork;
        let slot = a.slot;
        for (n, item) in Slot::ALL.into_iter().enumerate() {
            d = d.child(
                chip(
                    format!("art-tab-{n}"),
                    26. + 194. * n as f32,
                    85.,
                    186.,
                    item.title(),
                    slot == item,
                    action(Edit::Tab(item)),
                    cx,
                )
                .when(a.custom(item), |b| {
                    b.child(glyph(155., 18.5, "check", 15., GREEN))
                }),
            );
        }
        let (detail, hint) = match slot {
            Slot::Cover => ("Вертикальная, 2:3", "Например, 600 × 900 пикселей"),
            Slot::Hero => ("Широкоформатный фон", "До 3840 × 2160 пикселей"),
            Slot::Logo => ("На прозрачном фоне", "PNG или WebP с прозрачностью"),
            Slot::Icon => ("Значок игры и ярлыка", "Квадрат, до 512 × 512 пикселей"),
        };
        d = d
            .child(self.artwork_preview(g))
            .child(label(519., 159., 273., detail, 18., BOLD, WHITE))
            .child(label(519., 185., 273., hint, 14., REG, SOFT))
            .child(btn(
                "art-file",
                519.,
                216.,
                275.,
                45.,
                "Выбрать файл",
                "folder",
                action(Edit::File),
                cx,
            ))
            .child(btn(
                "art-grid",
                519.,
                271.,
                275.,
                45.,
                "SteamGridDB",
                "grid",
                action(Edit::Browse),
                cx,
            ))
            .child(label(
                519.,
                345.,
                275.,
                "PNG, JPG, WebP, ICO или GIF до 32 МБ",
                13.,
                REG,
                SOFT,
            ))
            .child(label(
                519.,
                365.,
                275.,
                "У GIF используется первый кадр",
                13.,
                REG,
                SOFT,
            ))
            .child(rect(26., 426., 768., 1.).bg(rgb(0x393939)));
        if a.custom(slot) {
            d = d.child(
                btn(
                    "art-reset",
                    519.,
                    380.,
                    275.,
                    34.,
                    "Вернуть стандартное",
                    "refresh",
                    action(Edit::Reset),
                    cx,
                )
                .bg(rgb(0x252525)),
            );
        }
        if g.installed() && !self.needs_choice(a.i) {
            let text = if a.dirty() {
                "Сохранить и создать ярлык"
            } else {
                "Создать ярлык на рабочем столе"
            };
            d = d.child(btn(
                "art-shortcut",
                26.,
                446.,
                309.,
                42.,
                text,
                "external",
                action(Edit::Shortcut),
                cx,
            ));
        }
        d = d.child(btn(
            "art-cancel",
            490.,
            446.,
            133.,
            42.,
            "Отмена",
            "",
            A::Dismiss,
            cx,
        ));
        let save = rect(634., 446., 160., 42.)
            .rounded(px(11.))
            .flex()
            .items_center()
            .justify_center();
        if a.dirty() && !a.busy {
            d.child(
                click(
                    "art-save",
                    save.bg(rgb(WHITE)).child(font("Сохранить", 15., BOLD, BG)),
                    action(Edit::Save),
                    cx,
                )
                .hover(|b| b.bg(rgb(0xdddddd))),
            )
        } else {
            d.child(
                save.bg(rgb(0x343434))
                    .child(font("Сохранить", 15., MED, 0x939393)),
            )
        }
    }

    fn artwork_preview(&self, g: &Game) -> Div {
        let a = &self.artwork;
        let slot = a.slot;
        let key = |s: Slot| a.preview[s as usize].unwrap_or(g.key);
        let (w, h) = (470., 274.);
        let mut preview = rect(26., 139., w, h)
            .rounded(px(14.))
            .overflow_hidden()
            .bg(rgb(0x141414));
        if slot == Slot::Hero {
            return preview.child(art::picture(key(slot), Hero, w, h, 14.));
        }
        preview = preview
            .child(art::picture(
                key(Slot::Hero),
                if slot == Slot::Logo { Hero } else { Soft },
                w,
                h,
                14.,
            ))
            .child(
                rect(0., 0., w, h)
                    .rounded(px(14.))
                    .bg(rgba(if slot == Slot::Logo {
                        0x00000066
                    } else {
                        0x101010a6
                    })),
            );
        match slot {
            Slot::Cover => preview.child(
                rect(156., 18., 158., 237.)
                    .rounded(px(11.))
                    .bg(rgb(0x262626))
                    .child(art::picture(key(slot), Cover, 158., 237., 11.)),
            ),
            Slot::Logo => {
                let mut sample = g.clone();
                sample.artwork = a.preview;
                preview
                    .child(rect(55., 56., 360., 162.).child(game_logo(&sample, 360., 162., true)))
            }
            Slot::Icon => preview
                .child(rect(179., 61., 112., 112.).child(art::picture(
                    key(slot),
                    slot.kind(g.steam),
                    112.,
                    112.,
                    17.,
                )))
                .child(label(16., 205., 438., g.title.clone(), 18., BOLD, WHITE).text_center()),
            Slot::Hero => unreachable!(),
        }
    }
}
