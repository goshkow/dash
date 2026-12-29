use super::*;
use crate::accounts::profiles::Card;

fn initials(name: &str) -> String {
    let text: String = name
        .split_whitespace()
        .filter_map(|word| word.chars().find(|c| c.is_alphanumeric()))
        .take(2)
        .flat_map(char::to_uppercase)
        .take(2)
        .collect();
    if text.is_empty() {
        "?".into()
    } else {
        text
    }
}

pub(super) fn portrait(card: &Card, size: f32) -> Div {
    let radius = (size * 0.19).round();
    let base = div()
        .relative()
        .size(px(size))
        .rounded(px(radius))
        .overflow_hidden()
        .flex()
        .justify_center()
        .items_center();
    if let Some(file) = &card.avatar {
        return base.child(art::framed(img(file.clone()), size, size, radius));
    }
    let colors = [0x345570, 0x57416b, 0x2a645d, 0x774445, 0x66513b, 0x3c4773];
    let seed = card
        .name
        .bytes()
        .fold(0usize, |n, b| n.wrapping_mul(31).wrapping_add(b as usize));
    base.bg(rgb(colors[seed % colors.len()]))
        .child(fade(size, size, 145., 0xffffff20, 0x00000030, 1.).rounded(px(radius)))
        .child(font(
            initials(&card.name),
            (size * 0.37).round(),
            MED,
            WHITE,
        ))
}

fn badge_size(count: usize, size: f32) -> Option<(f32, f32)> {
    if count == 0 {
        return None;
    }
    let width = if count > 9 { 1.5 * size } else { size };
    Some((width + 0.2 * size, 1.2 * size))
}

// Frame the existing numeric pill so it stays legible on a bright avatar
// and on the selected white row in Big Picture.
pub(super) fn account_badge(count: usize, right: f32, mid: f32, size: f32) -> Option<Div> {
    let (width, height) = badge_size(count, size)?;
    Some(
        rect(right - width, mid - height * 0.5, width, height)
            .rounded_full()
            .bg(rgb(SIDE))
            .flex()
            .items_center()
            .justify_center()
            .child(social::nav_unread(count, size)),
    )
}

fn account_tile(
    card: &Card,
    width: f32,
    game: Option<usize>,
    scope: Option<crate::install::play::Scope>,
    request: Option<crate::install::Request>,
    cx: &mut Cx,
) -> Button {
    let size = (width - 34.).min(108.);
    let x = (width - size) * 0.5;
    let outline = if card.selected {
        0xffffffe8
    } else {
        0xffffff00
    };
    let face = rect(x, 12., size, size)
        .child(portrait(card, size))
        .child(cover_outline(size, size, size * 0.19))
        .child(
            rect(-5., -5., size + 10., size + 10.)
                .rounded(px(size * 0.19 + 5.))
                .border_2()
                .border_color(rgba(outline)),
        )
        .child(
            rect(size - 25., size - 25., 34., 34.)
                .rounded_full()
                .bg(rgb(SIDE))
                .child(glyph(7., 17., card.store.icon(), 20., WHITE)),
        )
        .when(game.is_none(), |face| {
            face.children(account_badge(card.unread, size + 9., 5., 22.))
        });
    let button = div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(size + 82.))
        .rounded(px(18.))
        .child(face)
        .child(
            label(
                6.,
                size + 39.,
                width - 12.,
                card.name.clone(),
                16.,
                MED,
                WHITE,
            )
            .text_align(TextAlign::Center),
        )
        .child(
            label(
                6.,
                size + 61.,
                width - 12.,
                card.status.clone(),
                13.,
                REG,
                MUTED,
            )
            .text_align(TextAlign::Center),
        );
    let cmd = game.map_or(Cmd::Activate(card.slot), |i| Cmd::UseOwner(i, card.slot));
    bound_click(
        format!("pick-account-{}", card.slot),
        button,
        A::Ui(cmd),
        cx,
        None,
        move |app| {
            if let Some(i) = game {
                let scope = scope?;
                if app.owner_source(i)?.0 != scope.source
                    || app.play_scope(i, scope.source) != Some(scope)
                    || app.rt.accounts.pending_install.as_ref().map(|(r, _)| *r) != request
                {
                    return None;
                }
            }
            Some(A::Ui(cmd))
        },
    )
    .hover(|s| s.bg(rgba(0xffffff0d)))
}

fn balance_row(card: &Card, width: f32, cx: &mut Cx) -> Div {
    let known = card.balance.is_some();
    let amount_width = (width * 0.32).min(202.);
    let amount_x = width - 173. - amount_width;
    let note = card.balance_note.as_deref();
    let mut item = div()
        .relative()
        .w(px(width))
        .h(px(76.))
        .flex_none()
        .mb(px(8.))
        .rounded(px(14.))
        .bg(rgb(PANEL))
        .child(rect(15., 14., 48., 48.).child(portrait(card, 48.)))
        .child(label(
            78.,
            26.,
            amount_x - 91.,
            card.name.clone(),
            16.,
            MED,
            WHITE,
        ))
        .child(glyph(78., 50., card.store.icon(), 15., MUTED))
        .child(label(
            100.,
            50.,
            amount_x - 113.,
            card.store.label(),
            13.,
            REG,
            MUTED,
        ));
    if let Some(value) = &card.balance {
        item = item.child(
            label(
                amount_x,
                if note.is_some() { 26. } else { 38. },
                amount_width,
                value.clone(),
                if value.chars().count() > 17 { 14. } else { 17. },
                MED,
                WHITE,
            )
            .text_align(TextAlign::Right),
        );
    }
    if let Some(note) = note {
        item = item.child(
            label(
                amount_x,
                if known { 50. } else { 38. },
                amount_width,
                note.to_owned(),
                13.,
                REG,
                SOFT,
            )
            .text_align(TextAlign::Right),
        );
    }
    item.child(btn(
        format!("wallet-{}", card.slot),
        width - 155.,
        19.,
        140.,
        38.,
        if known {
            "Пополнить"
        } else {
            "На сайте"
        },
        "external",
        A::Ui(Cmd::Balance(card.store)),
        cx,
    ))
}

impl Launcher {
    pub(super) fn player_picker(&self, w: f32, h: f32, cx: &mut Cx) -> Div {
        let backdrop = rect(0., 0., w, h).child(
            click(
                "account-scrim",
                rect(0., 0., w, h).occlude().bg(rgba(0x000000ae)),
                A::Dismiss,
                cx,
            )
            .cursor_default(),
        );
        let pane = |width: f32, height: f32, cx: &mut Cx| {
            let y = ((h - height) * 0.5).round() + (1. - self.popup_opacity()) * 9.;
            panel(((w - width) * 0.5).round(), y, width, height, 22.)
                .bg(rgb(SIDE))
                .border_color(rgba(0xffffff20))
                .shadow_lg()
                .occlude()
                .child(round(
                    "close-accounts",
                    width - 54.,
                    18.,
                    34.,
                    "x",
                    A::Dismiss,
                    cx,
                ))
        };
        let mut cards = self.rt.account_cards();
        let game = if let D::Owners(i) = self.popup {
            Some(i)
        } else {
            None
        };
        let mut scope = None;
        let request = self.rt.accounts.pending_install.as_ref().map(|(r, _)| *r);
        if let Some(i) = game {
            if let Some((n, source)) = self.owner_source(i) {
                scope = self.play_scope(i, n);
                let owners = self.rt.owners(&source.target);
                let preferred = self.rt.preferred_owner(&source.target);
                cards.retain(|c| c.store == source.target.store() && owners.contains(&c.slot));
                for c in &mut cards {
                    c.selected = preferred == Some(c.slot);
                }
            } else {
                cards.clear();
            }
        }
        #[cfg(feature = "previews")]
        if matches!(
            self.snapshot.as_deref(),
            Some("players" | "balances" | "owners")
        ) && cards.is_empty()
        {
            cards = preview_accounts(game.is_some());
        }
        if let D::SignOut(store) = self.popup {
            let who = cards
                .iter()
                .find(|c| c.store == store && c.selected)
                .map(|c| format!("{} · {}", c.name, store.label()))
                .unwrap_or_else(|| store.label().into());
            let cmd = if store == Store::Steam {
                Cmd::DisconnectSteam
            } else {
                Cmd::EpicForget
            };
            return backdrop.child(
                pane(504., 260., cx)
                    .child(label(
                        26.,
                        38.,
                        392.,
                        "Отключить аккаунт?",
                        23.,
                        BOLD,
                        WHITE,
                    ))
                    .child(glyph(26., 91., store.icon(), 23., WHITE))
                    .child(label(59., 91., 418., who, 16., MED, WHITE))
                    .child(label(
                        26.,
                        136.,
                        452.,
                        "Файлы игр останутся на компьютере.",
                        15.,
                        REG,
                        SOFT,
                    ))
                    .child(label(
                        26.,
                        158.,
                        452.,
                        "Для доступа к лицензиям понадобится войти снова.",
                        15.,
                        REG,
                        SOFT,
                    ))
                    .child(btn(
                        "stay-signed-in",
                        26.,
                        193.,
                        220.,
                        43.,
                        "Отмена",
                        "",
                        A::Dismiss,
                        cx,
                    ))
                    .child(btn(
                        "confirm-sign-out",
                        258.,
                        193.,
                        220.,
                        43.,
                        "Отключить",
                        "",
                        A::Ui(cmd),
                        cx,
                    )),
            );
        }
        let wallet = self.popup == D::Balances;
        let width = (w - 56.).min(if wallet { 690. } else { 754. });
        let inner = width - 52.;
        let columns = (inner / 140.).floor().clamp(2., 5.) as usize;
        let tile_width = (inner / columns as f32).min(158.);
        let grid_row = (tile_width - 34.).min(108.) + 88.;
        let rows = cards.len().div_ceil(columns);
        let same_client = game.is_some() && cards.iter().any(|c| c.store == Store::Steam);
        let top = if wallet {
            87.
        } else if same_client {
            166.
        } else {
            142.
        };
        let content = if cards.is_empty() {
            80.
        } else if wallet {
            cards.len() as f32 * 84.
        } else {
            rows as f32 * grid_row
        };
        let height = (top + content + 91.).min(h - 56.);
        let mut dialog = pane(width, height, cx);
        if wallet {
            let epic = cards.iter().any(|c| c.store == Store::Epic);
            dialog = dialog.child(label(
                26.,
                43.,
                inner - if epic { 216. } else { 50. },
                "Баланс аккаунтов",
                24.,
                BOLD,
                WHITE,
            ));
            if epic {
                dialog = dialog.child(btn(
                    "refresh-epic-balances",
                    width - 216.,
                    18.,
                    150.,
                    34.,
                    "Обновить Epic",
                    "refresh",
                    A::Show(D::Balances),
                    cx,
                ));
            }
        } else {
            let subtitle = if let Some(scope) = scope {
                let g = &self.games[scope.game];
                format!(
                    "{} · {}",
                    g.sources[scope.source].target.store().label(),
                    g.title
                )
            } else if let Some(g) = game.and_then(|i| self.games.get(i)) {
                g.title.clone()
            } else if cards.is_empty() {
                "Подключите Steam или Epic Games".into()
            } else {
                "Выберите активный профиль для каждой площадки".into()
            };
            dialog = dialog
                .child(
                    rect(24., 23., 98., 23.).child(
                        svg()
                            .path("dash-srez.svg")
                            .w(px(98.))
                            .h(px(23.))
                            .text_color(rgb(WHITE)),
                    ),
                )
                .child(
                    label(
                        25.,
                        77.,
                        inner,
                        match (game, &self.rt.accounts.pending_install) {
                            (Some(_), Some((crate::install::Request::Components, _))) => {
                                "Аккаунт для смены компонентов"
                            }
                            (Some(_), Some((crate::install::Request::Repair(_), _))) => {
                                "Аккаунт для проверки файлов"
                            }
                            (Some(_), Some(_)) => "Аккаунт для загрузки",
                            _ => "Кто играет?",
                        },
                        29.,
                        BOLD,
                        WHITE,
                    )
                    .text_align(TextAlign::Center),
                )
                .child(
                    label(25., 112., inner, subtitle, 15., REG, MUTED)
                        .text_align(TextAlign::Center),
                );
        }
        if same_client {
            dialog = dialog.child(
                label(
                    25.,
                    138.,
                    inner,
                    if inner < 607. {
                        "DASH не переключает аккаунт в самом Steam."
                    } else {
                        "Если игра требует клиент Steam, проверьте, какой аккаунт открыт в нём."
                    },
                    13.5,
                    REG,
                    MUTED,
                )
                .text_align(TextAlign::Center),
            );
        }
        let mut list = rect(25., top, inner, height - top - 91.)
            .id(if wallet {
                "wallet-list"
            } else if game.is_some() {
                "owner-list"
            } else {
                "account-list"
            })
            .flex()
            .flex_col()
            .overflow_y_scroll();
        if cards.is_empty() {
            let caption = if game.is_some() {
                "Нет подключённых аккаунтов с этой игрой"
            } else if wallet {
                "Для просмотра баланса войдите в аккаунт"
            } else {
                "Библиотеки подключённых аккаунтов объединятся в DASH"
            };
            list = list.child(
                label(0., 40., inner, caption, 16., MED, SOFT).text_align(TextAlign::Center),
            );
        } else if wallet {
            for c in &cards {
                list = list.child(balance_row(c, inner, cx));
            }
        } else {
            for group in cards.chunks(columns) {
                let mut strip = row()
                    .w(px(inner))
                    .h(px(grid_row))
                    .justify_center()
                    .flex_none();
                for c in group {
                    strip = strip.child(account_tile(c, tile_width, game, scope, request, cx));
                }
                list = list.child(strip);
            }
        }
        let mid = height - 42.;
        dialog = dialog
            .child(list)
            .child(rect(25., height - 79., inner, 1.).bg(rgba(0xffffff14)));
        if wallet && !cards.is_empty() {
            dialog = dialog
                .child(glyph(26., mid, "info", 18., MUTED))
                .child(label(
                    55.,
                    mid,
                    inner - 29.,
                    "Перед пополнением проверьте аккаунт в браузере.",
                    14.,
                    REG,
                    SOFT,
                ));
        } else if game.is_some() && !cards.is_empty() {
            let active = self.rt.accounts.remember;
            let toggle = rect(0., 0., 44., 25.)
                .rounded_full()
                .bg(rgb(if active { WHITE } else { 0x494949 }))
                .child(
                    rect(if active { 22. } else { 3. }, 3., 19., 19.)
                        .rounded_full()
                        .bg(rgb(if active { SIDE } else { WHITE })),
                );
            let action = rect((width - 292.) / 2., mid - 19., 292., 38.)
                .rounded(px(9.))
                .child(rect(9., 6., 44., 25.).child(toggle))
                .child(label(
                    65.,
                    19.,
                    223.,
                    "Запомнить для этой игры",
                    15.,
                    MED,
                    WHITE,
                ));
            dialog = dialog.child(
                click("remember-owner", action, A::Ui(Cmd::RememberOwner), cx)
                    .hover(|s| s.bg(rgba(0xffffff0b))),
            );
        } else {
            for (index, store) in [Store::Steam, Store::Epic].into_iter().enumerate() {
                let caption = if cards.is_empty() {
                    "Войти в"
                } else {
                    "Добавить"
                };
                let add = rect(
                    width * 0.5 - 224. + index as f32 * 230.,
                    mid - 21.,
                    218.,
                    42.,
                )
                .rounded(px(13.))
                .bg(rgb(HOVER))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(9.))
                .child(icon(store.icon(), 20., WHITE))
                .child(font(
                    format!("{caption} {}", store.label()),
                    15.,
                    MED,
                    WHITE,
                ))
                .when(!cards.is_empty(), |el| el.child(icon("plus", 16., SOFT)));
                dialog = dialog.child(
                    click(
                        format!("add-{}", store.icon()),
                        add,
                        A::Ui(Cmd::AddAccount(store)),
                        cx,
                    )
                    .hover(|s| s.bg(rgb(0x414141))),
                );
            }
        }
        backdrop.child(dialog)
    }
}

#[cfg(feature = "previews")]
fn preview_accounts(owners: bool) -> Vec<Card> {
    ["Alex", "Alex Co-op", "Mira"]
        .into_iter()
        .enumerate()
        .map(|(i, name)| {
            let steam = owners || i != 2;
            Card {
                slot: i as u64 + 1,
                store: if steam { Store::Steam } else { Store::Epic },
                name: name.into(),
                avatar: None,
                selected: i == 0 || !steam,
                unread: if i == 1 && !owners { 104 } else { 0 },
                status: ["124 игры", "57 игр", "18 игр"][i].into(),
                balance: Some(["24,38 UAH", "16,00 USD", "12,50 €"][i].into()),
                balance_note: (!steam).then(|| "Награды · 2,15 €".into()),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{badge_size, initials, Launcher, Store, A, D};
    use gpui::prelude::*;
    use std::time::Instant;

    #[test]
    fn account_initials_handle_unicode_and_empty_names() {
        assert_eq!(initials("  Кот Игрок "), "КИ");
        assert_eq!(initials("✨alex"), "A");
        assert_eq!(initials("✨"), "?");
    }

    #[test]
    fn account_badge_stays_inside_the_tile_and_clear_of_tv_actions() {
        assert!(badge_size(0, 22.).is_none());
        assert_eq!(badge_size(99, 22.), badge_size(usize::MAX, 22.));
        for count in [1, 9, 10, 99, 100, usize::MAX] {
            let (w, h) = badge_size(count, 22.).unwrap();
            for tile in [120_f32, 140., 158.] {
                let face = (tile - 34.).min(108.);
                let right = (tile + face) / 2. + 9.;
                assert!(right < tile && right - w > 0.);
                assert!(12. + 5. >= h / 2. && 5. + h / 2. < face - 25.);
            }
            for scale in [0.68, 1., 1.5, 3.] {
                let (w, h) = badge_size(count, 26. * scale).unwrap();
                assert!(w + 12. * scale <= 58. * scale && h < 82. * scale);
            }
        }
    }

    #[gpui::test]
    fn tv_accounts_keep_live_counts_bound_to_the_same_picker_slots(cx: &mut gpui::TestAppContext) {
        use crate::couch::settings::Group;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.sample_players(a.index("arc"), true, cx);
            a.begin_couch(cx);
            a.couch_settings(Group::Accounts, 1, false);
            let sheet = a.rt.couch.sheet.as_ref().unwrap();
            let rows = &sheet.settings.as_ref().unwrap().rows;
            let cards = a.rt.account_cards();
            for (row, card) in rows.iter().zip(&cards) {
                assert_eq!(row.account_slot, Some(card.slot));
            }
            assert!(rows[cards.len()..].iter().all(|row| row.account_slot.is_none()));
            let first = rows[0].account_slot.unwrap();
            let second = rows[1].account_slot.unwrap();
            for _ in 0..100 {
                a.rt.messenger.incoming(Store::Steam, 41);
            }
            assert_eq!(a.rt.account_unread(first), 100);
            assert_eq!(a.rt.account_unread(second), 0);
            assert_eq!(a.rt.account_cards()[0].unread, 100);
            a.rt.messenger.reset(Store::Steam);
            assert_eq!(a.rt.account_unread(first), 0);
        });
    }

    #[gpui::test]
    fn profile_menu_can_be_dismissed_without_disconnecting(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.rt.steam.id = Some(42);
            for top in [true, false] {
                a.rt.prefs.top_nav = top;
                for popup in [
                    D::Players,
                    D::Balances,
                    D::Owners(0),
                    D::SignOut(Store::Steam),
                ] {
                    a.act(A::Show(D::Account), cx);
                    let _ = a.popup_view(920., 600., cx);
                    a.act(A::Show(popup), cx);
                    assert!(a.popup == popup);
                    let _ = a.popup_view(920., 600., cx);
                    a.act(A::Dismiss, cx);
                    assert!(a.popup == D::None);
                    assert_eq!(a.rt.steam.id, Some(42));
                }
            }
        });
    }
}
