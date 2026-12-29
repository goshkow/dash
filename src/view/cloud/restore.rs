use super::*;
use crate::cloud::Comparison;
use dash_cm::cloud::File;

struct Hint(&'static str, String);

impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(14.))
            .py(px(10.))
            .max_w(px(448.))
            .rounded(px(10.))
            .shadow_md()
            .bg(rgb(HOVER))
            .text_size(px(13.5))
            .line_height(px(19.))
            .text_color(rgb(SOFT))
            .child(font(self.0, 14., MED, WHITE))
            .child(self.1.clone())
    }
}

pub(super) fn compare_button(
    [x, cy, w]: [f32; 3],
    slot: u64,
    revision: u64,
    row: usize,
    job: Option<CopyJob>,
    busy: bool,
    cx: &mut Cx,
) -> Button {
    let active = job == Some(CopyJob::Compare(row));
    let id = format!("cloud-compare-{row}");
    let button = rect(x, cy - 19., w, 38.)
        .rounded(px(10.))
        .bg(rgb(0x313131))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .when(active || w < 60. || w > 110., |b| {
            b.child(icon(if active { "clock" } else { "disk" }, 18., WHITE))
        })
        .when(!active && w > 60., |b| {
            b.child(font("Сравнить", 14., MED, WHITE))
        });
    let (button, hint) = if job.is_some() || busy {
        let hint = if busy {
            Launcher::CLOUD_BUSY
        } else {
            "Дождитесь завершения текущей операции."
        };
        (button.id(id).opacity(if active { 1. } else { 0.48 }), hint)
    } else {
        let action = act(Action::Compare {
            slot,
            revision,
            row,
        });
        (
            click(id, button, action, cx).hover(|s| s.bg(rgb(0x414141))),
            "Выберите на диске сохранение с тем же именем. Перед заменой вы увидите обе версии.",
        )
    };
    button.tooltip(move |_, cx| {
        cx.new(|_| Hint("Сравнить с файлом на диске", hint.into()))
            .into()
    })
}

fn version(
    [x, y, w, h]: [f32; 4],
    cloud: bool,
    path: &str,
    bytes: Option<u64>,
    time: Option<u64>,
) -> Button {
    let (symbol, title, tint) = if cloud {
        ("cloud", "В облаке", 0xb7d8ff)
    } else {
        ("disk", "На диске", SOFT)
    };
    let (file, folder) = parts(path);
    let folder = if folder.is_empty() {
        "Корневая папка"
    } else {
        folder
    };
    let compact = h < 120.;
    let path = path.to_owned();
    rect(x, y, w, h)
        .rounded(px(14.))
        .bg(rgba(0xffffff0b))
        .child(glyph(16., 24., symbol, 20., tint))
        .child(label(44., 24., w - 158., title, 15., MED, tint))
        .child(
            label(
                w - 112.,
                24.,
                96.,
                bytes.map(size).unwrap_or_else(|| "Нет данных".into()),
                14.,
                MED,
                WHITE,
            )
            .text_align(TextAlign::Right),
        )
        .child(label(
            16.,
            54.,
            w - if compact { 190. } else { 32. },
            file.to_owned(),
            17.,
            MED,
            WHITE,
        ))
        .child(
            rect(16., 70., w - 32., 36.)
                .text_size(px(13.5))
                .line_height(px(18.))
                .line_clamp(2)
                .text_color(rgb(SOFT))
                .child(folder.to_owned()),
        )
        .child(if compact {
            label(w - 177., 54., 161., modified(time, true), 14., REG, SOFT)
                .text_align(TextAlign::Right)
        } else {
            label(16., 126., w - 32., modified(time, true), 14., REG, SOFT)
        })
        .id(if cloud {
            "cloud-version"
        } else {
            "local-version"
        })
        .tooltip(move |_, cx| cx.new(|_| Hint(title, path.clone())).into())
}

fn verdict(local: &Comparison, remote: &File) -> (&'static str, &'static str, u32) {
    if local.identical {
        return ("check", "Содержимое файлов совпадает", GREEN);
    }
    match local.local_modified.zip(remote.modified) {
        Some((a, b)) if a > b => ("info", "Файл на диске новее облачной копии", 0xffbd91),
        Some((a, b)) if a < b => ("clock", "Облачная копия новее файла на диске", 0xb7d8ff),
        Some(_) => ("info", "Время изменения совпадает, но файлы разные", SOFT),
        None => (
            "info",
            "Файлы отличаются. Какая версия новее, неизвестно",
            SOFT,
        ),
    }
}

pub(super) fn review(
    app: &Launcher,
    i: usize,
    w: f32,
    slot: u64,
    local: &Comparison,
    remote: &File,
    busy: bool,
    cx: &mut Cx,
) -> (Div, f32) {
    let s = &app.rt.cloud;
    let stacked = w < 600.;
    let (card_w, card_h) = if stacked {
        (w - 44., 112.)
    } else {
        ((w - 84.) / 2., 148.)
    };
    let (x, y) = if stacked {
        (22., 80. + card_h + 8.)
    } else {
        (w - 22. - card_w, 80.)
    };
    let summary = y + card_h + 30.;
    let buttons = summary + 72.;
    let height = buttons + 62.;
    let (symbol, headline, tint) = verdict(local, remote);
    let mut pane = panel(0., 106., w, height, 18.)
        .child(label(
            22.,
            29.,
            w - 44.,
            "Сравнение сохранений",
            21.,
            BOLD,
            WHITE,
        ))
        .child(label(
            22.,
            56.,
            w - 44.,
            app.games[i].title.clone(),
            15.,
            MED,
            SOFT,
        ))
        .child(version(
            [22., 80., card_w, card_h],
            true,
            &remote.name,
            remote.bytes,
            remote.modified,
        ))
        .when(!stacked, |p| {
            p.child(glyph(w / 2. - 10., 80. + card_h / 2., "arrow", 20., MUTED))
        })
        .child(version(
            [x, y, card_w, card_h],
            false,
            &local.local_path,
            Some(local.local_bytes),
            local.local_modified,
        ))
        .child(glyph(22., summary, symbol, 20., tint))
        .child(label(50., summary, w - 72., headline, 16., MED, tint));
    let committing = matches!(s.copying, Some(CopyJob::Restore(_)));
    let can_apply = !local.identical && !busy && s.copying == Some(CopyJob::Compare(local.row));
    let (line, detail) = if local.identical {
        ("Заменять файл на диске не нужно.", "")
    } else if busy && !committing {
        (
            Launcher::CLOUD_BUSY,
            "Затем вы сможете заменить файл на диске.",
        )
    } else {
        (
            "DASH заменит только выбранный файл на диске.",
            "Предыдущая версия останется рядом. Облако не изменится.",
        )
    };
    pane = pane
        .child(label(22., summary + 27., w - 44., line, 14.5, REG, SOFT))
        .child(label(22., summary + 48., w - 44., detail, 14.5, REG, SOFT));
    let revision = s.revision;
    if committing {
        pane = pane
            .child(glyph(22., buttons + 20., "clock", 18., SOFT))
            .child(label(
                49.,
                buttons + 20.,
                w - 71.,
                "Восстанавливаем сохранение…",
                15.,
                MED,
                WHITE,
            ));
    } else {
        let cancel_x = w - 136. - if can_apply { 224. } else { 0. };
        pane = pane.child(btn(
            "cloud-cancel",
            cancel_x,
            buttons,
            114.,
            40.,
            if can_apply {
                "Отмена"
            } else {
                "К файлам"
            },
            "",
            act(Action::Cancel(slot, revision)),
            cx,
        ));
        if can_apply {
            let apply = rect(w - 236., buttons, 214., 40.)
                .rounded(px(11.))
                .bg(rgb(WHITE))
                .flex()
                .items_center()
                .justify_center()
                .child(font("Заменить файл на диске", 14., MED, BG));
            let action = act(Action::Restore {
                slot,
                revision,
                row: local.row,
            });
            pane = pane
                .child(click("cloud-restore", apply, action, cx).hover(|b| b.bg(rgb(0xdcdcdc))));
        }
    }
    (pane, 106. + height + 18.)
}
