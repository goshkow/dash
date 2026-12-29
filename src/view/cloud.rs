use super::*;
use crate::cloud::{Access, Action, CopyJob, Status};
mod restore;

fn act(cmd: Action) -> A {
    A::Ui(Cmd::Cloud(cmd))
}
fn size(n: u64) -> String {
    if n < 1000 {
        format!("{n} Б")
    } else {
        super::hub::bytes(n)
    }
}
fn modified(t: Option<u64>, show_seconds: bool) -> String {
    t.and_then(|s| jiff::Timestamp::from_second(s.try_into().ok()?).ok())
        .map(|x| {
            x.to_zoned(jiff::tz::TimeZone::system())
                .strftime(if show_seconds {
                    "%d.%m.%Y   %H:%M:%S"
                } else {
                    "%d.%m.%Y   %H:%M"
                })
                .to_string()
        })
        .unwrap_or_else(|| "Нет даты".into())
}
fn parts(key: &str) -> (&str, &str) {
    key.rsplit_once(['/', '\\'])
        .map_or((key, ""), |(dir, name)| (name, dir))
}
impl Launcher {
    pub(super) fn cloud_page(&self, i: usize, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        use gpui::{Animation, AnimationExt};
        let (page, height) = self.cloud_content(i, w, h, cx);
        if !self.motion || self.demo {
            return (page, height);
        }
        let review = self.rt.cloud.comparison().is_some();
        let animation =
            Animation::new(std::time::Duration::from_millis(185)).with_easing(motion::smooth);
        let direction = if review { 1. } else { -1. };
        let page = page.with_animation(
            ("cloud-content", usize::from(review)),
            animation,
            move |page, t| {
                page.opacity(0.52 + 0.48 * t)
                    .top(px(direction * 7. * (1. - t)))
            },
        );
        (rect(0., 0., w, height).child(page), height)
    }

    fn cloud_content(&self, i: usize, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let s = &self.rt.cloud;
        let epic = s.is_epic();
        let player = self.cloud_player(i);
        let service = if player.is_none() {
            "Облако"
        } else if epic {
            "Облако Epic"
        } else {
            "Steam Cloud"
        };
        let committing = matches!(s.copying, Some(CopyJob::Restore(_)));
        let back_w = if w < 465. { 38. } else { 109. };
        let back = rect(0., 40., back_w, 38.)
            .rounded_full()
            .bg(rgba(0x111111bf))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .child(icon("back", 18., WHITE))
            .when(back_w > 40., |b| b.child(font("Назад", 14., MED, WHITE)));
        let owner_w = (w - back_w - 242.).clamp(124., 224.);
        let mut d = rect(0., 0., w, h).child(label(
            back_w + 18.,
            59.,
            w - back_w - 28. - if player.is_some() { owner_w } else { 0. },
            service,
            if w < 670. { 24. } else { 29. },
            BOLD,
            WHITE,
        ));
        d = if committing {
            d.child(back.opacity(0.45))
        } else {
            d.child(click("cloud-back", back, A::Back, cx).hover(|s| s.bg(rgb(HOVER))))
        };
        let Some((slot, name, many)) = player else {
            let options = self.cloud_options(i);
            let count = options.len();
            let caption = if count == 0 {
                "Дождитесь подтверждения лицензии"
            } else {
                "Выберите аккаунт для просмотра файлов"
            };
            let width = w.min(888.);
            let left = ((w - width) / 2.).floor();
            let top = 104.;
            let head = if width < 700. { 142. } else { 174. };
            if let Some(game) = self
                .games
                .get(i)
                .filter(|g| g.steam == s.app() && self.visible(g))
            {
                d = d.child(
                    rect(left, top, width, head)
                        .rounded(px(18.))
                        .overflow_hidden()
                        .child(library_backdrop(game, width, head, 18., 0.))
                        .child(fade(width, head, 90., 0x080809f2, 0x08080935, 1.).rounded(px(18.)))
                        .child(glyph(26., head / 2. - 26., "cloud", 27., WHITE))
                        .child(label(
                            65.,
                            head / 2. - 26.,
                            width - 96.,
                            game.title.clone(),
                            22.,
                            BOLD,
                            WHITE,
                        ))
                        .child(label(
                            26.,
                            head / 2. + 18.,
                            width - 52.,
                            caption,
                            16.,
                            MED,
                            WHITE,
                        )),
                );
            }
            let y = top + head + 18.;
            let cards = self.rt.account_cards();
            for (row, (slot, name, access, store)) in options.into_iter().enumerate() {
                let Some(card) = cards.iter().find(|c| c.slot == slot && c.store == store) else {
                    continue;
                };
                let item = panel(left, y + row as f32 * 84., width, 76., 15.)
                    .child(rect(16., 13., 50., 50.).child(super::players::portrait(card, 50.)))
                    .child(label(83., 26., width - 143., name, 17., MED, WHITE))
                    .child(glyph(83., 51., store.icon(), 15., MUTED))
                    .child(label(
                        105.,
                        51.,
                        width - 165.,
                        match access {
                            Access::Ready if store == Store::Epic => "Epic Games".into(),
                            Access::Ready => format!("{} · {}", store.label(), card.status),
                            Access::Login => "Войти в Steam".into(),
                            Access::Waiting => "Подключаемся к Steam…".into(),
                        },
                        14.,
                        REG,
                        SOFT,
                    ))
                    .child(glyph(
                        width - 40.,
                        38.,
                        if access == Access::Waiting {
                            "clock"
                        } else {
                            "right"
                        },
                        18.,
                        SOFT,
                    ));
                if access == Access::Waiting {
                    d = d.child(item);
                    continue;
                }
                d = d.child(
                    click(
                        format!("cloud-owner-{}-{slot}", store.icon()),
                        item,
                        act(if store == Store::Epic {
                            Action::SelectEpic(s.revision, slot)
                        } else {
                            Action::Select(s.app(), slot)
                        }),
                        cx,
                    )
                    .hover(|v| v.bg(rgb(HOVER))),
                );
            }
            let y = y + count as f32 * 84.;
            if count != 0 {
                d = d.child(label(
                    left + 3.,
                    y + 18.,
                    width - 6.,
                    "Выбор аккаунта для запуска игры сохранится.",
                    14.,
                    REG,
                    MUTED,
                ));
            }
            return (d, (y + 61.).max(h));
        };
        let name = if many {
            self.cloud_options(i)
                .into_iter()
                .find(|row| row.0 == slot && (row.3 == Store::Epic) == epic)
                .map_or(name, |(_, name, _, _)| name)
        } else {
            name
        };
        let can_pick = many && s.copying.is_none();
        let owner = rect(w - owner_w, 40., owner_w, 40.)
            .rounded(px(11.))
            .bg(rgb(PANEL))
            .child(glyph(
                14.,
                20.,
                if epic { "epic" } else { "steam" },
                17.,
                SOFT,
            ))
            .child(label(
                41.,
                20.,
                owner_w - if can_pick { 82. } else { 51. },
                name,
                15.,
                MED,
                WHITE,
            ));
        d = if can_pick {
            d.child(
                click(
                    "cloud-owner",
                    owner.child(glyph(owner_w - 28., 20., "right", 16., SOFT)),
                    act(Action::Pick(slot)),
                    cx,
                )
                .hover(|v| v.bg(rgb(HOVER))),
            )
        } else {
            d.child(owner)
        };
        let status = if self.cloud_valid(i) {
            &s.status
        } else {
            &Status::Unavailable
        };
        let busy = self.cloud_game_busy(i);
        if let (Status::Ready(data), Some(comparison)) = (status, s.comparison()) {
            if let Some(remote) = data.files.get(comparison.row) {
                let (panel, bottom) =
                    restore::review(self, i, w, slot, comparison, remote, busy, cx);
                return (d.child(panel), h.max(bottom));
            }
        }
        let loading = matches!(status, Status::Loading);
        let history = s.epic_snapshot().filter(|(_, total, _)| *total > 1);
        let mut hero = panel(0., 106., w, 119., 18.)
            .child(
                rect(20., 20., 48., 48.)
                    .bg(rgba(0xffffff0f))
                    .rounded(px(14.))
                    .child(glyph(11., 24., "cloud", 26., WHITE)),
            )
            .child(label(
                83.,
                32.,
                w - 242.,
                self.games[i].title.clone(),
                18.,
                BOLD,
                WHITE,
            ));
        if committing {
            hero = hero.child(glyph(w - 43., 42., "clock", 20., SOFT));
        } else if s.copying.is_some() {
            hero = hero.child(btn(
                "cloud-cancel",
                w - 137.,
                22.,
                115.,
                39.,
                "Отменить",
                "",
                act(Action::Cancel(slot, s.revision)),
                cx,
            ));
        } else if !loading {
            hero = hero.child(btn(
                "cloud-refresh",
                w - 137.,
                22.,
                115.,
                39.,
                if history.is_some_and(|(index, _, _)| index != 0) {
                    "К последней"
                } else {
                    "Обновить"
                },
                "",
                act(Action::Refresh(slot)),
                cx,
            ));
        }
        if let Some((index, total, stamp)) = history {
            let date = modified(Some(stamp), w >= 520.);
            let title = if w < 520. {
                format!("{} / {total}  ·  {date}", index + 1)
            } else {
                format!("Копия {} из {total}    ·    {date}", index + 1)
            };
            let bw = if w < 430. { 38. } else { 82. };
            let older = w - 22. - bw;
            let newer = older - bw - 8.;
            hero = hero.child(label(22., 91., newer - 32., title, 14., MED, SOFT));
            for (id, x, text, arrow, next) in [
                ("cloud-newer", newer, "Новее", "left", index.checked_sub(1)),
                (
                    "cloud-older",
                    older,
                    "Старее",
                    "right",
                    (index + 1 < total).then_some(index + 1),
                ),
            ] {
                let button = rect(x, 74., bw, 34.).rounded(px(10.)).child(if bw < 50. {
                    glyph((bw - 18.) / 2., 17., arrow, 18., WHITE)
                } else {
                    label(0., 17., bw, text, 14., MED, WHITE).text_align(TextAlign::Center)
                });
                hero = if let Some(index) = next.filter(|_| s.copying.is_none()) {
                    let action = act(Action::Snapshot {
                        slot,
                        revision: s.revision,
                        index,
                    });
                    hero.child(
                        click(id, button.bg(rgb(0x313131)), action, cx)
                            .hover(|b| b.bg(rgb(0x414141))),
                    )
                } else {
                    hero.child(button.opacity(0.38))
                };
            }
        }
        let Status::Ready(data) = status else {
            let (summary, line) = if loading {
                (
                    "Получаем список файлов",
                    if epic {
                        "Ищем последнюю копию в Epic Games…"
                    } else {
                        "Загрузка данных из Steam…"
                    },
                )
            } else if epic {
                ("Копия Epic недоступна", "Проверьте вход в Epic Games. Некоторые игры используют другой формат сохранений.")
            } else {
                (
                    "Нет ответа Steam Cloud",
                    "Проверьте вход в Steam и попробуйте ещё раз.",
                )
            };
            hero = hero.child(label(83., 58., w - 238., summary, 14., MED, SOFT));
            if history.is_none() {
                hero = hero.child(label(22., 92., w - 44., line, 14., REG, MUTED));
            } else if !loading {
                d = d.child(label(
                    2.,
                    248.,
                    w - 4.,
                    "Попробуйте открыть другую копию.",
                    14.,
                    REG,
                    MUTED,
                ));
            }
            return (d.child(hero), h);
        };
        let count = data.files.len();
        let quota = data.quota.and_then(|v| v.max_bytes).filter(|v| *v > 0);
        let mut details = if history.is_some() {
            format!("Файлов в копии · {count}")
        } else {
            format!("Файлов в облаке · {count}")
        };
        if let Some(n) = s.bytes {
            details.push_str(&format!("    ·    {}", size(n)));
            if let Some(limit) = quota {
                details.push_str(&format!(" из {}", size(limit)));
            }
        }
        hero = hero.child(label(83., 58., w - 238., details, 14., MED, SOFT));
        if let (Some(limit), Some(used)) = (quota, s.bytes) {
            let mut line = rect(22., 89., w - 44., 6.)
                .rounded_full()
                .bg(rgba(0xffffff14));
            if used > 0 {
                let fraction = (used as f64 / limit as f64).min(1.) as f32;
                line = line.child(
                    rect(0., 0., ((w - 44.) * fraction).max(5.), 6.)
                        .rounded_full()
                        .bg(rgb(0x9dcdfa)),
                );
            }
            hero = hero.child(line);
        } else if history.is_none() {
            hero = hero.child(label(
                22.,
                92.,
                w - 44.,
                if epic {
                    "Последняя синхронизация игры с Epic Games"
                } else {
                    "Доступный объём не указан"
                },
                14.,
                REG,
                MUTED,
            ));
        }
        d = d.child(hero);
        if count == 0 {
            return (
                d.child(
                    panel(0., 244., w, 96., 16.)
                        .child(label(
                            24.,
                            33.,
                            w - 48.,
                            if history.is_some() {
                                "В этой копии нет файлов"
                            } else {
                                "В облаке пока нет файлов"
                            },
                            17.,
                            MED,
                            WHITE,
                        ))
                        .child(label(
                            24.,
                            62.,
                            w - 48.,
                            if history.is_some() {
                                "Попробуйте открыть другую копию."
                            } else {
                                "Сохранения появятся здесь после синхронизации игры с облаком."
                            },
                            14.,
                            REG,
                            MUTED,
                        )),
                ),
                h,
            );
        }
        let archive = s.archive_size().is_some();
        let (caption, color) = match &s.result {
            _ if committing => ("Восстанавливаем сохранение…".into(), SOFT),
            _ if matches!(s.copying, Some(CopyJob::Compare(_))) => {
                ("Сравниваем с файлом на диске…".into(), SOFT)
            }
            _ if s.copying == Some(CopyJob::Archive) => (
                format!("Собираем ZIP  ·  Сохранено {} из {count}", s.archive_done),
                SOFT,
            ),
            _ if s.copying.is_some() => ("Сохраняем копию…".into(), SOFT),
            Some(Ok(name)) if s.restored => {
                (format!("Предыдущая версия рядом с файлом · {name}"), GREEN)
            }
            Some(Ok(name)) => (format!("Сохранено в выбранной папке · {name}"), GREEN),
            Some(Err(message)) => (message.to_string(), 0xffb49a),
            None if count > 1 && archive => (
                "Скачайте файлы по отдельности или в ZIP. Оригиналы останутся в облаке.".into(),
                MUTED,
            ),
            None => ("При скачивании оригиналы останутся в облаке.".into(), MUTED),
        };
        d = d.child(label(2., 248., w - 4., caption.clone(), 14., REG, color));
        d = d.child(label(
            0.,
            305.,
            (w - 365.).max(80.),
            "Файлы",
            21.,
            BOLD,
            WHITE,
        ));
        if s.copying == Some(CopyJob::Archive) {
            let width = (w - 132.).max(1.);
            let fraction = (s.archive_done as f32 / count as f32).min(1.);
            d = d.child(
                rect(132., 302., width, 6.)
                    .rounded_full()
                    .bg(rgb(0x424243))
                    .child(
                        rect(0., 0., width * fraction, 6.)
                            .rounded_full()
                            .bg(rgb(0xb7d8ff)),
                    ),
            );
        }
        if s.copying.is_none() {
            if archive {
                let compact = w < 490.;
                let size = if compact { 90. } else { 161. };
                d = d.child(btn(
                    "cloud-save-all",
                    w - 188. - size,
                    286.,
                    size,
                    38.,
                    if compact {
                        "ZIP"
                    } else {
                        "Скачать всё в ZIP"
                    },
                    "download",
                    act(Action::SaveArchive(slot, s.revision)),
                    cx,
                ));
            }
            d = d.child(btn(
                "cloud-order",
                w - 176.,
                286.,
                176.,
                38.,
                if s.by_size {
                    "По размеру"
                } else {
                    "По дате изменения"
                },
                "down",
                act(Action::Sort(slot, s.revision)),
                cx,
            ));
        }
        let compact = w < 820.;
        let action_w = if w >= 975. { 123. } else { 41. };
        let compare_w = if w >= 975. {
            128.
        } else if w >= 590. {
            103.
        } else {
            41.
        };
        let reserve = action_w + compare_w + 8. + 14.;
        let row = if compact { 85. } else { 69. };
        let y = 340.;
        let full = (y + row * count as f32 + 36.).max(h);
        let start = (((self.scroll - y) / row).max(0.) as usize).min(count);
        let visible = (h / row).ceil() as usize + 2;
        for (n, item) in data.files.iter().enumerate().skip(start).take(visible) {
            let (file, folder) = parts(&item.name);
            // Many games repeat "sav.dat" in every slot. Show the slot first.
            let (section, dir) = parts(folder);
            let (name, folder) = if !dir.is_empty() && !section.is_empty() {
                (format!("{section}   /   {file}"), dir)
            } else {
                (file.to_owned(), folder)
            };
            let mut el = panel(0., y + n as f32 * row, w, row - 4., 12.);
            // Keep the slot path visible. The page shows the result once, while
            // the icon identifies the file it applies to, even in a long list.
            let (symbol, tint) = match s.result.as_ref().filter(|_| s.result_row == Some(n)) {
                Some(Ok(_)) => ("check", GREEN),
                Some(Err(_)) => ("info", 0xffb49a),
                None if s.copying == Some(CopyJob::Archive) && n < s.archive_done => {
                    ("check", GREEN)
                }
                None => ("folder", SOFT),
            };
            let left = if compact { 50. } else { 58. };
            el = el.child(glyph(left - 37., (row - 4.) / 2., symbol, 20., tint));
            let width = w - left - reserve - if compact { 136. } else { 311. };
            let detail = if folder.is_empty() {
                "Корневая папка"
            } else {
                folder
            };
            let (detail, color) = if s.result_row == Some(n) && self.scroll > 258. {
                (caption.clone(), color)
            } else {
                (detail.to_owned(), MUTED)
            };
            el = el
                .child(label(left, 20., width, name, 15.5, MED, WHITE))
                .child(label(left, 43., width, detail, 13., REG, color))
                .child(label(
                    if compact { left } else { w - reserve - 292. },
                    if compact { 63. } else { 32. },
                    178.,
                    modified(item.modified, false),
                    13.5,
                    REG,
                    SOFT,
                ))
                .child(
                    label(
                        w - reserve - 126.,
                        if compact { 40. } else { 32. },
                        106.,
                        item.bytes.map(size).unwrap_or_else(|| "Нет данных".into()),
                        14.5,
                        MED,
                        WHITE,
                    )
                    .text_align(TextAlign::Right),
                );
            let x = w - action_w - 14.;
            let cy = (row - 4.) * 0.5;
            if s.can_restore(item) {
                el = el.child(restore::compare_button(
                    [w - reserve, cy, compare_w],
                    slot,
                    s.revision,
                    n,
                    s.copying,
                    busy,
                    cx,
                ));
            }
            if !s.can_export(item) {
                el = el.child(
                    label(
                        x,
                        cy,
                        action_w,
                        if action_w > 100. {
                            "Недоступно"
                        } else {
                            "-"
                        },
                        14.,
                        REG,
                        MUTED,
                    )
                    .text_align(TextAlign::Center),
                );
            } else if let Some(active) = s.copying {
                if active == CopyJob::File(n) || (active == CopyJob::Archive && n == s.archive_done)
                {
                    el = el.child(glyph(x + action_w * 0.5 - 9., cy, "clock", 18., WHITE));
                }
            } else {
                el = el.child(btn(
                    format!("cloud-copy-{n}"),
                    x,
                    cy - 19.,
                    action_w,
                    38.,
                    if action_w > 100. {
                        "Скачать"
                    } else {
                        ""
                    },
                    "download",
                    act(Action::Save {
                        slot,
                        revision: s.revision,
                        row: n,
                    }),
                    cx,
                ));
            }
            d = d.child(el);
        }
        (d, full)
    }
}
