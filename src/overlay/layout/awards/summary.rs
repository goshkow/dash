use super::*;
use crate::overlay::workspace::Win;

pub(super) fn progress(app: &Launcher, i: usize) -> Option<(u32, u32)> {
    let rows = app.active_awards(i);
    let earned = rows.iter().filter(|a| a.earned).count();
    award_progress(app.active_trophies(i), earned, rows.len())
}

pub(super) fn status(app: &Launcher, i: usize) -> Option<&'static str> {
    if app.active_awards_pending(i) {
        Some("Загружаем достижения…")
    } else {
        app.active_awards_error(i)
    }
}

fn progress_card(label: Div, count: Option<(u32, u32)>, about: bool) -> Div {
    let head = row()
        .w_full()
        .gap(px(8.))
        .child(label.flex_1().min_w_0())
        .when_some(count, |d, (done, total)| {
            let percent = u64::from(done) * 100 / u64::from(total);
            d.child(title(format!("{done} из {total}"), 13., SOFT).flex_none())
                .child(title(format!("{percent}%"), 15., tint(done, total)).flex_none())
        })
        .when(about, |d| d.child(icon("right", 14.).text_color(rgb(DIM))));
    column()
        .w_full()
        .flex_none()
        .rounded(px(12.))
        .bg(rgb(SURFACE))
        .when(!about, |d| d.border_1().border_color(rgb(BORDER)))
        .px(px(12.))
        .py(px(9.))
        .gap(px(8.))
        .child(head)
        .when_some(count, |d, (done, total)| {
            d.child(meter_color(done as f32 / total as f32, tint(done, total)).flex_none())
        })
}

fn tint(done: u32, total: u32) -> u32 {
    if done == total {
        GREEN
    } else {
        STAR
    }
}

pub(super) fn header(app: &Launcher, i: usize, store: Store, label: String) -> Div {
    let player = row()
        .gap(px(7.))
        .child(icon(store.icon(), 16.).text_color(rgb(SOFT)))
        .child(title(label, 14., WHITE).min_w_0())
        .when(store == Store::Epic, |d| {
            d.when_some(app.epic_xp_total(i), |d, (done, total)| {
                d.child(small(format!("{done} / {total} XP")).flex_none())
            })
        });
    progress_card(player, progress(app, i), false)
}

// Keep the service indices for both the images and their download requests.
pub(super) fn highlights(rows: &[Award]) -> impl Iterator<Item = usize> + '_ {
    [true, false]
        .into_iter()
        .flat_map(move |earned| {
            rows.iter()
                .enumerate()
                .filter_map(move |(n, a)| (a.earned == earned).then_some(n))
        })
        .take(6)
}

impl Panel {
    // The full list requests icons through its visible range. The summary and
    // detail reader can be open without the list ever having been rendered.
    pub(in crate::overlay) fn prepare_award_badges(&self, w: &Window, cx: &mut Context<Self>) {
        let wide = workspace::is_fullscreen(w);
        let about = wide && self.workspace.is_open(Win::About);
        let detail = self.achievements.reading() && self.awards_visible();
        if !about && !detail {
            return;
        }
        let app = self.owner.read(cx);
        if app.demo {
            return;
        }
        let Some(i) = self.award_game(app) else {
            return;
        };
        let Some((source, _)) = player(app, i).filter(|(s, _)| s.store == Store::Steam) else {
            return;
        };
        let rows = app.active_awards(i);
        let read = self
            .achievements
            .reader_index(&source, rows)
            .filter(|_| detail);
        let mut missing = Vec::new();
        let preview = if about { rows } else { &[] };
        for n in read.into_iter().chain(highlights(preview)) {
            if entry(&rows[n], source.store).fetch_steam && !missing.contains(&n) {
                missing.push(n);
            }
        }
        if !missing.is_empty() {
            self.owner
                .update(cx, |app, cx| app.load_award_rows(i, missing, cx));
        }
    }

    pub(in crate::overlay) fn award_summary(
        &self,
        app: &Launcher,
        i: usize,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let (source, _) = player(app, i).filter(|_| self.award_game(app) == Some(i))?;
        let rows = app.active_awards(i);
        let label = row()
            .gap(px(6.))
            .child(icon("trophy", 14.).text_color(rgb(STAR)))
            .child(title("Достижения", 14., WHITE).min_w_0());
        let count = progress(app, i);
        let mut card = progress_card(label, count, true);
        if !rows.is_empty() {
            card = card.child(row().gap(px(6.)).children(highlights(rows).map(|n| {
                let item = visible_entry(&rows[n], app, i, n, source.store);
                badge(item.badge, rows[n].earned, 34.)
            })));
        } else if count.is_none() {
            card = card.child(small(status(app, i).unwrap_or("Открыть список достижений")));
        }
        Some(div().w_full().flex_none().child(button_rounded(
            "about-awards",
            card,
            12.,
            Intent::OpenWin(Win::Awards),
            cx,
        )))
    }
}
