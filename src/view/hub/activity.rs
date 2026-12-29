use super::*;

pub(in crate::view) const NET: u32 = 0x79c4ff;
pub(in crate::view) const FILES: u32 = 0x94dbab;
const SURFACE: u32 = 0x1d2126;

// Both series use the same time and byte scales. Never extend the first
// sample to the left edge or interpolate a transfer over a sleeping PC.
pub(in crate::view) fn chart(history: Vec<(f32, u64, u64)>, w: f32, h: f32) -> Div {
    let mut frame = rect(0., 0., w, h).overflow_hidden();
    for i in 0..=3 {
        frame = frame.child(rect(0., (h - 1.) * i as f32 / 3., w, 1.).bg(rgba(0xffffff21)));
    }
    let peak = history
        .iter()
        .map(|&(_, a, b)| a.max(b))
        .max()
        .unwrap_or_default();
    if peak == 0 {
        return frame;
    }
    frame.child(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let step = w / 61.;
                let mut path = PathBuilder::stroke(px(2.));
                let rate_h = |n: u64| (h - 4.).max(0.) * (n as f32 / peak as f32);
                let mut last = None;
                let mut has_files = false;
                for &(ago, wire, disk) in &history {
                    let at = bounds.origin.x + px(step * (60.5 - ago.clamp(0., 60.)));
                    if wire > 0 {
                        let height = rate_h(wire).max(1.);
                        let bar = Bounds::new(
                            point(at - px(step * 0.36), bounds.origin.y + px(h - height - 1.)),
                            size(px((step * 0.72).max(1.)), px(height)),
                        );
                        window.paint_quad(fill(bar, rgba(0x46aaffce)).corner_radii(px(1.)));
                    }
                    let p = point(at, bounds.origin.y + px(h - rate_h(disk) - 1.));
                    if last.is_none_or(|prev: f32| prev - ago > 5.5) {
                        path.move_to(p);
                    } else {
                        path.line_to(p);
                    }
                    last = Some(ago);
                    has_files |= disk > 0;
                }
                if has_files {
                    if let Ok(p) = path.build() {
                        window.paint_path(p, rgb(FILES));
                    }
                }
            },
        )
        .size_full(),
    )
}

fn speed(rate: Option<u64>, bits: bool) -> String {
    rate.map_or_else(|| "—".into(), |n| rate_label(n, bits))
}

fn metrics(w: f32, t: &Transfer, sample: Option<&crate::install::Sample>, bits: bool) -> Div {
    let measured = sample.filter(|a| a.network_available);
    let net = measured
        .map(|_| t.speed)
        .or_else(|| (t.speed > 0).then_some(t.speed));
    let peak = sample
        .filter(|a| a.peak() > 0 || a.network_available)
        .map(|a| a.peak());
    let disk = sample.filter(|a| a.disk_available).map(|a| a.file_rate());
    let col = w / 3.;
    let mut d = rect(0., 0., w, 76.);
    for (i, (name, rate, color, as_bits)) in [
        ("Сеть", net, NET, bits),
        ("Пик сети", peak, NET, bits),
        ("Диск", disk, FILES, false),
    ]
    .into_iter()
    .enumerate()
    {
        let x = col * i as f32;
        let text = speed(rate, as_bits);
        let size = (col / (text.chars().count().max(7) as f32 * 0.65)).clamp(14., 22.);
        d = d
            .child(rect(x, 12., 8., 8.).rounded_full().bg(rgb(color)))
            .child(label(x + 15., 16., col - 20., name, 14., MED, SOFT))
            .child(label(x, 46., col - 4., text, size, BOLD, WHITE));
    }
    d.child(rect(0., 72., w, 1.).bg(rgba(0xffffff16)))
}

fn progress_line(y: f32, w: f32, title: &str, done: u64, total: u64, color: u32) -> Div {
    let f = library::downloads::fraction(done, total);
    let value = format!(
        "{} / {}  ·  {}",
        bytes(done.min(total)),
        bytes(total),
        percent(f)
    );
    let left = if w < 430. { 131. } else { w * 0.4 };
    let size = if w < 390. { 13. } else { 14. };
    rect(0., y, w, 46.)
        .child(label(0., 10., left, title, size, MED, BRIGHT))
        .child(label(left, 10., w - left, value, size, MED, WHITE).text_right())
        .child(
            rect(0., 29., w, 6.)
                .rounded_full()
                .bg(rgb(0x414951))
                .when(f > 0., |bar| {
                    bar.child(
                        rect(0., 0., (w * f).max(3.).min(w), 6.)
                            .rounded_full()
                            .bg(rgb(color)),
                    )
                }),
        )
}

fn separate_staging(t: &Transfer, native: bool) -> Option<(u64, u64)> {
    if t.phase != Phase::Downloading || t.is_patch() {
        return None;
    }
    if native {
        t.active_payload().map(|_| (t.done, t.total))
    } else {
        t.staged
    }
    .filter(|&(_, total)| total != 0)
}

fn transfer_note(t: &Transfer, native: bool, received: u64) -> String {
    if let Some(local) = LocalWork::for_transfer(t) {
        return local.network(t).unwrap_or_default();
    }
    if t.native_update || native && t.phase == Phase::Verifying {
        return match (t.phase, t.payload) {
            (_, Some((_, 0))) => "Все данные уже на диске".into(),
            (_, Some((done, total))) if total > done => {
                format!("Скачать ещё  ·  {}", bytes(total - done))
            }
            (_, Some((_, total))) => format!("Скачано  ·  {}", bytes(total)),
            (_, None) if received > 0 => format!("Получено по сети  ·  {}", bytes(received)),
            (_, None) if t.native_update => String::new(),
            (_, None) if t.total > 0 => "Ищем готовые файлы на диске".into(),
            (_, None) => String::new(),
        };
    }
    if native && t.phase == Phase::Staging {
        return "Перенос готовых файлов".into();
    }
    if native && received > 0 {
        return format!("Получено по сети  ·  {}", bytes(received));
    }
    if t.total > t.done {
        if t.displays_files(native) {
            return format!("Обработать на диске  ·  {}", bytes(t.total - t.done));
        }
        if t.download_counter {
            return format!("Скачать ещё  ·  {}", bytes(t.total - t.done));
        }
        return format!("Объём загрузки  ·  {}", bytes(t.total));
    }
    if native {
        "Обработка локальных файлов".into()
    } else if t.done > 0 && t.phase == Phase::Downloading {
        format!("Получено по сети  ·  {}", bytes(t.done))
    } else {
        "Нет данных об объёме".into()
    }
}

impl Launcher {
    fn transfer_data(
        &self,
        w: f32,
        t: &Transfer,
        sample: Option<&crate::install::Sample>,
        native: bool,
    ) -> Div {
        let mut d = rect(0., 0., w, 112.);
        if let Some(local) = LocalWork::for_transfer(t) {
            let progress = local.fraction();
            let title = if local.applying || t.local_check_label().is_some() {
                local.label()
            } else if progress.is_some() {
                "Чтение с диска"
            } else {
                "Проверка файлов на диске"
            };
            let title_w = if progress.is_some() { w - 80. } else { w };
            d = d.child(label(0., 12., title_w, title, 17., MED, WHITE));
            if let Some(p) = progress {
                d = d
                    .child(label(w - 80., 12., 80., percent(p), 16., BOLD, FILES).text_right())
                    .child(self.meter_color(w, progress, FILES).top(px(35.)));
            }
            if let Some(count) = local.amount(false) {
                d = d.child(label(0., 61., w, count, 15., MED, BRIGHT));
            }
            if let Some(network) = local.network(t) {
                let top = if progress.is_some() { 88. } else { 51. };
                d = d.child(label(0., top, w, network, 14., MED, NET));
            }
            return d;
        }
        if let Some((done, total)) = separate_staging(t, native) {
            let (downloaded, size) = t.active_payload().unwrap_or((t.done, t.total));
            if size > 0 && (native || t.download_counter) {
                d = d.child(progress_line(
                    if native { 58. } else { 0. },
                    w,
                    &format!("Сеть · ещё {}", bytes(size.saturating_sub(downloaded))),
                    downloaded,
                    size,
                    NET,
                ));
            } else {
                d = d
                    .child(label(
                        0.,
                        12.,
                        w,
                        if size > 0 {
                            format!("Объём загрузки  ·  {}", bytes(size))
                        } else {
                            "Считаем объём загрузки…".to_owned()
                        },
                        14.,
                        MED,
                        SOFT,
                    ))
                    .child(self.meter(w, None).top(px(29.)));
            }
            return d.child(progress_line(
                if native { 0. } else { 58. },
                w,
                if native {
                    "Размер установки"
                } else {
                    "Установка файлов"
                },
                done,
                total,
                FILES,
            ));
        }
        let files = t.displays_files(native);
        let name = match t.phase {
            Phase::Verifying => "Проверка файлов",
            Phase::Staging => "Установка файлов",
            _ if t.is_patch() => "Загрузка патча",
            _ if native => "Файлы игры",
            _ => "Загрузка данных",
        };
        if t.progress().is_some() {
            let (done, total) = t.display_counts();
            d = d.child(progress_line(
                0.,
                w,
                name,
                done,
                total,
                if files { FILES } else { NET },
            ));
        } else {
            d = d
                .child(label(
                    0.,
                    12.,
                    w,
                    if self.transfer_pending(t) {
                        "Подготовка файлов"
                    } else {
                        name
                    },
                    14.,
                    MED,
                    SOFT,
                ))
                .child(self.meter(w, None).top(px(29.)));
        }
        let info = transfer_note(t, native, sample.map_or(0, |a| a.received));
        d.child(label(0., 68., w, info, 14., MED, SOFT))
    }

    pub(super) fn activity_card(&self, n: usize, y: f32, w: f32, cx: &mut Cx) -> (Div, f32) {
        let t = &self.rt.transfers[n];
        let installed = self.rt.installs.activity(t);
        let native = installed.is_some();
        let sample = installed.or_else(|| self.rt.external_activity(t));
        let queued = self.rt.installs.contains(&t.target);
        let stacked = w < 728.;
        let art_w = if stacked { w } else { (w * 0.55).min(w - 399.) };
        let art_h = if stacked { 201. } else { 288. };
        let h = if stacked { art_h + 267. } else { art_h };
        let pad = if art_w < 415. { 18. } else { 25. };
        let gw = art_w - 2. * pad;
        let game = self.download_game(t);
        let mut cover = rect(0., 0., art_w, art_h).overflow_hidden();
        if let Some(i) = game {
            cover = cover.child(library_backdrop(&self.games[i], art_w, art_h, 0., 0.));
        }
        cover = cover
            .child(fade(art_w, art_h, 0., 0x0d131bff, 0x0d131b00, 0.83))
            .child(
                fade(art_w, art_h * 0.75, 180., 0x0d131b00, 0x0d131b8f, 0.44).top(px(art_h * 0.25)),
            );
        if !stacked {
            cover = cover.child(fade(
                art_w,
                art_h,
                270.,
                (SURFACE << 8) | 255,
                SURFACE << 8,
                0.38,
            ));
        }
        let lh = if stacked { 57. } else { 86. };
        if let Some(i) = game {
            cover = cover.child(library_logo(
                &self.games[i],
                pad,
                18.,
                (gw * 0.66).clamp(194., 328.).min(gw),
                lh,
            ));
        } else {
            cover = cover.child(label(
                pad,
                18. + lh * 0.5,
                gw,
                t.title.clone(),
                24.,
                BOLD,
                WHITE,
            ));
        }
        let local = LocalWork::for_transfer(t).is_some();
        let status = if local && !t.is_patch() {
            "Установка"
        } else if local {
            "Обновление"
        } else if self.transfer_pending(t) {
            "Подготовка"
        } else {
            self.rt.installs.label(t)
        };
        let name = if let Some(disk) = t.disk {
            format!("{}  ·  {status}  ·  Диск {disk}", t.target.store().label())
        } else {
            format!("{}  ·  {status}", t.target.store().label())
        };
        cover = cover
            .child(glyph(pad, lh + 38., t.target.store().icon(), 17., WHITE))
            .child(label(pad + 25., lh + 38., gw - 25., name, 14., MED, WHITE));
        let graph_y = lh + 63.;
        let graph_h = art_h - graph_y - 41.;
        let history: Vec<_> = sample.map(|a| a.history().collect()).unwrap_or_default();
        let empty = history.len() < 2;
        cover = cover.child(chart(history, gw, graph_h).left(px(pad)).top(px(graph_y)));
        if empty {
            cover = cover.child(
                label(
                    pad,
                    graph_y + graph_h * 0.5,
                    gw,
                    if sample.is_some() {
                        "Собираем данные…"
                    } else if queued {
                        "Подготовка файлов"
                    } else {
                        "Клиент не передал показатели"
                    },
                    14.,
                    MED,
                    SOFT,
                )
                .text_center(),
            );
        }
        cover = cover
            .child(label(
                pad,
                art_h - 21.,
                gw * 0.5,
                "60 с назад",
                12.,
                MED,
                SOFT,
            ))
            .child(
                label(
                    art_w - pad - gw * 0.5,
                    art_h - 21.,
                    gw * 0.5,
                    "Сейчас",
                    12.,
                    MED,
                    SOFT,
                )
                .text_right(),
            );
        let mut d = rect(0., y, w, h).bg(rgb(SURFACE));
        d = if let Some(i) = game {
            d.child(anchored_click(
                format!("task-{i}-{n}"),
                cover,
                A::Go(P::Game(i)),
                cx,
                Some([0., 0., art_w, art_h]),
            ))
        } else {
            d.child(cover)
        };
        let x = if stacked { pad } else { art_w + 12. };
        let data_w = w - x - pad;
        let top = if stacked { art_h + 10. } else { 18. };
        d = d
            .child(
                metrics(data_w, t, sample, self.rt.prefs.network_bits)
                    .left(px(x))
                    .top(px(top)),
            )
            .child(
                self.transfer_data(data_w, t, sample, native)
                    .left(px(x))
                    .top(px(top + 92.)),
            );
        let actions = self.rt.installs.can_control(t);
        let eta = sample
            .and_then(|a| a.estimate(t))
            .or_else(|| t.eta())
            .filter(|_| !local)
            .map(time_left);
        let has_eta = eta.is_some();
        let label_w = data_w
            - if actions {
                if data_w < 435. {
                    166.
                } else {
                    256.
                }
            } else {
                0.
            };
        let check = check_clock(installed, t).filter(|_| queued && actions && label_w >= 175.);
        let show_time = check.is_some();
        let info = check
            .or_else(|| eta.map(|s| format!("Осталось {s}")))
            .unwrap_or_else(|| {
                if !queued {
                    format!("Управление в {}", t.target.store().label())
                } else if !actions && native && t.phase != Phase::Staging {
                    "Останавливаем…".into()
                } else if t.phase == Phase::Staging {
                    "Завершаем установку".into()
                } else if t.phase == Phase::Verifying {
                    "Проверяем файлы".into()
                } else {
                    "Оцениваем время…".into()
                }
            });
        if show_time || !local || !queued || !actions && native && !t.applying_changes() {
            d = d.child(glyph(x, h - 42., "clock", 17., SOFT)).child(label(
                x + 25.,
                h - 42.,
                label_w - 25.,
                info,
                14.,
                MED,
                BRIGHT,
            ));
        }
        if actions {
            let (name, symbol) = self.rt.installs.command(t);
            let short = data_w < 435.;
            let stop_w = if short { 44. } else { 121. };
            let pause_w = if short { 99. } else { 110. };
            let end = w - pad;
            d = d
                .child(btn(
                    format!("cancel-task-{n}"),
                    end - stop_w - pause_w - 10.,
                    h - 63.,
                    stop_w,
                    42.,
                    if short { "" } else { "Отменить" },
                    "x",
                    A::Ui(Cmd::AskCancel(self.rt.transfer_key(n))),
                    cx,
                ))
                .child(
                    btn(
                        format!("transfer{n}"),
                        end - pause_w,
                        h - 63.,
                        pause_w,
                        42.,
                        name,
                        symbol,
                        A::Ui(Cmd::Transfer(self.rt.transfer_key(n))),
                        cx,
                    )
                    .bg(rgb(0x265d92)),
                );
        } else if !queued && has_eta {
            d = d.child(
                label(
                    x + data_w * 0.5,
                    h - 42.,
                    data_w * 0.5,
                    format!("Управление в {}", t.target.store().label()),
                    14.,
                    MED,
                    SOFT,
                )
                .text_right(),
            );
        }
        (rounded_edges(d, w, h, 18.), h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    #[test]
    fn patch_local_clock_never_calls_elapsed_time_an_estimate() {
        assert_eq!(check_time_label(2, 0), None);
        assert_eq!(check_time_label(125, 29).as_deref(), Some("Прошло 2:05"));
        assert_eq!(
            check_time_label(125, 30).as_deref(),
            Some("Без изменений 0:30")
        );
        assert_eq!(check_time_label(3723, 0).as_deref(), Some("Прошло 1:02:03"));
    }

    #[test]
    fn patch_local_verification_separates_reading_from_the_network_plan() {
        let mut t = Transfer::pending(Target::Steam(252490), "Rust".into(), Some('D'));
        t.native_update = true;
        t.logical_speed = Some(0);
        t.phase = Phase::Verifying;
        t.done = 600_000_000;
        t.total = 56_000_000_000;
        t.staged = Some((14_000_000_000, t.total));
        let local = LocalWork::for_transfer(&t).unwrap();
        assert_eq!(local.fraction(), Some(0.25));
        assert_eq!(
            local.amount(false).as_deref(),
            Some("Проверено 14,00 ГБ из 56,00 ГБ")
        );
        assert!(transfer_note(&t, true, 0).is_empty());
        t.payload = Some((40_000_000, 140_000_000));
        assert_eq!(
            local.network(&t).as_deref(),
            Some("По сети 40,0 МБ из 140,0 МБ")
        );
        t.phase = Phase::Downloading;
        assert!(LocalWork::for_transfer(&t).is_none());
        assert_eq!(t.display_counts(), (40_000_000, 140_000_000));
        t.phase = Phase::Verifying;
        t.native_update = false;
        t.external_update = true;
        t.logical_speed = None;
        t.payload = None;
        let external = LocalWork::for_transfer(&t).unwrap();
        assert!(external.fraction().is_none());
        assert!(external.amount(false).is_none());
        assert!(external.network(&t).is_none());
        t.phase = Phase::Staging;
        let applying = LocalWork::for_transfer(&t).unwrap();
        assert_eq!(applying.label(), "Применение изменений");
        assert_eq!(applying.fraction(), Some(0.25));
        assert!(applying.network(&t).is_none());
    }

    #[test]
    fn steam_verification_never_calls_the_game_size_a_download() {
        let mut t = Transfer::pending(Target::Steam(252490), "Rust".into(), Some('D'));
        t.phase = Phase::Verifying;
        t.total = 56_000_000_000;
        assert_eq!(transfer_note(&t, true, 0), "Ищем готовые файлы на диске");
        t.payload = Some((0, 0));
        assert_eq!(transfer_note(&t, true, 0), "Все данные уже на диске");
        t.payload = Some((40_000_000, 140_000_000));
        assert_eq!(
            transfer_note(&t, true, 40_000_000),
            "Скачать ещё  ·  100,0 МБ"
        );
        t.phase = Phase::Downloading;
        assert_eq!(separate_staging(&t, true), Some((0, 56_000_000_000)));
        assert_eq!(t.display_counts(), (0, 56_000_000_000));
        t.native_update = true;
        assert_eq!(separate_staging(&t, true), None);
        assert_eq!(t.display_counts(), (40_000_000, 140_000_000));
        t.phase = Phase::Staging;
        assert!(transfer_note(&t, true, 140_000_000).is_empty());
        t.native_update = false;
        assert_eq!(
            transfer_note(&t, true, 140_000_000),
            "Перенос готовых файлов"
        );
        assert_eq!(
            transfer_note(&t, false, 0),
            "Обработать на диске  ·  56,00 ГБ"
        );
    }

    #[test]
    fn transfer_phases_keep_schedule_and_file_counters_separate() {
        let mut t = Transfer::pending(Target::Steam(1), "Patch".into(), Some('D'));
        t.phase = Phase::Update;
        t.scheduled_at = Some(300);
        assert!(steam_schedule(&t, 299).is_some());
        assert!(steam_schedule(&t, 300).is_none());
        t.phase = Phase::Downloading;
        t.done = 90;
        t.total = 100;
        assert!(steam_schedule(&t, 299).is_none());
        assert_eq!(separate_staging(&t, false), None);
        t.staged = Some((10, 200));
        assert_eq!(separate_staging(&t, false), Some((10, 200)));
        assert_eq!(separate_staging(&t, true), None);
        t.phase = Phase::Staging;
        assert_eq!(separate_staging(&t, false), None);
        for bits in [false, true] {
            assert_ne!(speed(None, bits), speed(Some(0), bits));
        }
    }
}
