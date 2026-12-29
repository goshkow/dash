use super::*;
use crate::cart::{line_details as details, Product, Stage};
use dash_cm::cart::{Action, Line};

const PAD: f32 = 26.;
const ROW: f32 = 84.;

fn control(
    id: impl Into<SharedString>,
    x: f32,
    y: f32,
    width: f32,
    text: &'static str,
    symbol: &'static str,
    primary: bool,
    cx: &mut Cx,
    action: impl Fn(&mut Launcher, &mut Cx) + 'static,
) -> Button {
    let fg = if primary { BG } else { WHITE };
    rect(x, y, width, 42.)
        .rounded_full()
        .bg(rgb(if primary { WHITE } else { 0x353535 }))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .when(!symbol.is_empty(), |d| d.child(icon(symbol, 17., fg)))
        .when(!text.is_empty(), |d| d.child(font(text, 15., BOLD, fg)))
        .id(ElementId::Name(id.into()))
        .cursor_pointer()
        .hover(move |d| d.bg(rgb(if primary { 0xe4e6ea } else { 0x454545 })))
        .active(|d| d.opacity(0.75))
        .on_click(cx.listener(move |app, _, _, cx| {
            cx.stop_propagation();
            action(app, cx);
        }))
}

fn art(p: &Product, w: f32, h: f32) -> Div {
    let d = rect(0., 0., w, h)
        .rounded(px(11.))
        .bg(rgb(BG))
        .overflow_hidden();
    if let Some(key) = p.art {
        d.child(picture(key, Small, w, h, 11.))
    } else {
        d.flex()
            .items_center()
            .justify_center()
            .child(icon("steam", 26., SOFT))
    }
}

fn cart_row(p: &Product, line: &Line, ticket: u64, w: f32, y: f32, cx: &mut Cx) -> Div {
    let (id, item) = (line.id, line.item);
    let title_w = w - 304.;
    let count = product_page::lines(&p.title, title_w, 16., BOLD, cx).clamp(1, 2);
    let title = product_page::paragraph(&p.title, title_w, 16., 20., count, WHITE)
        .left(px(126.))
        .top(px(if count == 1 { 12. } else { 3. }))
        .font_weight(BOLD);
    let mut d = rect(PAD, y, w, ROW - 10.)
        .rounded(px(14.))
        .bg(rgb(0x2d2d2d))
        .child(art(p, 106., 58.).left(px(8.)).top(px(8.)))
        .child(title)
        .child(label(
            126.,
            if count == 1 { 49. } else { 56. },
            title_w,
            details(line),
            13.,
            REG,
            if line.valid { MUTED } else { SOFT },
        ))
        .child(
            rect(w - 46., 19., 36., 36.)
                .rounded_full()
                .bg(rgb(0x3b3b3b))
                .flex()
                .justify_center()
                .items_center()
                .child(icon("bin", 17., SOFT))
                .id(ElementId::Name(format!("cart-remove-{ticket}-{id}").into()))
                .cursor_pointer()
                .hover(|d| d.bg(rgb(0x574042)))
                .on_click(cx.listener(move |app, _, _, cx| {
                    cx.stop_propagation();
                    app.review_removal(ticket, id, item, cx);
                })),
        );
    if let Some(price) = &line.price {
        d = d
            .child(
                label(w - 174., 24., 114., price.clone(), 16., BOLD, WHITE)
                    .text_align(TextAlign::Right),
            )
            .child(
                label(w - 174., 49., 114., "При добавлении", 12., REG, MUTED)
                    .text_align(TextAlign::Right),
            );
    }
    d
}

impl Launcher {
    pub(super) fn cart_popup(&self, w: f32, h: f32, cx: &mut Cx) -> Div {
        let state = self.cart_state();
        let stage = state.map_or(Stage::Offline, |s| s.stage);
        let cart = state
            .filter(|_| stage == Stage::Ready)
            .and_then(|s| s.cart.as_ref());
        let rows = cart
            .into_iter()
            .flat_map(|cart| &cart.lines)
            .filter_map(|line| Some((line, state?.product(line.item, self)?)))
            .collect::<Vec<_>>();
        let per_page = ((h - 284.) / ROW).floor().max(1.) as usize;
        let count = rows.len().min(per_page);
        let height = if count > 0 {
            232. + count as f32 * ROW
        } else {
            300.
        };
        let width = (w - 40.).min(if count > 0 { 704. } else { 578. });
        let inner = width - PAD * 2.;
        let bottom = height - 66.;
        let scrim = click(
            "cart-scrim",
            rect(0., 0., w, h).bg(rgba(0x000000a6)).occlude(),
            A::Dismiss,
            cx,
        )
        .cursor_default();
        let heading = match stage {
            Stage::Confirm(Action::Add(_)) => "Добавить в корзину?",
            Stage::Confirm(Action::Remove(..)) => "Убрать из корзины?",
            _ => "Корзина Steam",
        };
        let mut d = panel((w - width) / 2., (h - height) / 2., width, height, 23.)
            .occlude()
            .bg(rgb(0x242424))
            .border_color(rgb(0x414141))
            .child(label(PAD, 37., inner - 50., heading, 24., BOLD, WHITE))
            .child(round(
                "cart-close",
                width - PAD - 34.,
                22.,
                34.,
                "x",
                A::Dismiss,
                cx,
            ));
        if let Some(state) = state {
            let ticket = state.ticket;
            let account = self.cart_account_label();
            d = d.child(glyph(PAD, 68., "steam", 16., SOFT)).child(label(
                PAD + 24.,
                68.,
                inner - 70.,
                account,
                14.,
                MED,
                SOFT,
            ));
            if let Some(cart) = cart.filter(|_| count > 0) {
                let pages = rows.len().div_ceil(per_page);
                let page = state.page.min(pages - 1);
                for (n, &(line, info)) in
                    rows.iter().skip(page * per_page).take(per_page).enumerate()
                {
                    d = d.child(cart_row(
                        info,
                        line,
                        ticket,
                        inner,
                        96. + ROW * n as f32,
                        cx,
                    ));
                }
                let y = bottom - 52.;
                if pages > 1 {
                    for (id, x, to) in [
                        ("left", PAD, page.saturating_sub(1)),
                        ("right", PAD + 114., (page + 1).min(pages - 1)),
                    ] {
                        d = d.child(
                            control(id, x, y, 42., "", id, false, cx, move |app, cx| {
                                app.cart_page(ticket, to, cx)
                            })
                            .opacity(if to == page {
                                0.4
                            } else {
                                1.
                            }),
                        );
                    }
                    d = d.child(
                        label(
                            PAD + 42.,
                            y + 21.,
                            72.,
                            format!("{} / {pages}", page + 1),
                            14.,
                            MED,
                            SOFT,
                        )
                        .text_align(TextAlign::Center),
                    );
                }
                let (total, size, color) = if rows.len() != cart.lines.len() {
                    ("Часть позиций скрыта или недоступна".to_owned(), 15., SOFT)
                } else if !cart.valid || cart.lines.iter().any(|l| !l.valid) {
                    ("Проверьте состав корзины в Steam".to_owned(), 15., SOFT)
                } else if let Some(value) = &cart.subtotal {
                    (format!("Сумма    {value}"), 20., WHITE)
                } else {
                    ("Итоговая цена в Steam".to_owned(), 15., SOFT)
                };
                d = d.child(
                    label(PAD + 166., y + 21., inner - 166., total, size, BOLD, color)
                        .text_align(TextAlign::Right),
                );
            } else if let Some((info, price, line)) = self.cart_review() {
                let remove = line.is_some();
                let page = state.page;
                let title = product_page::paragraph(&info.title, inner - 151., 17., 21., 3, WHITE)
                    .font_weight(BOLD)
                    .left(px(151.))
                    .top(px(3.));
                let mut note = line.map_or_else(|| "Для себя".to_owned(), details);
                if let Some(price) = price {
                    note.push_str("   ·   ");
                    note.push_str(price);
                }
                d = d
                    .child(
                        rect(PAD, 105., inner, 95.)
                            .child(art(info, 136., 78.).top(px(6.)))
                            .child(title)
                            .child(label(151., 81., inner - 151., note, 14., MED, SOFT)),
                    )
                    .child(control(
                        "cart-back",
                        PAD,
                        bottom,
                        173.,
                        if remove {
                            "Отмена"
                        } else {
                            "Открыть в Steam"
                        },
                        if remove { "" } else { "external" },
                        false,
                        cx,
                        move |app, cx| {
                            if remove {
                                app.cart_page(ticket, page, cx);
                            } else {
                                app.cart_link(ticket, true, cx);
                            }
                        },
                    ))
                    .child(control(
                        format!("cart-confirm-{ticket}"),
                        width - PAD - 163.,
                        bottom,
                        163.,
                        if remove {
                            "Убрать"
                        } else {
                            "Добавить"
                        },
                        if remove { "bin" } else { "bag" },
                        true,
                        cx,
                        move |app, cx| app.confirm_cart(ticket, cx),
                    ));
            } else {
                let message = match stage {
                    Stage::Ready if cart.is_some_and(|c| c.lines.is_empty()) => {
                        "Корзина пока пуста"
                    }
                    Stage::Ready => "Позиции скрыты или недоступны",
                    Stage::Checking => "Проверяем состав издания…",
                    Stage::Busy(Action::Read) => "Загружаем корзину…",
                    Stage::Busy(_) => "Ждём подтверждения от Steam…",
                    Stage::Failed(Action::Read) => "Не удалось загрузить корзину",
                    Stage::Failed(_) => "Steam не подтвердил изменение",
                    _ => "Не удалось подтвердить состав издания",
                };
                d = d.child(
                    label(PAD, 144., inner, message, 18., MED, WHITE).text_align(TextAlign::Center),
                );
                if matches!(stage, Stage::Failed(_) | Stage::Confirm(_)) {
                    d = d.child(
                        btn(
                            "cart-retry",
                            PAD,
                            bottom,
                            163.,
                            42.,
                            "К корзине",
                            "bag",
                            A::Show(D::Cart),
                            cx,
                        )
                        .rounded_full(),
                    );
                    if self.cart_edition_url().is_some() {
                        d = d.child(control(
                            "cart-edition",
                            width - PAD - 196.,
                            bottom,
                            196.,
                            "Издание в Steam",
                            "external",
                            true,
                            cx,
                            move |app, cx| app.cart_link(ticket, true, cx),
                        ));
                    }
                }
            }
            if matches!(stage, Stage::Ready | Stage::Failed(_)) && self.cart_edition_url().is_none()
            {
                let y = if stage == Stage::Ready {
                    bottom + 21.
                } else {
                    bottom - 28.
                };
                d = d
                    .child(label(
                        PAD,
                        y,
                        if stage == Stage::Ready {
                            inner - 210.
                        } else {
                            inner
                        },
                        "Проверьте аккаунт в браузере перед оплатой",
                        14.,
                        REG,
                        SOFT,
                    ))
                    .child(control(
                        "cart-steam",
                        width - PAD - 194.,
                        bottom,
                        194.,
                        "Открыть в Steam",
                        "external",
                        true,
                        cx,
                        move |app, cx| app.cart_link(ticket, false, cx),
                    ));
            }
        } else {
            d = d
                .child(glyph(width / 2. - 19., 109., "steam", 38., SOFT))
                .child(
                    label(
                        PAD,
                        163.,
                        inner,
                        if self.cart_owner().is_some() {
                            "Данные аккаунта изменились. Обновите корзину"
                        } else {
                            "Для корзины нужен активный вход в Steam"
                        },
                        17.,
                        MED,
                        WHITE,
                    )
                    .text_align(TextAlign::Center),
                )
                .child(
                    btn(
                        "cart-reconnect",
                        PAD,
                        bottom,
                        inner,
                        42.,
                        "Обновить",
                        "",
                        A::Show(D::Cart),
                        cx,
                    )
                    .rounded_full(),
                );
        }
        rect(0., 0., w, h).child(scrim).child(d)
    }
}
