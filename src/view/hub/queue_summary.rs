use super::*;

// Native jobs measure logical files, including reused data. A client's
// download and staging counters measure separate operations on the same game.
#[derive(Default)]
pub(super) struct Summary {
    count: usize,
    unknown: usize,
    network: u64,
    files: u64,
}

fn remaining(done: u64, total: u64) -> Option<u64> {
    if total == 0 {
        return None;
    }
    total.checked_sub(done)
}

impl Summary {
    pub(super) fn add(&mut self, t: &Transfer, section: Section, native: bool) {
        // Available updates have not been added to the queue.
        if section == Section::Updates {
            return;
        }
        self.count += 1;
        let progress = remaining(t.done, t.total);
        let staged = t.staged.and_then(|(done, total)| remaining(done, total));
        let (network, files) = match t.phase {
            _ if t.applying_changes() => return,
            Phase::Waiting => (None, None),
            _ if t.native_update => (
                t.payload.and_then(|(done, total)| total.checked_sub(done)),
                None,
            ),
            _ if native => (
                t.payload.and_then(|(done, total)| total.checked_sub(done)),
                progress,
            ),
            Phase::Staging => (None, staged),
            Phase::Verifying => (None, None),
            // An update can still contain the previous build's counters.
            Phase::Update if t.done != 0 => (None, None),
            _ => (
                progress.filter(|_| t.download_counter),
                staged.filter(|_| !t.is_patch() && t.phase == Phase::Downloading),
            ),
        };
        // A known installation size cannot fill a missing network estimate.
        let incomplete = network.is_none() && (files.is_none() || t.phase != Phase::Staging);
        match (
            self.network.checked_add(network.unwrap_or_default()),
            self.files.checked_add(files.unwrap_or_default()),
        ) {
            (Some(network), Some(files)) => {
                self.network = network;
                self.files = files;
                self.unknown += usize::from(incomplete);
            }
            _ => self.unknown += 1,
        }
    }

    pub(super) fn line(&self, w: f32) -> Option<Div> {
        if self.count < 2 {
            return None;
        }
        let compact = w < 800.;
        let size = if compact { 13. } else { 14. };
        let metric = |name: &'static str, value: String, color| {
            row()
                .items_center()
                .gap(px(6.))
                .child(font(name, size, MED, SOFT))
                .child(font(value, size, BOLD, color))
        };
        let mut line = rect(58., 73., w - 58., 21.)
            .flex()
            .items_center()
            .overflow_hidden()
            .gap(px(if compact { 10. } else { 15. }))
            .child(metric("Задач", self.count.to_string(), WHITE));
        let volume = |n| (n > 0).then(|| bytes(n));
        for (name, value, color) in [
            ("Скачать ещё", volume(self.network), activity::NET),
            ("Обработать ещё", volume(self.files), activity::FILES),
            (
                "Без оценки",
                (self.unknown > 0).then(|| self.unknown.to_string()),
                WHITE,
            ),
        ] {
            if let Some(text) = value {
                line = line
                    .child(div().w(px(1.)).h(px(13.)).bg(rgb(EDGE)))
                    .child(metric(name, text, color));
            }
        }
        Some(line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    fn task(phase: Phase, done: u64, total: u64) -> Transfer {
        let mut t = Transfer::pending(Target::Steam(1), "Game".into(), Some('D'));
        t.phase = phase;
        t.done = done;
        t.total = total;
        t
    }

    #[test]
    fn native_steam_plan_counts_payload_and_files_in_distinct_totals() {
        let mut summary = Summary::default();
        let mut patch = task(Phase::Downloading, 55_000_000_000, 56_000_000_000);
        patch.payload = Some((40_000_000, 140_000_000));
        summary.add(&patch, Section::Active, true);
        assert_eq!(
            (summary.network, summary.files),
            (100_000_000, 1_000_000_000)
        );
        patch.native_update = true;
        let mut summary = Summary::default();
        summary.add(&patch, Section::Active, true);
        assert_eq!((summary.network, summary.files), (100_000_000, 0));
        patch.phase = Phase::Verifying;
        patch.payload = None;
        summary.add(&patch, Section::Active, true);
        assert_eq!((summary.files, summary.unknown), (0, 1));
    }

    #[test]
    fn mixed_queue_keeps_file_work_and_network_traffic_separate() {
        let mut summary = Summary::default();
        let mut external = task(Phase::Downloading, 30, 100);
        external.staged = Some((10, 200));
        summary.add(&external, Section::Active, false);
        summary.add(&task(Phase::Paused, 10, 30), Section::Paused, true);
        summary.add(&task(Phase::Queued, 0, 0), Section::Next, true);
        summary.add(&task(Phase::Update, 0, 50), Section::Scheduled, false);
        summary.add(&task(Phase::Update, 0, 70), Section::Updates, false);
        assert_eq!((summary.count, summary.unknown), (4, 2));
        assert_eq!((summary.network, summary.files), (120, 210));
    }

    #[test]
    fn a_phase_change_never_reuses_previous_counters() {
        let mut summary = Summary::default();
        let mut t = task(Phase::Staging, 30, 100);
        summary.add(&t, Section::Active, false);
        t.staged = Some((30, 100));
        summary.add(&t, Section::Active, false);
        t.phase = Phase::Verifying;
        summary.add(&t, Section::Active, false);
        summary.add(&t, Section::Active, true);
        t.phase = Phase::Update;
        summary.add(&t, Section::Scheduled, false);
        assert_eq!((summary.count, summary.unknown), (5, 4));
        assert_eq!((summary.network, summary.files), (0, 140));
    }

    #[test]
    fn applying_patches_add_no_disk_bytes_and_unknown_network_plans_stay_visible() {
        let mut summary = Summary::default();
        let mut patch = task(Phase::Downloading, 30, 100);
        patch.external_update = true;
        patch.staged = Some((1, 100_000_000_000));
        summary.add(&patch, Section::Active, false);
        assert_eq!(
            (summary.network, summary.files, summary.unknown),
            (70, 0, 0)
        );
        patch.phase = Phase::Staging;
        summary.add(&patch, Section::Active, false);
        assert_eq!(
            (summary.network, summary.files, summary.unknown),
            (70, 0, 0)
        );
        let fresh = task(Phase::Verifying, 30, 10_000);
        summary.add(&fresh, Section::Active, true);
        assert_eq!(
            (summary.network, summary.files, summary.unknown),
            (70, 9_970, 1)
        );
    }

    #[test]
    fn incomplete_or_overflowing_sizes_do_not_replace_known_amounts() {
        let mut summary = Summary::default();
        let mut t = task(Phase::Downloading, 0, 10);
        t.download_counter = false;
        summary.add(&t, Section::Active, false);
        summary.add(&task(Phase::Queued, 11, 10), Section::Next, false);
        summary.add(&task(Phase::Waiting, 0, 10), Section::Next, false);
        summary.add(&task(Phase::Paused, 0, 10), Section::Paused, false);
        summary.add(&task(Phase::Queued, 0, u64::MAX), Section::Next, false);
        assert_eq!((summary.count, summary.unknown), (5, 4));
        assert_eq!((summary.network, summary.files), (10, 0));
    }
}
