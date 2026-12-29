use super::*;
use crate::install::recent::Row;
use crate::library::downloads::Transfer;
use crate::view::hub::Section;

// Keep the first three controller choices stable. Display order in the grid
// comes from the same Section ordering as the desktop queue.
pub(super) const FILTERS: [&str; 6] = [
    "Все загрузки",
    "В процессе",
    "Обновления",
    "В очереди",
    "По расписанию",
    "На паузе",
];

fn filter_index(section: Section) -> usize {
    match section {
        Section::Active => 1,
        Section::Updates => 2,
        Section::Next => 3,
        Section::Scheduled => 4,
        Section::Paused => 5,
    }
}

impl Launcher {
    pub(crate) fn couch_download_sections(&self) -> impl Iterator<Item = (usize, Section)> + '_ {
        let now = library::now();
        self.rt
            .transfers
            .iter()
            .enumerate()
            .filter(|(_, t)| self.show_download(t))
            .map(move |(i, t)| (i, self.download_section(t, now)))
    }

    pub(crate) fn couch_download_counts(&self) -> [usize; FILTERS.len()] {
        let mut counts = [0; FILTERS.len()];
        for (_, section) in self.couch_download_sections() {
            counts[0] += 1;
            counts[filter_index(section)] += 1;
        }
        counts
    }

    pub(super) fn couch_downloads(&self, filter: usize) -> Vec<Entry> {
        let mut rows: Vec<_> = self
            .couch_download_sections()
            .filter(|&(_, section)| filter == 0 || filter_index(section) == filter)
            .collect();
        if filter == 0 {
            rows.sort_by_key(|&(_, section)| section);
        }
        rows.into_iter()
            .map(|(i, _)| Entry::Download(i, self.rt.transfers[i].target.clone()))
            .collect()
    }

    // Both pointer and controller events may arrive after an update has
    // moved the row out of the selected section or hidden its game.
    pub(crate) fn couch_download_row(
        &self,
        i: usize,
        target: &Target,
    ) -> Option<(&Transfer, Section)> {
        let t = self.rt.transfers.get(i)?;
        if t.target != *target || !self.show_download(t) {
            return None;
        }
        let section = self.download_section(t, library::now());
        let filter = self.rt.couch.filter();
        (filter == 0 || filter == filter_index(section)).then_some((t, section))
    }

    pub(super) fn couch_finished_rows(&self) -> Vec<Row<'_>> {
        let mut rows = self.finished_downloads(library::now());
        rows.retain(|row| self.public_game(&self.games[row.index]));
        rows
    }

    fn finished_note(&self, row: &Row<'_>) -> String {
        let source = &self.games[row.index].sources[row.slot];
        let mut note = format!("DASH · {}", source.target.store().label());
        if let Some(at) = row.record.finished_at() {
            note.push_str(&format!(" · {at}"));
        }
        if let Some(size) = row.record.size_label() {
            note.push_str(&format!(" · {size}"));
        }
        note
    }

    pub(super) fn couch_download_history(&mut self, focus: Option<u64>) {
        let rows = self.couch_finished_rows();
        if rows.is_empty() {
            self.couch_filters();
            return;
        }
        let selected = rows
            .iter()
            .position(|row| Some(row.stamp) == focus)
            .unwrap_or(0);
        let mut menu = Sheet::new("Завершено", self.finished_note(&rows[selected]));
        menu.binding = Some(settings::Binding::new(self));
        menu.selected = selected;
        for row in rows {
            let game = &self.games[row.index];
            menu.push(
                game.sources[row.slot].target.store().icon(),
                format!("{} · {}", game.title, row.record.status()),
                Order::FinishedGame(row.stamp),
            );
        }
        self.rt.couch.sheet = Some(menu);
    }

    // Replacing a changed sheet invalidates the old paint ticket, including
    // clicks and A presses queued just before a game became private.
    pub(super) fn sync_couch_download_history(&mut self) {
        if self.rt.couch.tab != Tab::Downloads || self.popup != D::None {
            return;
        }
        let Some(sheet) = self.rt.couch.sheet.as_ref() else {
            return;
        };
        match sheet.choices.first().map(|item| item.2) {
            Some(Order::Filter(_)) => {
                let count = match sheet.choices.last().map(|item| item.2) {
                    Some(Order::DownloadHistory(n)) => n,
                    _ => 0,
                };
                if count != self.couch_finished_rows().len() {
                    let selected = sheet.selected;
                    self.couch_filters();
                    if let Some(menu) = self.rt.couch.sheet.as_mut() {
                        menu.selected = selected.min(menu.choices.len().saturating_sub(1));
                    }
                }
            }
            Some(Order::FinishedGame(_)) => {
                let rows = self.couch_finished_rows();
                let stamps = sheet.choices.iter().filter_map(|item| match item.2 {
                    Order::FinishedGame(stamp) => Some(stamp),
                    _ => None,
                });
                if stamps.ne(rows.iter().map(|row| row.stamp)) {
                    let focus = match sheet.choices[sheet.selected].2 {
                        Order::FinishedGame(stamp) => Some(stamp),
                        _ => None,
                    };
                    self.couch_download_history(focus);
                } else {
                    let note = self.finished_note(&rows[sheet.selected]);
                    if let Some(menu) = self.rt.couch.sheet.as_mut() {
                        menu.note = note;
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn back_couch_download_history(&mut self) -> bool {
        if !matches!(
            self.rt.couch.sheet.as_ref().and_then(|s| s.choices.first()),
            Some((_, _, Order::FinishedGame(_)))
        ) {
            return false;
        }
        self.couch_filters();
        if let Some(menu) = self.rt.couch.sheet.as_mut() {
            menu.selected = menu.choices.len().saturating_sub(1);
        }
        true
    }

    pub(super) fn open_finished_game(&mut self, stamp: u64, cx: &mut Cx) {
        let Some(index) = self
            .couch_finished_rows()
            .iter()
            .find(|row| row.stamp == stamp)
            .map(|row| row.index)
        else {
            self.couch_download_history(None);
            return;
        };
        // The personal page and its Play command need the actual library
        // selection. Keep the current filters whenever they include the game.
        self.couch_tab(Tab::Library, cx);
        let position = |state: &State| {
            state
                .rows
                .iter()
                .position(|entry| matches!(entry, Entry::Game(i, _) if *i == index))
        };
        if position(&self.rt.couch).is_none() {
            self.rt.couch.filters[Tab::Library as usize] = 0;
            self.rt.couch.folders.opened = None;
            self.rt.couch.revision = None;
            self.clear_couch_search();
        }
        self.rt.couch.folders.cursor = None;
        if let Some(at) = position(&self.rt.couch) {
            self.rt.couch.select(at, false);
            self.open_home_game(index, cx);
        }
    }

    #[cfg(feature = "previews")]
    pub(super) fn preview_couch_downloads(&mut self, cx: &mut Cx) {
        if std::env::var("DASH_PREVIEW_QUEUE_HISTORY").as_deref() == Ok("1") {
            self.preview_completed_downloads();
            self.toggle_couch(cx);
            self.couch_tab(Tab::Downloads, cx);
            self.couch_download_history(None);
            return;
        }
        self.preview_downloads(false);
        let i = self.index("aw2");
        let g = &mut self.games[i];
        let target = Target::Epic("test:aw2".into());
        g.owned = true;
        g.sources.push(Launch {
            target: target.clone(),
            dir: Default::default(),
            bytes: 0,
        });
        let mut update = Transfer::pending(target, g.title.clone(), Some('C'));
        update.phase = Phase::Update;
        update.requested = None;
        update.total = 3_260_000_000;
        self.rt.transfers.push(update);
        let g = &self.games[self.index("deadlock")];
        let mut scheduled = Transfer::pending(Target::Steam(g.steam), g.title.clone(), Some('C'));
        scheduled.phase = Phase::Update;
        scheduled.requested = None;
        scheduled.scheduled_at = Some(library::now() + 4080);
        self.rt.transfers.push(scheduled);
        self.toggle_couch(cx);
        self.couch_tab(Tab::Downloads, cx);
        if std::env::var("DASH_PREVIEW_QUEUE_FILTER").as_deref() == Ok("1") {
            self.couch_filters();
        }
    }
}
