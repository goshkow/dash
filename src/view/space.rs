use super::*;

const COLORS: [u32; 6] = [0xffc785, 0x80caff, 0xb6df98, 0xe9e9e9, 0x939393, 0x494949];

fn ring(size: f32, parts: [u64; 6]) -> Div {
    let total = parts.iter().sum::<u64>() as f32;
    rect(0., 0., size, size).child(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let radius = size * 0.45;
                let mut start = -std::f32::consts::FRAC_PI_2;
                for (gb, color) in parts.into_iter().zip(COLORS) {
                    if gb == 0 {
                        continue;
                    }
                    let arc = std::f32::consts::TAU * gb as f32 / total;
                    let gap = 0.012_f32.min(arc * 0.12);
                    let steps = (arc * 42.).ceil() as usize;
                    let mut path = PathBuilder::stroke(px(size * 0.085));
                    for n in 0..=steps {
                        let t = start + gap + (arc - 2. * gap) * n as f32 / steps as f32;
                        let p = point(
                            bounds.origin.x + px(size / 2. + radius * t.cos()),
                            bounds.origin.y + px(size / 2. + radius * t.sin()),
                        );
                        if n == 0 {
                            path.move_to(p)
                        } else {
                            path.line_to(p)
                        }
                    }
                    if let Ok(p) = path.build() {
                        window.paint_path(p, rgb(color));
                    }
                    start += arc;
                }
            },
        )
        .size_full(),
    )
}

fn location(g: &Game, disk: char) -> (Store, String) {
    let mut matches = g
        .sources
        .iter()
        .filter(|s| s.bytes > 0 && (disk == '*' || library::drive(&s.dir) == disk));
    let Some(first) = matches.next() else {
        return (
            g.store,
            format!("{}   ·   Диск {}:", g.store.label(), g.drive),
        );
    };
    let store = first.target.store();
    let mut text = format!(
        "{}   ·   Диск {}:",
        store.label(),
        library::drive(&first.dir)
    );
    for other in matches {
        text.push_str(&format!(
            "   ·   {} {}:",
            other.target.store().label(),
            library::drive(&other.dir)
        ));
    }
    (store, text)
}

fn percent(gb: u64, capacity: u64) -> String {
    if gb == 0 || capacity == 0 {
        return "-".into();
    }
    if gb.saturating_mul(1000) < capacity {
        return "<0,1%".into();
    }
    format!("{:.1}%", gb as f32 * 100. / capacity as f32).replace('.', ",")
}

pub(super) fn amount(bytes: u64) -> String {
    if bytes == 0 {
        return "-".into();
    }
    if bytes < library::GB {
        return format!("{} МБ", bytes.div_ceil(1_000_000));
    }
    format!("{:.1} ГБ", bytes as f64 / library::GB as f64).replace('.', ",")
}
impl Launcher {
    pub(crate) fn disk_info(&self, disk: char) -> [u32; 3] {
        if !self.demo {
            let (size, free) = self
                .rt
                .drives
                .iter()
                .filter(|(k, _)| disk == '*' || disk == **k)
                .fold((0u64, 0u64), |(t, f), (_, d)| (t + d.0, f + d.1));
            let size = (size / library::GB).max(1) as u32;
            let free = (free / library::GB) as u32;
            return [size, size.saturating_sub(free + self.usage(disk)), free];
        }
        let (size, other): (u32, u32) = match disk {
            'C' => (512, 115),
            'D' => (1024, 104),
            _ => (1536, 219),
        };
        let used = self.usage(disk);
        [size, other, size.saturating_sub(used + other)]
    }
    pub(super) fn storage(&self, mut d: Div, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let disk = self.disk;
        if !self.demo && self.rt.drives.is_empty() {
            return (
                d.child(label(
                    0.,
                    126.,
                    w,
                    "Не найдено установленных игр. Обновите библиотеку клавишей F5.",
                    17.,
                    REG,
                    SOFT,
                )),
                h,
            );
        }
        let physical = |g: &Game| {
            if self.demo {
                if disk == '*' || g.drive == disk {
                    g.gb as u64 * library::GB
                } else {
                    0
                }
            } else {
                library::bytes(g, disk)
            }
        };
        let used = self
            .games
            .iter()
            .filter(|g| self.visible(g) && g.available(None, true))
            .map(physical)
            .sum::<u64>();
        let [total, other, free] = if self.demo {
            self.disk_info(disk).map(|v| v as u64 * library::GB)
        } else {
            let (total, free) = self
                .rt
                .drives
                .iter()
                .filter(|(k, _)| disk == '*' || disk == **k)
                .fold((0u64, 0u64), |(t, f), (_, d)| (t + d.0, f + d.1));
            [total.max(1), total.saturating_sub(free + used), free]
        };
        let mut list: Vec<_> = self
            .games
            .iter()
            .enumerate()
            .filter(|(_, g)| self.visible(g) && g.available(None, true) && physical(g) > 0)
            .map(|(i, _)| i)
            .collect();
        list.sort_by_key(|&i| std::cmp::Reverse(physical(&self.games[i])));
        let top = list.iter().copied().take(3).collect::<Vec<_>>();
        let mut parts = [0, 0, 0, used, other, free];
        for (rank, &i) in top.iter().enumerate() {
            parts[rank] = physical(&self.games[i]);
            parts[3] = parts[3].saturating_sub(parts[rank]);
        }
        if !self.studio.space_sort {
            list.sort_by_cached_key(|&i| self.games[i].title.to_lowercase());
        }
        let selected = self.studio.disk_item.filter(|i| list.contains(i));
        let gb = selected.map_or(used, |i| physical(&self.games[i]));
        let drives: Vec<_> = if self.demo {
            vec!['*', 'C', 'D']
        } else {
            std::iter::once('*')
                .chain(self.rt.drives.keys().copied())
                .collect()
        };
        let grid = drive_grid(w, drives.len());
        let offset = grid.2;
        let wide = w >= 1000.;
        let cw = if wide {
            (w * 0.30).clamp(335., 432.)
        } else {
            w
        };
        let split = if wide { cw + 32. } else { 0. };
        let width = w - split;
        let cy = if wide {
            (self.scroll + 45.).max(112. + offset)
        } else {
            112. + offset
        };
        let r = if wide { 226. } else { 200. };
        let rx = if wide { (cw - r) / 2. } else { 35. };
        let ry = if wide { 87. } else { 30. };
        let lx = if wide { 26. } else { 273. };
        let ly = if wide { 340. } else { 94. };
        let cap_h = if wide { 578. } else { 287. };
        let mut plot = panel(0., cy, cw, cap_h, 19.)
            .child(label(
                lx,
                32.,
                cw - lx - 22.,
                format!("{} занято играми", amount(used)),
                21.,
                BOLD,
                WHITE,
            ))
            .child(label(
                lx,
                59.,
                cw - lx - 22.,
                format!(
                    "Всего {}  ·  {}",
                    amount(total),
                    if disk == '*' {
                        "Все диски".into()
                    } else {
                        format!("Диск {disk}:")
                    }
                ),
                15.,
                REG,
                MUTED,
            ))
            .child(
                rect(rx, ry, r, r)
                    .child(ring(r, parts))
                    .child(
                        label(0., r / 2. - 13., r, percent(gb, total), 36., BOLD, WHITE)
                            .text_align(TextAlign::Center),
                    )
                    .child(
                        label(0., r / 2. + 23., r, amount(gb), 15., MED, SOFT)
                            .text_align(TextAlign::Center),
                    ),
            );
        let mut y = ly;
        for j in 0..6 {
            let text = match j {
                0..=2 => {
                    if let Some(&i) = top.get(j) {
                        self.games[i].title.clone()
                    } else {
                        continue;
                    }
                }
                3 if parts[3] == 0 => continue,
                3 => "Остальные игры".into(),
                4 => "Другие файлы".into(),
                _ => "Свободно".into(),
            };
            let color = if j < 3 { COLORS[j] } else { BRIGHT };
            plot = plot
                .child(rect(lx, y - 5., 11., 11.).bg(rgb(COLORS[j])).rounded_full())
                .child(label(lx + 23., y, cw - lx - 127., text, 15., MED, color))
                .child(
                    label(cw - 105., y, 79., amount(parts[j]), 15., MED, color)
                        .text_align(TextAlign::Right),
                );
            y += if wide { 39. } else { 33. };
        }
        d = d.child(plot);
        for (i, &drive) in drives.iter().enumerate() {
            let name = if drive == '*' {
                "Все диски".into()
            } else {
                format!("Диск {drive}:")
            };
            d = d.child(chip(
                format!("disk{i}"),
                grid.0 + (i % grid.1) as f32 * 119.,
                41. + (i / grid.1) as f32 * 48.,
                110.,
                &name,
                disk == drive,
                A::Disk(drive),
                cx,
            ));
        }
        let mut y = offset + if wide { 132. } else { 446. };
        d = d
            .child(label(
                split,
                y,
                width - 216.,
                format!("Установлено  ·  {}", list.len()),
                22.,
                BOLD,
                WHITE,
            ))
            .child(btn(
                "disk-sort",
                w - 185.,
                y - 19.,
                185.,
                38.,
                if self.studio.space_sort {
                    "По размеру"
                } else {
                    "По алфавиту"
                },
                "sort",
                A::Ui(Cmd::Reorder),
                cx,
            ));
        y += 40.;
        let largest = total;
        for i in list {
            let g = &self.games[i];
            let hot = selected == Some(i);
            let col = top
                .iter()
                .position(|&id| id == i)
                .map_or(if hot { WHITE } else { SOFT }, |j| COLORS[j]);
            if y + 97. >= self.scroll && y < h + self.scroll + 38. {
                let (store, description) = location(g, disk);
                let bw = (width * 0.22).clamp(162., 258.);
                let x = width - bw - 136.;
                let entry = rect(split, y, width, 86.)
                    .rounded(px(13.))
                    .bg(rgb(if hot { 0x322c25 } else { PANEL }))
                    .border_1()
                    .border_color(rgb(if hot { 0x72583d } else { 0x292929 }))
                    .child(rect(11., 8., 46., 69.).child(library_poster(g, 46., 69., 6.)))
                    .child(label(76., 29., x - 92., g.title.clone(), 16., MED, WHITE))
                    .child(glyph(76., 56., store.icon(), 16., MUTED))
                    .child(label(100., 56., x - 112., description, 14., REG, MUTED))
                    .child(label(x, 29., 90., amount(physical(g)), 16., MED, col))
                    .child(
                        label(
                            x + bw - 60.,
                            29.,
                            60.,
                            percent(physical(g), total),
                            14.,
                            MED,
                            MUTED,
                        )
                        .text_align(TextAlign::Right),
                    )
                    .child(rect(x, 53., bw, 6.).rounded_full().bg(rgb(0x454545)))
                    .child(
                        rect(
                            x,
                            53.,
                            (bw * physical(g) as f32 / largest as f32).max(1.),
                            6.,
                        )
                        .rounded_full()
                        .bg(rgb(col)),
                    );
                d = d
                    .child(
                        click(format!("disk-game{i}"), entry, A::Ui(Cmd::FocusDisk(i)), cx)
                            .hover(|s| s.border_color(rgb(0x666666))),
                    )
                    .child(btn(
                        format!("move{i}"),
                        w - 104.,
                        23. + y,
                        40.,
                        40.,
                        "",
                        "info",
                        A::Go(P::Game(i)),
                        cx,
                    ))
                    .child(btn(
                        format!("manage{i}"),
                        w - 55.,
                        23. + y,
                        40.,
                        40.,
                        "",
                        "more",
                        A::Show(D::Manage(i)),
                        cx,
                    ));
            }
            y += 96.;
        }
        (d, (y + 35.).max(cap_h + 144. + offset))
    }
}
// Keep the full Back button and heading clear even on a multi-drive PC.
fn drive_grid(width: f32, count: usize) -> (f32, usize, f32) {
    let columns = (((width - 264.) / 119.).floor().max(1.) as usize).min(count.max(1));
    let offset = (count.div_ceil(columns).saturating_sub(1)) as f32 * 48.;
    (width + 9. - columns as f32 * 119., columns, offset)
}

#[cfg(test)]
mod tests {
    #[test]
    fn drives_wrap_beside_storage_title() {
        for width in [492., 620., 702., 924., 1100., 1840.] {
            for n in 1..=27 {
                let (x, columns, extra) = super::drive_grid(width, n);
                assert!(x >= 264. && x + 119. * columns as f32 - 9. <= width);
                assert_eq!(extra, ((n - 1) / columns) as f32 * 48.);
            }
        }
    }

    #[test]
    fn disk_uses_installed_source_even_if_another_is_selected() {
        use crate::{
            fixtures,
            model::{Launch, Store, Target},
        };
        let mut game = fixtures::library().remove(0);
        game.sources = vec![
            Launch {
                target: Target::Steam(game.steam),
                dir: Default::default(),
                bytes: 0,
            },
            Launch {
                target: Target::Epic("test".into()),
                dir: r"D:\Epic".into(),
                bytes: 4096,
            },
        ];
        game.drive = '-';
        assert!(game.available(None, true));
        assert_eq!(
            super::location(&game, 'D'),
            (Store::Epic, "Epic Games   ·   Диск D:".into())
        );
        assert_eq!(super::location(&game, '*').0, Store::Epic);
    }
    #[test]
    fn share_of_whole_drive() {
        assert_eq!(super::percent(34, 1024), "3,3%");
        assert_eq!(super::percent(34, 1536), "2,2%");
    }
}
