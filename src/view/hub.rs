use super::*;
pub(super) mod activity;
mod history;
mod queue_summary;
pub(super) use crate::library::downloads::bytes;
use library::downloads::{percent, rate_label, LocalCheck, Phase, Transfer};

/// Removal counts processed files, including files kept on disk. Transfer
/// counters can still describe the previous download and must stay separate.
#[derive(Clone, Copy)]
pub(super) struct RemovalStatus {
    pub(super) label: &'static str,
    counts: Option<(u64, u64)>,
}

impl RemovalStatus {
    pub(super) fn progress(self, compact: bool) -> Option<(f32, String)> {
        let (done, total) = self.counts?;
        let value = library::downloads::fraction(done, total);
        let done = product_page::count(done);
        let total = product_page::count(total);
        let text = if compact {
            format!("{done} / {total}")
        } else {
            format!("Обработано {done} из {total}")
        };
        Some((value, text))
    }
}

/// Local patch work has a different denominator from the compressed download.
/// Share the same counters between the desktop, controller and overlay views.
#[derive(Clone, Copy)]
pub(crate) struct LocalWork {
    pub applying: bool,
    manifest: bool,
    check_label: Option<&'static str>,
    counts: Option<(u64, u64)>,
}

impl LocalWork {
    pub(crate) fn for_transfer(t: &Transfer) -> Option<Self> {
        let applying = t.applying_changes();
        let verifying = t.phase == Phase::Verifying && (t.is_patch() || t.local_check.is_some());
        if !applying && !verifying {
            return None;
        }
        Some(Self {
            applying,
            manifest: !applying && t.local_check == Some(LocalCheck::Manifest),
            counts: t.local_counts(),
            check_label: t.local_check_label(),
        })
    }

    pub(crate) fn fraction(self) -> Option<f32> {
        self.counts
            .map(|(done, total)| library::downloads::fraction(done, total))
    }

    pub(crate) fn label(self) -> &'static str {
        if self.applying {
            "Применение изменений"
        } else {
            self.check_label.unwrap_or("Проверка файлов")
        }
    }

    pub(crate) fn compact_label(self) -> &'static str {
        if self.manifest {
            "Ждём список Steam"
        } else {
            self.label()
        }
    }

    fn inline_label(self, width: f32) -> &'static str {
        if self.manifest && width < 155. {
            "Ждём Steam"
        } else if width < 125. {
            "Проверка"
        } else if width < 225. {
            self.compact_label()
        } else {
            self.label()
        }
    }

    // Fetching the manifest has no file cursor and is not a disk scan.
    pub(crate) fn disk_note(self) -> Option<&'static str> {
        (!self.manifest && !self.applying && self.counts.is_none()).then_some("Чтение с диска")
    }

    pub(crate) fn amount(self, compact: bool) -> Option<String> {
        let (done, total) = self.counts?;
        if compact {
            return Some(format!("{} / {}", bytes(done), bytes(total)));
        }
        let action = if self.applying || self.check_label.is_some() {
            "Обработано"
        } else {
            "Проверено"
        };
        Some(format!("{action} {} из {}", bytes(done), bytes(total)))
    }

    pub(crate) fn network(self, t: &Transfer) -> Option<String> {
        if self.applying {
            return None;
        }
        match t.payload {
            Some((0, 0)) => Some("Скачивание не требуется".into()),
            Some((0, size)) => Some(format!("Скачать {}", bytes(size))),
            Some((n, size)) if n <= size => {
                Some(format!("По сети {} из {}", bytes(n), bytes(size)))
            }
            _ => None,
        }
    }
}

// Compact indicators must describe the current stage. If its byte count is
// unknown, a previous network or installation counter cannot fill the gap.
pub(super) fn stage_progress(t: &Transfer) -> Option<f32> {
    LocalWork::for_transfer(t).map_or_else(|| t.progress(), LocalWork::fraction)
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn manifest_wait_labels_fit_inline_widths_without_a_disk_note() {
    let mut t = Transfer::pending(crate::model::Target::Steam(1), "Game".into(), None);
    t.phase = Phase::Verifying;
    t.native_update = true;
    t.local_check = Some(LocalCheck::Manifest);
    let local = LocalWork::for_transfer(&t).unwrap();
    assert_eq!(local.inline_label(85.), "Ждём Steam");
    assert_eq!(local.inline_label(110.), "Ждём Steam");
    assert_eq!(local.inline_label(180.), "Ждём список Steam");
    assert_eq!(local.inline_label(300.), "Получаем список файлов");
    assert_eq!(local.disk_note(), None);
    assert_eq!(local.network(&t), None);
    assert_eq!(stage_progress(&t), None);

    t.local_check = None;
    let scan = LocalWork::for_transfer(&t).unwrap();
    assert_eq!(scan.inline_label(110.), "Проверка");
    assert_eq!(scan.disk_note(), Some("Чтение с диска"));
}

/// Duration of local verification, never an ETA for the whole download.
/// Render from existing activity samples, without a second UI timer.
pub(crate) fn check_clock(sample: Option<&crate::install::Sample>, t: &Transfer) -> Option<String> {
    let (elapsed, idle) = sample?.check_time(t)?;
    check_time_label(elapsed, idle)
}

fn check_time_label(elapsed: u64, idle: u64) -> Option<String> {
    if elapsed < 3 {
        return None;
    }
    let (label, seconds) = if idle >= 30 {
        ("Без изменений", idle)
    } else {
        ("Прошло", elapsed)
    };
    let mins = seconds / 60;
    let secs = seconds % 60;
    Some(if mins >= 60 {
        format!("{label} {}:{:02}:{secs:02}", mins / 60, mins % 60)
    } else {
        format!("{label} {mins}:{secs:02}")
    })
}

pub(crate) fn time_left(seconds: u64) -> String {
    if seconds >= 3600 {
        format!("≈ {} ч {} мин", seconds / 3600, seconds % 3600 / 60)
    } else if seconds >= 60 {
        format!("≈ {} мин", seconds / 60)
    } else {
        format!("≈ {seconds} с")
    }
}

pub(crate) fn steam_schedule(t: &Transfer, now: u64) -> Option<jiff::Timestamp> {
    if !matches!(t.phase, Phase::Update | Phase::Queued) {
        return None;
    }
    let at = t.scheduled_at.filter(|&at| at > now)?;
    jiff::Timestamp::from_second(at.try_into().ok()?).ok()
}

#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub(crate) enum Section {
    Active,
    Next,
    Scheduled,
    Paused,
    Updates,
}

impl Launcher {
    pub(crate) fn download_section(&self, t: &Transfer, now: u64) -> Section {
        use Phase::*;
        match t.phase {
            Downloading | Verifying | Staging => Section::Active,
            Paused => Section::Paused,
            _ if self.rt.installs.waiting_on_schedule(t)
                || self.rt.installs.waiting_on_game(t)
                || steam_schedule(t, now).is_some() =>
            {
                Section::Scheduled
            }
            Update => Section::Updates,
            _ => Section::Next,
        }
    }

    pub(crate) fn transfer_pending(&self, t: &Transfer) -> bool {
        t.phase == Phase::Verifying
            && t.total == 0
            && self.rt.installs.contains(&t.target)
            && !self.rt.installs.is_removing(t)
            && LocalWork::for_transfer(t).is_none()
            && t.local_counts().is_none()
    }

    pub(super) fn removal_status(&self, t: &Transfer) -> Option<RemovalStatus> {
        if !self.rt.installs.is_removing(t) {
            return None;
        }
        let (label, counts) = match t.phase {
            Phase::Queued => ("Удаление в очереди", None),
            Phase::Paused => ("Удаление на паузе", None),
            _ => match self.rt.installs.removal_progress(t) {
                Some((label, done, total)) => (label, Some((done, total))),
                None => ("Удаление файлов", None),
            },
        };
        Some(RemovalStatus { label, counts })
    }

    pub(super) fn active_transfer(&self, g: &Game) -> Option<&Transfer> {
        self.display_transfer(g)
            .filter(|t| t.phase != Phase::Update || self.transfer_pending(t))
    }
    fn meter(&self, w: f32, value: Option<f32>) -> Div {
        self.meter_color(w, value, activity::NET)
    }
    fn meter_color(&self, w: f32, value: Option<f32>, color: u32) -> Div {
        let p = value.unwrap_or_default().clamp(0., 1.);
        rect(0., 0., w, 5.)
            .bg(rgb(0x41454b))
            .rounded_full()
            .when(p > 0., |s| {
                s.child(rect(0., 0., w * p, 5.).rounded_full().bg(rgb(color)))
            })
    }
    pub(crate) fn queued_reason(&self, t: &Transfer) -> Option<String> {
        if t.phase != Phase::Queued || !self.rt.installs.contains(&t.target) {
            return None;
        }
        if self.rt.installs.waiting_on_game(t) {
            return Some("Пауза во время игры".to_owned());
        }
        if self.rt.installs.waiting_on_schedule(t) {
            let (start, _) = self.rt.prefs.schedule.bounds();
            return Some(format!("Старт в {}", crate::install::Schedule::time(start)));
        }
        None
    }
    pub(super) fn inline_progress(&self, t: &Transfer, x: f32, y: f32, w: f32) -> Div {
        if let Some(status) = self.removal_status(t) {
            let d = rect(x, y, w, 46.);
            let Some((value, count)) = status.progress(w < 290.) else {
                return d.child(label(0., 22., w, status.label, 13., MED, WHITE));
            };
            let title = if w < 125. {
                status.label.trim_end_matches(" файлов")
            } else {
                status.label
            };
            let detail = if w < 190. {
                percent(value)
            } else {
                format!("{count} · {}", percent(value))
            };
            return d
                .child(label(0., 6., w, title, 13., BOLD, activity::FILES))
                .child(label(0., 25., w, detail, 13., MED, WHITE))
                .child(
                    self.meter_color(w, Some(value), activity::FILES)
                        .top(px(41.)),
                );
        }
        if let Some(local) = LocalWork::for_transfer(t) {
            let progress = local.fraction();
            let mut d = rect(x, y, w, 46.);
            if w < 160. && local.applying {
                let second = progress.filter(|_| w >= 124.).map_or_else(
                    || "изменений".to_string(),
                    |p| format!("изменений · {}", percent(p)),
                );
                d = d
                    .child(label(0., 8., w, "Применение", 13., BOLD, activity::FILES))
                    .child(label(0., 25., w, second, 13., BOLD, activity::FILES));
            } else {
                let detail = match progress {
                    Some(p) if w < 195. => Some(percent(p)),
                    Some(p) => local
                        .amount(w < 290.)
                        .map(|n| format!("{n} · {}", percent(p))),
                    None => local
                        .network(t)
                        .or_else(|| local.disk_note().map(str::to_owned)),
                };
                d = d.child(label(
                    0.,
                    if detail.is_some() { 6. } else { 17. },
                    w,
                    local.inline_label(w),
                    13.,
                    BOLD,
                    activity::FILES,
                ));
                if let Some(text) = detail {
                    d = d.child(label(0., 25., w, text, 13., MED, WHITE));
                }
            }
            return d.child(self.meter_color(w, progress, activity::FILES).top(px(41.)));
        }
        let pending = self.transfer_pending(t);
        let status = if pending {
            "Подготовка"
        } else {
            self.rt.installs.label(t)
        };
        let status = if w >= 171. {
            format!("{} · {status}", t.target.store().label())
        } else {
            status.to_owned()
        };
        let value = if pending { None } else { stage_progress(t) };
        let (done, total) = t.display_counts();
        let kind = t.count_label(self.rt.installs.contains(&t.target));
        let count = if let Some(v) = value {
            if w < 173. {
                format!("{kind} · {}", bytes(total))
            } else if w < 247. {
                format!("{kind} · {} · {}", bytes(total), percent(v))
            } else {
                format!(
                    "{kind} · {}  ·  {} / {}",
                    percent(v),
                    bytes(done),
                    bytes(total)
                )
            }
        } else if let Some(reason) = self.queued_reason(t) {
            reason
        } else if total > 0 {
            format!("{kind} · {}", bytes(total))
        } else if let Some(disk) = t.disk {
            format!("Диск {disk}")
        } else if pending {
            "Ожидаем данные".into()
        } else if self.rt.installs.contains(&t.target) {
            "Подготовка файлов".into()
        } else {
            "Ожидаем данные".into()
        };
        let rate = if t.phase == Phase::Verifying {
            self.rt
                .installs
                .activity(t)
                .map(|a| a.file_rate())
                .unwrap_or_default()
        } else {
            t.speed
        };
        let speed = w >= 250. && rate > 0;
        let bits = t.phase == Phase::Downloading && self.rt.prefs.network_bits;
        let speed_w = if bits { 112. } else { 98. };
        rect(x, y, w, 46.)
            .child(label(
                0.,
                6.,
                if speed { w - speed_w - 2. } else { w },
                status,
                13.,
                BOLD,
                0x78bfff,
            ))
            .when(speed, |d| {
                d.child(
                    label(
                        w - speed_w,
                        6.,
                        speed_w,
                        rate_label(rate, bits),
                        13.,
                        MED,
                        WHITE,
                    )
                    .text_align(TextAlign::Right),
                )
            })
            .child(label(0., 25., w, count, 13., MED, WHITE))
            .when(
                value.is_some() || !matches!(t.phase, Phase::Paused | Phase::Queued),
                |row| row.child(self.meter(w, value).top(px(41.))),
            )
    }
    pub(super) fn download_game(&self, t: &Transfer) -> Option<usize> {
        self.games.iter().position(|g| {
            g.sources.iter().any(|s| t.matches(&s.target)) || t.target == Target::Steam(g.steam)
        })
    }
    pub(crate) fn show_download(&self, t: &Transfer) -> bool {
        !self.blocked(
            if let Target::Steam(id) = t.target {
                id
            } else {
                0
            },
            &t.title,
        ) && self
            .download_game(t)
            .is_none_or(|i| !self.hidden(&self.games[i]))
    }
    pub(super) fn download_count(&self) -> usize {
        self.rt
            .transfers
            .iter()
            .filter(|t| self.show_download(t))
            .count()
    }
    pub(super) fn app_update_panel(&self, y: f32, w: f32, cx: &mut Cx) -> Div {
        let update = &self.rt.updater;
        let mut d = panel(0., y, w, 64., 13.)
            .child(glyph(18., 32., "download", 20., 0x74bcff))
            .child(label(
                52.,
                32.,
                w - if update.action().is_some() { 235. } else { 72. },
                update.label(),
                15.,
                MED,
                WHITE,
            ));
        if let Some(action) = update.action() {
            d = d.child(chip(
                "app-update",
                w - 172.,
                13.,
                158.,
                action,
                true,
                A::AppUpdate,
                cx,
            ));
        }
        if let crate::update::State::Downloading(_, percent) = update.state {
            d = d.child(
                rect(52., 50., w - 76., 3.)
                    .rounded_full()
                    .bg(rgb(HOVER))
                    .child(
                        rect(0., 0., (w - 76.) * percent as f32 / 100., 3.)
                            .rounded_full()
                            .bg(rgb(0x74bcff)),
                    ),
            );
        }
        d
    }
    pub(super) fn downloads(&self, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let now = library::now();
        let tasks: Vec<_> = self
            .rt
            .transfers
            .iter()
            .enumerate()
            .filter(|(_, t)| self.show_download(t))
            .map(|(n, t)| (n, t, self.download_section(t, now)))
            .collect();
        let mut summary = queue_summary::Summary::default();
        let mut d = rect(0., 0., w, h);
        let mut y = 111.;
        let mut active = 0;
        for &(n, t, section) in &tasks {
            if !self.rt.installs.is_removing(t) {
                summary.add(t, section, self.rt.installs.contains(&t.target));
            }
            if section == Section::Active {
                let (card, height) = self.activity_card(n, y, w, cx);
                d = d.child(card);
                y += height + 18.;
                active += 1;
            }
        }
        if active > 0 {
            y += 10.;
        }
        let details = summary.line(w);
        let mid = if details.is_some() { 52. } else { 62. };
        d = d
            .child(btn(
                "download-back",
                0.,
                mid - 19.,
                42.,
                39.,
                "",
                "back",
                A::Back,
                cx,
            ))
            .child(label(58., mid, w - 246., "Загрузки", 31., BOLD, WHITE))
            .when_some(details, |header, line| header.child(line))
            .child(btn(
                "queue-settings",
                w - 172.,
                mid - 20.,
                172.,
                40.,
                "Настройки",
                "gear",
                A::Ui(Cmd::SettingsTab(3)),
                cx,
            ));
        if !self.rt.transfer_msg.is_empty() {
            let message = &self.rt.transfer_msg;
            let lines = product_page::lines(message, w, 15., REG, cx).max(1);
            d = d.child(product_page::paragraph(message, w, 15., 22., lines, SOFT).top(px(y)));
            y += lines as f32 * 22. + 18.;
        }
        if self.rt.updater.state != crate::update::State::Off {
            d = d.child(self.app_update_panel(y, w, cx));
            y += 90.;
        }
        let mut policy_shown = false;
        let empty_next = active > 0 && !tasks.iter().any(|(_, _, s)| *s != Section::Active);
        for (group, title) in [
            (Section::Next, "Далее"),
            (Section::Scheduled, "Запланировано"),
            (Section::Paused, "На паузе"),
            (Section::Updates, "Доступные обновления"),
        ] {
            let count = tasks
                .iter()
                .filter(|(_, _, section)| *section == group)
                .count();
            if count == 0 && !(group == Section::Next && empty_next) {
                continue;
            }
            let heading = format!("{title}  ·  {count}");
            d = d.child(label(0., y + 15., w, heading, 22., BOLD, WHITE));
            if !policy_shown && w > 594. {
                policy_shown = true;
                let policy = if self.rt.prefs.disable_update_scan {
                    "Проверка отключена"
                } else {
                    self.rt.prefs.game_updates.label()
                };
                d = d.child(
                    label(
                        w - 264.,
                        y + 15.,
                        264.,
                        format!("Обновления игр  ·  {policy}"),
                        14.,
                        MED,
                        SOFT,
                    )
                    .text_right(),
                );
            }
            y += 46.;
            if count == 0 {
                d = d.child(label(
                    0.,
                    y + 7.,
                    w,
                    "В очереди нет загрузок",
                    15.,
                    REG,
                    MUTED,
                ));
                y += 28.;
            }
            for &(n, t, section) in &tasks {
                if section != group {
                    continue;
                }
                let updates = t.phase == Phase::Update;
                let i = self.download_game(t);
                let pic = if w < 870. { 107. } else { 192. };
                let title = i.map_or_else(|| t.title.clone(), |i| self.games[i].title.clone());
                let mut row = panel(0., y, w, 126., 15.);
                if let Some(i) = i {
                    row = row.child(anchored_click(
                        format!("task-{i}-{n}"),
                        rect(10., 10., pic, 106.)
                            .rounded(px(11.))
                            .bg(rgb(HOVER))
                            .child(picture(
                                self.games[i].library_art(Small),
                                Small,
                                pic,
                                106.,
                                11.,
                            )),
                        A::Go(P::Game(i)),
                        cx,
                        Some([0., 0., pic, 106.]),
                    ));
                } else {
                    row = row.child(glyph(
                        10. + pic * 0.5 - 17.,
                        63.,
                        t.target.store().icon(),
                        34.,
                        SOFT,
                    ));
                }
                let x = pic + 31.;
                let managed = self.rt.installs.contains(&t.target);
                let controllable = self.rt.installs.can_control(t) || updates;
                let external = !controllable && !managed;
                let inner = w - x - if controllable || external { 180. } else { 22. };
                let local = LocalWork::for_transfer(t);
                let removal = self.removal_status(t);
                let progress = stage_progress(t).filter(|_| removal.is_none());
                let (done, total) = if removal.is_some() {
                    (0, 0)
                } else {
                    local.map_or_else(
                        || t.display_counts(),
                        |work| work.counts.unwrap_or_default(),
                    )
                };
                let kind = t.count_label(managed);
                let busy = matches!(
                    t.phase,
                    Phase::Downloading | Phase::Staging | Phase::Waiting | Phase::Verifying
                );
                let (title_y, status_y) = if progress.is_some() {
                    (24., 51.)
                } else if busy {
                    (32., 63.)
                } else {
                    (45., 80.)
                };
                let color = match t.phase {
                    Phase::Paused | Phase::Queued => MUTED,
                    Phase::Verifying | Phase::Staging => activity::FILES,
                    _ => activity::NET,
                };
                let mut status = if let Some(status) = removal {
                    status.label.to_owned()
                } else if self.transfer_pending(t) {
                    "Подготовка".to_owned()
                } else {
                    self.rt.installs.label(t).to_owned()
                };
                if let Some(disk) = t.disk {
                    status.push_str(&format!("  ·  Диск {disk}"));
                }
                if let Some(reason) = self.queued_reason(t) {
                    status.push_str(&format!("  ·  {reason}"));
                } else if let Some(stamp) = steam_schedule(t, now) {
                    let when = stamp
                        .to_zoned(jiff::tz::TimeZone::system())
                        .strftime("%d.%m в %H:%M")
                        .to_string();
                    status = format!("Steam  ·  {when}");
                }
                let mut title_w = inner;
                if let Some(value) = progress {
                    title_w -= 84.;
                    row = row
                        .child(
                            label(x + title_w, title_y, 84., percent(value), 16., BOLD, color)
                                .text_right(),
                        )
                        .child(
                            rect(x, 74., inner, 6.)
                                .rounded_full()
                                .bg(rgb(0x424242))
                                .when(value > 0., |bar| {
                                    bar.child(
                                        rect(0., 0., inner * value, 6.)
                                            .rounded_full()
                                            .bg(rgb(color)),
                                    )
                                }),
                        )
                        .child(label(
                            x,
                            101.,
                            inner,
                            local.and_then(|work| work.amount(false)).unwrap_or_else(|| {
                                format!("{kind} · {} / {}", bytes(done), bytes(total))
                            }),
                            14.,
                            MED,
                            SOFT,
                        ));
                } else {
                    if total > 0 {
                        title_w -= 148.;
                        row = row.child(
                            label(
                                x + title_w,
                                title_y,
                                148.,
                                format!("{kind} · {}", bytes(total)),
                                15.,
                                MED,
                                SOFT,
                            )
                            .text_right(),
                        );
                    }
                    if busy {
                        row = row.child(self.meter(inner, None).left(px(x)).top(px(92.)));
                    }
                }
                let status_w = inner - 23.;
                row = row
                    .child(label(x, title_y, title_w, title, 18., BOLD, WHITE))
                    .child(glyph(x, status_y, t.target.store().icon(), 16., MUTED))
                    .child(label(x + 23., status_y, status_w, status, 14., MED, SOFT));
                if !controllable {
                    if external {
                        row = row.child(
                            label(
                                w - 164.,
                                63.,
                                144.,
                                format!("В {}", t.target.store().label()),
                                14.,
                                MED,
                                MUTED,
                            )
                            .text_right(),
                        );
                    }
                    d = d.child(row);
                    y += 142.;
                    continue;
                }
                let (name, symbol) = self.rt.installs.command(t);
                let command = Cmd::Transfer(self.rt.transfer_key(n));
                if managed {
                    row = row.child(btn(
                        format!("cancel-task-{n}"),
                        w - 158.,
                        68.,
                        138.,
                        38.,
                        "Отменить",
                        "x",
                        A::Ui(Cmd::AskCancel(self.rt.transfer_key(n))),
                        cx,
                    ));
                }
                d = d.child(row.child(btn(
                    format!("transfer{n}"),
                    w - 158.,
                    if managed { 20. } else { 41. },
                    138.,
                    if managed { 38. } else { 44. },
                    name,
                    symbol,
                    A::Ui(command),
                    cx,
                )));
                y += 142.;
            }
            y += 17.;
        }
        let finished = self.finished_downloads(now);
        if !finished.is_empty() {
            let (section, height) = self.download_history_view(w, &finished, cx);
            d = d.child(section.top(px(y)));
            y += height;
        } else if tasks.is_empty() {
            d = d
                .child(
                    label(
                        0.,
                        y + 40.,
                        w,
                        "В очереди пока нет загрузок",
                        21.,
                        MED,
                        SOFT,
                    )
                    .text_align(TextAlign::Center),
                )
                .child(btn(
                    "to-games",
                    w * 0.5 - 105.,
                    y + 82.,
                    210.,
                    43.,
                    "Выбрать игру",
                    "library",
                    A::Go(P::Games),
                    cx,
                ));
            y += 172.;
        }
        (d, y + 42.)
    }
    pub(super) fn showcase(&self, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let games: Vec<_> = self
            .games
            .iter()
            .enumerate()
            .filter(|(_, g)| self.public_game(g))
            .collect();
        let (mut d, mut y) = self.profile_header(w, h, &games, cx);
        if self.page != P::Showcase
            || self.editor_open()
            || self.wardrobe_open()
            || self.rt.decorations.friend.is_some()
        {
            return (d, y);
        }
        let mut rare: Vec<_> = games
            .iter()
            .flat_map(|&(i, g)| {
                g.awards.iter().enumerate().filter_map(move |(j, a)| {
                    a.percent.filter(|p| a.earned && *p > 0.).map(|p| (i, j, p))
                })
            })
            .collect();
        rare.sort_by(|a, b| a.2.total_cmp(&b.2));
        if !rare.is_empty() {
            d=d.child(label(0.,y,w,"Редкие достижения Steam",22.,BOLD,WHITE)).child(label(0.,y+30.,w,"Среди полученных достижений в играх из библиотеки. Процент показывает долю игроков, открывших достижение.",14.,REG,MUTED));
            y += 64.;
            let cols = if w > 1050. { 3 } else { 2 };
            let width = (w + 14.) / cols as f32 - 14.;
            for (k, &(i, j, percent)) in rare.iter().take(6).enumerate() {
                let g = &self.games[i];
                let a = &g.awards[j];
                let image = rect(13., 14., 62., 62.)
                    .bg(rgb(HOVER))
                    .rounded(px(9.))
                    .flex()
                    .items_center()
                    .justify_center();
                let badge = if let Some(p) = &a.image {
                    image.child(art::framed(img(p.clone()), 62., 62., 9.))
                } else if let Some(url) = &a.remote {
                    let tag = art::remote(
                        format!("award-{}-{j}", g.steam),
                        [String::new(), url.clone(), String::new()],
                    );
                    image.child(picture(tag, Small, 62., 62., 9.))
                } else {
                    image.child(icon("trophy", 25., SOFT))
                };
                let tile = rect(
                    (k % cols) as f32 * (width + 14.),
                    y + (k / cols) as f32 * 104.,
                    width,
                    90.,
                )
                .rounded(px(12.))
                .bg(rgb(PANEL))
                .child(badge)
                .child(label(
                    89.,
                    24.,
                    width - 102.,
                    a.name.clone(),
                    15.,
                    MED,
                    WHITE,
                ))
                .child(label(
                    89.,
                    46.,
                    width - 102.,
                    g.title.clone(),
                    13.,
                    REG,
                    SOFT,
                ))
                .child(label(
                    89.,
                    67.,
                    width - 102.,
                    format!("{percent:.1}% игроков"),
                    13.,
                    MED,
                    GREEN,
                ));
                d = d.child(
                    click(format!("rare{k}"), tile, A::Show(D::Trophy(i, j)), cx)
                        .hover(|s| s.bg(rgb(HOVER))),
                );
            }
            y += rare.len().min(6).div_ceil(cols) as f32 * 104. + 32.;
        }
        d = d
            .child(label(
                0.,
                y,
                w - 238.,
                "Больше всего времени",
                22.,
                BOLD,
                WHITE,
            ))
            .child(btn(
                "profile-stats",
                w - 191.,
                y - 20.,
                191.,
                40.,
                "Вся статистика",
                "arrow",
                A::Go(P::Stats),
                cx,
            ));
        let mut top = games;
        top.sort_by_key(|(_, g)| std::cmp::Reverse(g.time));
        y += 47.;
        let cols = (w / 176.).floor().clamp(3., 7.) as usize;
        let cw = (w + 16.) / cols as f32 - 16.;
        for (n, &(i, _)) in top.iter().take(cols).enumerate() {
            d = d.child(self.card(i, n as f32 * (cw + 16.), y, cw, cx));
        }
        (d, y + cw * 1.5 + 100.)
    }
}
