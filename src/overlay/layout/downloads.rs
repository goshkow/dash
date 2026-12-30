use super::*;
use crate::install::Sample;
use crate::library::downloads::{bytes, fraction, percent, rate_label, Transfer};
use crate::runtime::TransferKey;
use crate::view::hub::{check_clock, steam_schedule, time_left, LocalWork, Section};

fn visible_tasks(app: &Launcher, now: u64) -> Vec<(Section, usize)> {
    let mut tasks: Vec<_> = app
        .rt
        .transfers
        .iter()
        .enumerate()
        .filter(|(_, t)| app.show_download(t))
        .map(|(i, t)| (app.download_section(t, now), i))
        .collect();
    // Keep the original queue position within each group and for the action key.
    tasks.sort_unstable();
    tasks
}

fn controllable(app: &Launcher, t: &Transfer) -> bool {
    let queue = &app.rt.installs;
    (matches!(
        t.phase,
        Phase::Downloading | Phase::Verifying | Phase::Paused
    ) || queue.waiting_on_schedule(t)
        || (queue.waiting_on_game(t) && !queue.game_settings_only(t)))
        && queue.can_control(t)
}

fn status(app: &Launcher, t: &Transfer, section: Section, now: u64) -> String {
    let mut text = if let Some(reason) = app.queued_reason(t) {
        reason
    } else if let Some(at) = steam_schedule(t, now) {
        at.to_zoned(jiff::tz::TimeZone::system())
            .strftime("%d.%m в %H:%M")
            .to_string()
    } else if let Some(local) = LocalWork::for_transfer(t) {
        local.compact_label().to_owned()
    } else if app.transfer_pending(t) {
        "Подготовка".into()
    } else {
        let label = app.rt.installs.label(t);
        if section == Section::Active || t.phase == Phase::Waiting || label != t.phase.label() {
            label.to_owned()
        } else {
            t.target.store().label().to_owned()
        }
    };
    if let Some(disk) = t.disk {
        text.push_str(&format!("  ·  Диск {disk}"));
    }
    let (_, total) = t.display_counts();
    if total > 0 && t.progress().is_none() && section != Section::Active {
        let kind = t.count_label(app.rt.installs.contains(&t.target));
        text.push_str(&format!("  ·  {kind} {}", bytes(total)));
    }
    text
}

fn progress_line(files: bool, done: u64, total: u64, network_note: Option<u64>) -> Div {
    let (name, color) = if files {
        ("Файлы", GREEN)
    } else {
        ("Сеть", ACCENT)
    };
    let value = fraction(done, total);
    let details = format!(
        "{name}  {} / {}  ·  {}",
        bytes(done.min(total)),
        bytes(total),
        percent(value)
    );
    column()
        .flex_none()
        .gap(px(3.))
        .child(
            row()
                .flex_wrap()
                .justify_between()
                .gap(px(5.))
                .child(small(details).text_color(rgb(color)))
                .when_some(network_note, |r, n| {
                    let name = if files { "По сети" } else { "Ещё" };
                    r.child(small(format!("{name} {}", bytes(n))))
                }),
        )
        .child(super::meter_color(value, color))
}

fn speeds(t: &Transfer, sample: Option<&Sample>, bits: bool) -> Option<Div> {
    let network = (t.speed > 0 || sample.is_some_and(|s| s.network_available)).then_some(t.speed);
    let peak = sample.map(Sample::peak).filter(|&n| n > 0);
    let files = sample.filter(|s| s.disk_available).map(Sample::file_rate);
    let mut rates = row().flex_wrap().justify_between().gap(px(5.));
    for (name, rate, color, as_bits) in [
        ("Сеть", network, ACCENT, bits),
        ("Пик сети", peak, ACCENT, bits),
        ("Диск", files, GREEN, false),
    ] {
        if let Some(rate) = rate {
            rates = rates.child(
                row()
                    .flex_none()
                    .gap(px(4.))
                    .child(small(name).text_color(rgb(color)))
                    .child(title(rate_label(rate, as_bits), 13., WHITE)),
            );
        }
    }
    (network.is_some() || files.is_some() || peak.is_some()).then_some(rates)
}

fn card(app: &Launcher, i: usize, section: Section, now: u64, cx: &Context<Panel>) -> Div {
    let t = &app.rt.transfers[i];
    let native = app.rt.installs.contains(&t.target);
    let sample = app
        .rt
        .installs
        .activity(t)
        .or_else(|| app.rt.external_activity(t));
    let local = LocalWork::for_transfer(t);
    let eta = sample
        .and_then(|s| s.estimate(t))
        .or_else(|| t.eta())
        .filter(|_| local.is_none())
        .map(time_left)
        .or_else(|| check_clock(sample, t));
    let info = row()
        .gap(px(7.))
        .child(small(status(app, t, section, now)).min_w_0())
        .when_some(eta, |r, clock| {
            r.child(icon("clock", 13.).text_color(rgb(DIM)))
                .child(title(clock, 13., WHITE).flex_none())
        });
    let head = row()
        .gap(px(10.))
        .child(icon(t.target.store().icon(), 20.))
        .child(
            column()
                .flex_1()
                .child(title(t.title.clone(), 15., WHITE))
                .child(info),
        )
        .when(controllable(app, t), |d| {
            let (text, name) = app.rt.transfer_command(t);
            d.child(button(
                ("transfer", i),
                row()
                    .flex_none()
                    .bg(rgb(SELECTED))
                    .gap(px(6.))
                    .p(px(7.))
                    .child(icon(name, 13.))
                    .child(title(text, 13., ACCENT)),
                Intent::Transfer(app.rt.transfer_key(i), t.phase),
                cx,
            ))
        });
    let mut body = column()
        .flex_none()
        .px(px(11.))
        .py(px(8.))
        .gap(px(5.))
        .bg(rgb(SURFACE))
        .rounded(px(11.))
        .child(head);
    if let Some(local) = local {
        if let (Some(amount), Some(value)) = (local.amount(false), local.fraction()) {
            body = body
                .child(small(format!("{amount}  ·  {}", percent(value))).text_color(rgb(GREEN)))
                .child(super::meter_color(value, GREEN));
        } else if let Some(note) = local.disk_note() {
            body = body.child(small(note));
        }
        if local.applying {
            return body;
        }
        if let Some(payload) = local.network(t) {
            body = body.child(small(payload).text_color(rgb(ACCENT)));
        }
    } else if let Some((done, total)) = t.active_payload() {
        if !t.native_update && t.total > 0 {
            body = body.child(progress_line(true, t.done, t.total, None));
        }
        body = body.child(progress_line(
            false,
            done,
            total,
            t.is_patch().then(|| total.saturating_sub(done)),
        ));
    } else if !t.native_update
        && t.progress().is_some()
        && (t.displays_files(native) || t.download_counter)
    {
        let network_note = if t.is_patch() {
            t.total.checked_sub(t.done)
        } else {
            sample
                .filter(|s| native && s.received > 0)
                .map(|s| s.received)
        };
        body = body.child(progress_line(
            t.displays_files(native),
            t.done,
            t.total,
            network_note,
        ));
    }
    if !native && !t.is_patch() && t.phase == Phase::Downloading {
        if let Some((done, total)) = t.staged.filter(|&(_, total)| total > 0) {
            body = body.child(progress_line(true, done, total, None));
        }
    }
    if section == Section::Active {
        body = body.children(speeds(t, sample, app.rt.prefs.network_bits));
    }
    body
}

impl Panel {
    pub(in crate::overlay) fn pad_transfers(&self, app: &Launcher) -> Vec<(String, Intent)> {
        visible_tasks(app, library::now())
            .into_iter()
            .filter_map(|(_, i)| {
                let t = &app.rt.transfers[i];
                controllable(app, t).then(|| {
                    (
                        format!("{} · {}", app.rt.transfer_command(t).0, t.title),
                        Intent::Transfer(app.rt.transfer_key(i), t.phase),
                    )
                })
            })
            .collect()
    }

    pub(in crate::overlay) fn transfer_target(
        app: &Launcher,
        key: TransferKey,
        phase: Phase,
    ) -> Option<Target> {
        let t = &app.rt.transfers[app.rt.transfer_index(key)?];
        (t.phase == phase && app.show_download(t) && controllable(app, t)).then(|| t.target.clone())
    }

    pub(in crate::overlay) fn downloads(&self, app: &Launcher, cx: &Context<Self>) -> Div {
        let now = library::now();
        let tasks = visible_tasks(app, now);
        if tasks.is_empty() {
            return blank("download", "Нет активных загрузок");
        }
        let mut list = column()
            .flex_1()
            .gap(px(6.))
            .id("overlay-downloads")
            .track_scroll(&self.pad.downloads)
            .overflow_y_scroll();
        for group in tasks.chunk_by(|a, b| a.0 == b.0) {
            let name = match group[0].0 {
                Section::Active => "Сейчас",
                Section::Next => "В очереди",
                Section::Scheduled => "Запланировано",
                Section::Paused => "На паузе",
                Section::Updates => "Доступные обновления",
            };
            list = list.child(title(format!("{name}  ·  {}", group.len()), 13., DIM).flex_none());
            for &(section, i) in group {
                list = list.child(card(app, i, section, now, cx));
            }
        }
        column().flex_1().child(list)
    }
}

#[cfg(all(test, feature = "previews"))]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;
    use std::time::Instant;

    #[gpui::test]
    fn groups_both_stores_without_reordering_the_queue(cx: &mut TestAppContext) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        owner.update(cx, |app, _| {
            app.demo = true;
            app.preview_downloads(false);
            let now = library::now();
            let mut scheduled = Transfer::pending(Target::Steam(42), "Scheduled".into(), None);
            scheduled.phase = Phase::Update;
            scheduled.scheduled_at = Some(now + 600);
            let mut epic = Transfer::pending(Target::Epic("test:epic".into()), "Epic".into(), None);
            epic.phase = Phase::Queued;
            app.rt.transfers.extend([scheduled, epic]);
            assert_eq!(
                visible_tasks(app, now),
                [
                    (Section::Active, 0),
                    (Section::Next, 2),
                    (Section::Next, 4),
                    (Section::Scheduled, 3),
                    (Section::Paused, 1),
                ]
            );
            let t = &app.rt.transfers[3];
            assert!(status(app, t, Section::Scheduled, now).contains(" в "));
            assert_eq!(
                visible_tasks(app, now + 600).last(),
                Some(&(Section::Updates, 3))
            );
            assert!(!controllable(app, &app.rt.transfers[4]));
        });
    }

    #[gpui::test]
    fn scheduled_download_allows_run_now_only_while_held(cx: &mut TestAppContext) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        owner.update(cx, |app, cx| {
            app.demo = true;
            app.preview_downloads(false);
            let hour = jiff::Zoned::now().hour() as u16;
            let schedule = &mut app.rt.prefs.schedule;
            schedule.enabled = true;
            schedule.start = (hour + 10) % 24 * 60;
            schedule.end = (hour + 11) % 24 * 60;
            app.update_auto_pause(cx);
            let index = app.rt.transfers.iter().position(|t| t.phase == Phase::Queued).unwrap();
            let key = app.rt.transfer_key(index);
            let t = &app.rt.transfers[index];
            assert_eq!(app.rt.transfer_command(t), ("Сейчас", "play"));
            assert_eq!(Panel::transfer_target(app, key, Phase::Queued).as_ref(), Some(&t.target));
            app.rt.prefs.schedule.enabled = false;
            app.update_auto_pause(cx);
            assert!(Panel::transfer_target(app, key, Phase::Queued).is_none());
        });
    }

    #[gpui::test]
    fn hidden_replaced_and_reordered_tasks_cannot_be_controlled(cx: &mut TestAppContext) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        owner.update(cx, |app, _| {
            app.demo = true;
            app.preview_downloads(false);
            let key = app.rt.transfer_key(0);
            let target = |app: &Launcher| Panel::transfer_target(app, key, Phase::Downloading);
            assert_eq!(target(app).as_ref(), Some(&app.rt.transfers[0].target));
            let uid = app.games[app.index("cyberpunk")].uid.clone();
            app.rt.prefs.hidden.insert(uid.clone());
            assert!(target(app).is_none());
            assert!(visible_tasks(app, library::now())
                .iter()
                .all(|&(_, i)| i != 0));
            app.rt.prefs.hidden.remove(&uid);
            app.rt.transfers.swap(0, 1);
            assert!(target(app).is_none());
            app.rt.transfers.swap(0, 1);
            app.rt.transfers[0].build += 1;
            assert!(target(app).is_none());
        });
    }
}
