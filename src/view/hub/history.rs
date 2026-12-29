use super::*;
use crate::install::recent::{collection_key, Action, Row};

impl Launcher {
    pub(super) fn download_history_view(
        &self,
        w: f32,
        items: &[Row<'_>],
        cx: &mut Cx,
    ) -> (Div, f32) {
        let command = |a| A::Ui(Cmd::DownloadHistory(a));
        let compact = w < 890.;
        let pic = if compact { 106. } else { 155. };
        let edge = if compact { 123. } else { 192. };
        let x = pic + 27.;
        let split = w - edge;
        let width = (split - x - 12.).max(1.);
        let height = 56. + items.len() as f32 * 110.;
        let mut d = rect(0., 0., w, height)
            .child(label(
                0.,
                18.,
                w - 205.,
                format!("Завершено  ·  {}", items.len()),
                22.,
                BOLD,
                WHITE,
            ))
            .child(btn(
                "clear-finished",
                w - 184.,
                0.,
                184.,
                36.,
                "Очистить историю",
                "x",
                command(Action::Clear(collection_key(items))),
                cx,
            ));
        for (n, item) in items.iter().enumerate() {
            let g = &self.games[item.index];
            let src = &g.sources[item.slot];
            let record = item.record;
            let y = 53. + n as f32 * 110.;
            let stamp = record
                .finished_at()
                .map(|t| format!("  ·  {t}"))
                .unwrap_or_default();
            let size = record
                .size_label()
                .map(|s| format!("  ·  {s}"))
                .unwrap_or_default();
            let drive = library::drive(&src.dir);
            let store = src.target.store();
            let mut source = store.label().to_string();
            if drive.is_ascii_alphabetic() {
                source.push_str(&format!("  ·  Диск {drive}"));
            }
            let open = command(Action::Open(item.stamp));
            let hit = rect(0., 0., split, 98.)
                .child(
                    rect(10., 10., pic, 78.)
                        .rounded(px(9.))
                        .overflow_hidden()
                        .child(picture(g.library_art(Small), Small, pic, 78., 9.)),
                )
                .child(label(x, 24., width, g.title.clone(), 18., BOLD, WHITE))
                .child(glyph(x, 51., store.icon(), 16., SOFT))
                .child(label(
                    x + 23.,
                    51.,
                    width - 23.,
                    format!("{source}{size}"),
                    14.,
                    MED,
                    SOFT,
                ))
                .child(glyph(x, 75., "check", 16., GREEN))
                .child(label(
                    x + 23.,
                    75.,
                    width - 23.,
                    format!("{}{stamp}", record.status()),
                    14.,
                    MED,
                    GREEN,
                ));
            let row = panel(0., y, w, 98., 14.)
                .child(click(format!("finished-{n}"), hit, open, cx))
                .child(btn(
                    format!("finished-folder-{n}"),
                    split,
                    29.,
                    edge - 70.,
                    40.,
                    if compact { "" } else { "Папка" },
                    "folder",
                    command(Action::Folder(item.stamp)),
                    cx,
                ))
                .child(btn(
                    format!("finished-game-{n}"),
                    w - 58.,
                    29.,
                    42.,
                    40.,
                    "",
                    "right",
                    open,
                    cx,
                ));
            d = d.child(row);
        }
        (d, height)
    }
}
