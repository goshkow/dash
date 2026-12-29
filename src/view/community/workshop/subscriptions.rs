use super::*;
use crate::{accounts::Steam, community::Subscription};

const PAD: f32 = 18.;
const BUTTON: f32 = 142.;
const GAP: f32 = 10.;
const FILES: &str = "DASH меняет подписку. Файлами управляет Steam.";

fn account_name(owner: &Steam) -> String {
    let name: String = owner
        .name
        .trim()
        .chars()
        .filter(|&c| {
            !c.is_control() && !matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .collect();
    if name.trim().is_empty() {
        return owner.id.map(|id| id.to_string()).unwrap_or_default();
    }
    name
}

pub(super) fn account(owner: &Steam, x: f32, mid: f32, width: f32) -> Div {
    rect(x, mid - 10., width, 20.)
        .child(glyph(0., 10., "steam", 17., SOFT))
        .child(label(
            24.,
            10.,
            width - 24.,
            account_name(owner),
            14.,
            MED,
            SOFT,
        ))
}

impl Launcher {
    pub(super) fn subscription_panel(
        &self,
        d: Div,
        app: u32,
        key: u64,
        w: f32,
        y: f32,
        cx: &mut Cx,
    ) -> (Div, f32) {
        use Subscription::*;
        let owner = self.workshop_owner();
        let status = self.workshop_status(key);
        let action = |a| A::Community(app, a);
        let (title, hint, button) = match status {
            Offline => (
                "Подписки в Steam",
                "Выберите аккаунт Steam, чтобы управлять подпиской.",
                Some(("Аккаунты", A::Show(D::Players))),
            ),
            Loading => ("Проверяем подписку…", FILES, None),
            Ready(false) => (
                "Подписка в Steam",
                FILES,
                Some(("Подписаться", action(Go::Change(key, true)))),
            ),
            Ready(true) => (
                "Вы подписаны",
                FILES,
                Some(("Отписаться", action(Go::Change(key, false)))),
            ),
            ReadOnly(subscribed) => (
                if subscribed {
                    "Вы подписаны"
                } else {
                    "Вы не подписаны"
                },
                "Изменить подписку на эту работу сейчас нельзя.",
                Some(("Проверить", action(Go::Check(key)))),
            ),
            Confirm(subscribe) => (
                if subscribe {
                    "Подписаться в Steam?"
                } else {
                    "Отписаться в Steam?"
                },
                if subscribe {
                    "DASH изменит подписку. Steam может скачать и установить файлы этой работы."
                } else {
                    "DASH изменит подписку. Steam может удалить файлы этой работы."
                },
                Some(("Подтвердить", action(self.workshop_confirm(key, subscribe)))),
            ),
            Saving(true) => ("Оформляем подписку…", FILES, None),
            Saving(false) => ("Отменяем подписку…", FILES, None),
            Error(reason) => (
                "Ошибка подписки в Steam",
                reason,
                Some(("Проверить", action(Go::Check(key)))),
            ),
        };
        let confirm = matches!(status, Confirm(_));
        let active = matches!(status, Ready(true) | ReadOnly(true));
        let inner = w - PAD * 2.;
        let controls = if confirm { BUTTON * 2. + GAP } else { BUTTON };
        let stacked = button.is_some() && inner < controls + 284.;
        let left = if stacked || button.is_none() {
            inner
        } else {
            inner - controls - GAP
        };
        let hint_top = if owner.is_some() { 66. } else { 42. };
        let n = lines(hint, inner, 14., REG, cx).max(1);
        let bottom = hint_top + n as f32 * 20.;
        let height = bottom + if stacked { 70. } else { 16. };
        let mut tile = panel(0., y, w, height, 15.)
            .child(label(
                PAD,
                25.,
                left,
                title,
                17.,
                MED,
                if active { GREEN } else { WHITE },
            ))
            .child(
                paragraph(hint, inner, 14., 20., n, SOFT)
                    .left(px(PAD))
                    .top(px(hint_top)),
            );
        if let Some(owner) = owner {
            tile = tile.child(account(owner, PAD, 49., left));
        }
        if let Some((caption, command)) = button {
            let x = w - PAD - controls;
            let top = if stacked { bottom + 14. } else { 17. };
            if matches!(status, Ready(false) | Confirm(_)) {
                let primary = rect(x, top, BUTTON, 40.)
                    .rounded(px(11.))
                    .bg(rgb(WHITE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(font(caption, 14., BOLD, BG));
                let id = if confirm {
                    "workshop-confirm"
                } else {
                    "workshop-subscribe"
                };
                tile = tile.child(click(id, primary, command, cx).hover(|s| s.bg(rgb(BRIGHT))));
            } else {
                tile = tile.child(btn(
                    "workshop-action",
                    x,
                    top,
                    BUTTON,
                    40.,
                    caption,
                    "",
                    command,
                    cx,
                ));
            }
            if confirm {
                // A second click in the original button's bounds must never submit a change.
                tile = tile.child(btn(
                    "workshop-cancel",
                    x + BUTTON + GAP,
                    top,
                    BUTTON,
                    40.,
                    "Отмена",
                    "",
                    action(Go::Cancel(key)),
                    cx,
                ));
            }
        }
        let d = if confirm && self.motion && !self.demo {
            d.child(tile.with_animation(
                format!("workshop-prompt-{key}"),
                Animation::new(Duration::from_millis(150)).with_easing(motion::smooth),
                |tile, t| tile.opacity(0.72 + 0.28 * t),
            ))
        } else {
            d.child(tile)
        };
        (d, y + height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui::{point, size, Modifiers, TestAppContext};

    fn preview(window: &mut gpui::Window, cx: &mut Cx, upper: bool, scene: &str) -> Launcher {
        let mut a = Launcher::new(cx.focus_handle(), std::time::Instant::now());
        window.focus(&a.focus, cx);
        a.rt = crate::runtime::Runtime::preview();
        a.demo = true;
        a.motion = false;
        a.rt.prefs.top_nav = upper;
        let i = a.index("cs2");
        a.goto(P::Game(i));
        a.community_open(i, false, cx);
        a.rt.community.tab = Tab::Workshop;
        a.rt.community.workshop = Load::Ready(crate::workshop::Batch {
            rows: vec![Item {
                id: 17,
                title: "Тренировка".into(),
                ..Default::default()
            }],
            more: true,
        });
        a.preview_subscriptions(scene, cx);
        a.rt.steam.name = "Длинное имя аккаунта ".repeat(5);
        a
    }

    #[gpui::test]
    fn workshop_private_card_opens_and_returns_to_subscriptions(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let mut a = preview(window, cx, false, "workshop-following");
            a.rt.community.workshop = Load::Ready(Default::default());
            a
        });
        ui.simulate_resize(size(px(920.), px(600.)));
        ui.run_until_parked();
        let left = app.read_with(ui, |a, _| a.studio.inset[0] + a.studio.pad);
        ui.simulate_click(point(px(left + 86.), px(410.)), Modifiers::default());
        ui.run_until_parked();
        assert!(app.read_with(ui, |a, _| a.page == P::Contribution(730)
            && a.rt.community.doc.entry == Some(Entry::Workshop(17))));
        ui.simulate_keystrokes("escape");
        assert!(app.read_with(ui, |a, _| a.page == P::Community(730)
            && a.rt.community.subscriptions.active
            && a.rt.opened.is_empty()));
    }

    #[gpui::test]
    fn workshop_retry_requests_the_failed_page_and_keeps_old_cards(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let mut a = preview(window, cx, false, "workshop-following");
            let s = &mut a.rt.community.subscriptions;
            s.error = Some("Steam не ответил");
            s.retry_page = 1;
            a
        });
        ui.simulate_resize(size(px(920.), px(600.)));
        ui.run_until_parked();
        let right = app.read_with(ui, |a, _| 920. - a.studio.pad);
        ui.simulate_click(point(px(right - 75.), px(354.)), Modifiers::default());
        ui.run_until_parked();
        app.read_with(ui, |a, _| {
            let s = &a.rt.community.subscriptions;
            assert!(s.busy && s.error.is_none());
            assert_eq!((s.page, s.retry_page), (0, 1));
            assert_eq!(s.batch.as_ref().unwrap().rows[0].id, 17);
        });
    }

    #[gpui::test]
    fn workshop_change_needs_a_distinct_confirmation_click(cx: &mut TestAppContext) {
        use Subscription::*;
        for (width, height, upper) in [(920., 600., false), (1902., 1001., true)] {
            let scene = if upper {
                "workshop-subscribed"
            } else {
                "workshop-item"
            };
            let (app, ui) = cx.add_window_view(|window, cx| preview(window, cx, upper, scene));
            ui.simulate_resize(size(px(width), px(height)));
            ui.run_until_parked();
            let (right, mid) = app.read_with(ui, |a, _| {
                let area = a.studio.page_width;
                let pane = (area - 2. * a.studio.pad).min(920.);
                let right = a.studio.inset[0] + (area + pane) * 0.5;
                let mid = a.studio.inset[1] + if upper { 204. } else { 213. };
                (right - PAD - BUTTON * 0.5, mid)
            });
            for (x, expected) in [
                (right, Confirm(!upper)),
                (right, Ready(upper)),
                (right, Confirm(!upper)),
                (right - BUTTON - GAP, Saving(!upper)),
            ] {
                ui.simulate_click(point(px(x), px(mid)), Modifiers::default());
                ui.run_until_parked();
                assert_eq!(app.read_with(ui, |a, _| a.workshop_status(17)), expected);
            }
        }
    }
}
