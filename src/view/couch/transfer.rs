//! Inline transfer status for the focused game. Secondary sources can be
//! active while the primary source still offers Play.
use super::*;
use crate::install::Sample;
use crate::library::downloads::{bytes, percent, rate_label, Transfer};
use crate::view::hub::{activity, check_clock, steam_schedule, time_left, LocalWork};

#[derive(Clone, Copy)]
pub(super) enum Slot {
    Home,
    Library,
    Footer,
    Product,
}

impl Slot {
    // Reserve room for the longest action labels and the keyboard hints.
    fn controls(self) -> f32 {
        match self {
            Self::Home => 690.,
            Self::Library => 540.,
            Self::Footer => 895.,
            Self::Product => 905.,
        }
    }

    fn width(self, row: f32, scale: f32) -> f32 {
        (row - self.controls() * scale).clamp(245. * scale, 358. * scale)
    }
}

pub(super) fn accent(phase: Phase) -> u32 {
    match phase {
        Phase::Paused | Phase::Queued | Phase::Update => 0xffd29b,
        _ => 0x94d3ff,
    }
}

// Client manifests may still report the last download counter while verifying
// or installing. Only the native job or explicit staged bytes measure files.
fn stale_counter(t: &Transfer) -> bool {
    t.logical_speed.is_none()
        && (t.phase == Phase::Verifying
            || (t.phase == Phase::Downloading && !t.download_counter && t.done > 0)
            || (t.phase == Phase::Staging && t.staged.is_none() && t.done > 0))
}

pub(super) fn fraction(t: &Transfer) -> Option<f32> {
    if let Some(local) = LocalWork::for_transfer(t) {
        return local.fraction();
    }
    if t.display_counts().0 == 0
        || stale_counter(t)
        || matches!(t.phase, Phase::Update | Phase::Waiting)
    {
        return None;
    }
    t.progress()
}

pub(super) fn percentage(t: &Transfer, value: f32) -> String {
    if LocalWork::for_transfer(t).is_some() {
        return percent(value);
    }
    let (done, total) = t.display_counts();
    if value < 0.001 {
        "<0,1%".into()
    } else if value > 0.999 && done < total {
        ">99,9%".into()
    } else {
        percent(value)
    }
}

fn amount(t: &Transfer, files: bool, compact: bool) -> Option<String> {
    if let Some(local) = LocalWork::for_transfer(t) {
        return local
            .amount(compact)
            .or_else(|| local.disk_note().map(str::to_owned));
    }
    let name = t.count_label(files);
    let (done, total) = t.display_counts();
    if stale_counter(t) {
        None
    } else if fraction(t).is_some() {
        let done = bytes(done.min(total));
        if compact && t.is_patch() {
            Some(format!("{name} · {}", bytes(total)))
        } else if compact {
            Some(format!("{name} · {done}"))
        } else {
            Some(format!("{name} · {done} / {}", bytes(total)))
        }
    } else if total > 0 {
        let kind = if t.phase == Phase::Update {
            "Объём"
        } else {
            name
        };
        Some(format!("{kind} · {}", bytes(total)))
    } else if done > 0 && !matches!(t.phase, Phase::Waiting | Phase::Update) {
        Some(format!("{name} · {}", bytes(done)))
    } else {
        None
    }
}

fn files_left(t: &Transfer) -> Option<u64> {
    if t.is_patch() {
        return None;
    }
    let (done, total) = if t.logical_speed.is_some() {
        (t.done, t.total)
    } else {
        t.staged?
    };
    (total > done).then(|| total - done)
}

fn tracking_bounds(l: Layout) -> Option<[f32; 4]> {
    // Keep the game logo and both bound keyboard/controller commands clear.
    let row = l.w - l.pad * 2.;
    let w = (row - 472. * l.scale).min(940. * l.scale);
    let h = 194. * l.scale;
    let y = l.top - h - 36. * l.scale;
    (w >= 640. * l.scale && y >= 98. * l.scale).then_some([row - w, y, w, h])
}

pub(super) fn badge(t: &Transfer) -> (&'static str, u32) {
    let symbol = match t.phase {
        Phase::Paused => "pause",
        Phase::Waiting | Phase::Queued => "clock",
        Phase::Staging | Phase::Verifying => "disk",
        _ => "download",
    };
    (symbol, accent(t.phase))
}

pub(super) fn poster_meter(t: &Transfer, w: f32, h: f32, s: f32) -> Option<Div> {
    let p = fraction(t)?;
    let width = w - 20. * s;
    Some(
        rect(0., 0., w, h)
            .child(fade(w, h, 0., 0x080a10de, 0x080a1000, 0.19))
            .child(
                rect(10. * s, h - 13. * s, width, 4. * s)
                    .rounded_full()
                    .bg(rgba(0xffffff4a))
                    .child(
                        rect(0., 0., width * p, 4. * s)
                            .rounded_full()
                            .bg(rgb(accent(t.phase))),
                    ),
            ),
    )
}

impl Launcher {
    pub(super) fn couch_transfer(&self, entry: &Entry) -> Option<&Transfer> {
        match entry {
            Entry::Game(i, uid) => self
                .games
                .get(*i)
                .filter(|g| g.uid == *uid)
                .and_then(|g| self.display_transfer(g))
                .filter(|t| self.show_download(t)),
            Entry::Download(i, target) => self.couch_download_row(*i, target).map(|(t, _)| t),
            _ => None,
        }
    }

    pub(super) fn couch_transfer_label(&self, t: &Transfer) -> &'static str {
        if let Some(status) = self.removal_status(t) {
            status.label
        } else if let Some(local) = LocalWork::for_transfer(t) {
            local.compact_label()
        } else if self.transfer_pending(t) {
            "Подготовка"
        } else if steam_schedule(t, library::now()).is_some() {
            "По расписанию"
        } else {
            self.rt.installs.label(t)
        }
    }

    fn couch_file_progress(&self, t: &Transfer) -> bool {
        LocalWork::for_transfer(t).is_some()
            || t.displays_files(t.logical_speed.is_some() || self.rt.installs.contains(&t.target))
    }

    fn couch_transfer_note(&self, t: &Transfer, compact: bool) -> Option<String> {
        if let Some(reason) = self.queued_reason(t) {
            Some(reason)
        } else if let Some(status) = self.removal_status(t) {
            status.progress(compact).map(|(_, text)| text)
        } else if let Some(at) = steam_schedule(t, library::now()) {
            Some(
                at.to_zoned(jiff::tz::TimeZone::system())
                    .strftime("%d.%m в %H:%M")
                    .to_string(),
            )
        } else {
            amount(t, self.couch_file_progress(t), compact)
        }
    }

    pub(super) fn couch_transfer_detail(&self, t: &Transfer) -> Option<String> {
        self.couch_transfer_note(t, self.rt.installs.is_removing(t))
    }

    fn couch_activity(&self, t: &Transfer) -> Option<&Sample> {
        if self.rt.installs.is_removing(t)
            || t.applying_changes() && !t.native_update && t.local_counts().is_none()
        {
            return None;
        }
        self.rt
            .installs
            .activity(t)
            .or_else(|| self.rt.external_activity(t))
            .filter(|a| {
                a.steam_rate_estimate.is_some()
                    || (a.network_available || a.disk_available) && a.history().next().is_some()
            })
    }

    pub(super) fn couch_has_chart(&self, t: &Transfer, l: Layout) -> bool {
        tracking_bounds(l).is_some() && self.couch_activity(t).is_some()
    }

    pub(super) fn couch_eta(&self, t: &Transfer) -> Option<String> {
        if LocalWork::for_transfer(t).is_some() {
            return None;
        }
        self.couch_activity(t)?.estimate(t).map(time_left)
    }

    pub(super) fn couch_tracking(&self, t: &Transfer, l: Layout) -> Option<Div> {
        let a = self.couch_activity(t)?;
        let s = l.scale;
        let [left, top, w, h] = tracking_bounds(l)?;
        let edge = 22. * s;
        let width = w - edge * 2.;
        let y = 28. * s;
        let files = self.couch_file_progress(t);
        let color = if files {
            activity::FILES
        } else {
            activity::NET
        };
        let mut d = rect(left, top, w, h)
            .rounded(px(18. * s))
            .bg(rgba(0x151a24ec));
        let local = LocalWork::for_transfer(t);
        let mut status = if t.local_check_label().is_none()
            && local.is_some_and(|l| !l.applying && l.fraction().is_some())
        {
            "Чтение с диска".to_owned()
        } else {
            self.couch_transfer_label(t).to_owned()
        };
        if let Some(p) = fraction(t) {
            status.push_str(&format!("  ·  {}", percentage(t, p)));
            d = d.child(
                rect(edge, 51. * s, width, 6. * s)
                    .rounded_full()
                    .bg(rgba(0xffffff30))
                    .child(
                        rect(0., 0., width * p, 6. * s)
                            .rounded_full()
                            .bg(rgb(color)),
                    ),
            );
        } else {
            d = d.child(rect(edge, 53. * s, width, 1.).bg(rgba(0xffffff25)));
        }
        let right = w - edge;
        let title_w = match local {
            Some(l) if l.applying => 318.,
            Some(_) if t.local_check_label().is_some() => 282.,
            Some(_) => 252.,
            None => 220.,
        } * s;
        let mut detail_w = width - title_w;
        d = d.child(label(edge, y, title_w, status, 19. * s, MED, color));
        let clock = self
            .couch_eta(t)
            .or_else(|| check_clock(Some(a), t).filter(|_| detail_w >= 438. * s));
        if let Some(eta) = clock {
            let eta_w = if local.is_some() { 214. } else { 151. } * s;
            detail_w -= eta_w;
            d = d.child(
                rect(right - eta_w, 12. * s, eta_w, 32. * s)
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8. * s))
                    .child(icon("clock", 18. * s, SILVER))
                    .child(font(eta, 17. * s, MED, WHITE).truncate()),
            );
        }
        if let Some(detail) = amount(t, files, local.is_some() && detail_w < 338. * s) {
            d = d.child(label(
                edge + title_w,
                y,
                detail_w,
                detail,
                if detail_w < 250. * s { 15. } else { 17. } * s,
                MED,
                WHITE,
            ));
        }
        let col = (width * 0.26).clamp(168. * s, 197. * s);
        let mut x = edge;
        let bits = self.rt.prefs.network_bits;
        let (done, total) = t.display_counts();
        let network = local.and_then(|l| activity::local_network_note(t, l, a.received, true));
        let net = activity::network_text(t, Some(a), bits);
        for (available, name, tint, value, note) in [
            (
                (net.is_some() || network.is_some()) && (!t.applying_changes() || t.native_update),
                "Сеть",
                activity::NET,
                net.unwrap_or_else(|| "—".into()),
                if local.is_some() {
                    network
                } else if let Some((received, size)) = t.active_payload() {
                    if t.native_update {
                        Some(format!(
                            "Скачать ещё {}",
                            bytes(size.saturating_sub(received))
                        ))
                    } else {
                        Some(format!("{} / {}", bytes(received), bytes(size)))
                    }
                } else if files {
                    (a.received > 0).then(|| format!("Получено {}", bytes(a.received)))
                } else {
                    (total > done && t.download_counter)
                        .then(|| format!("Скачать ещё {}", bytes(total - done)))
                },
            ),
            (
                a.disk_available,
                "Диск",
                activity::FILES,
                rate_label(a.file_rate(), false),
                if t.is_patch() {
                    None
                } else if files || t.active_payload().is_some() {
                    files_left(t).map(|remaining| format!("Обработать {}", bytes(remaining)))
                } else {
                    t.staged
                        .map(|(done, total)| format!("{} / {}", bytes(done), bytes(total)))
                },
            ),
        ] {
            if !available {
                continue;
            }
            let size = ((col - 8. * s) / (value.chars().count().max(7) as f32 * 0.63)).min(22. * s);
            d = d
                .child(
                    rect(x, 82. * s, 9. * s, 9. * s)
                        .rounded_full()
                        .bg(rgb(tint)),
                )
                .child(label(
                    x + 17. * s,
                    86. * s,
                    col - 24. * s,
                    name,
                    16. * s,
                    MED,
                    SILVER,
                ))
                .child(label(
                    x,
                    122. * s,
                    col - 8. * s,
                    value,
                    size,
                    BOLD,
                    WHITE,
                ));
            if let Some(note) = note {
                d = d.child(label(x, 161. * s, col - 8. * s, note, 14. * s, REG, SILVER));
            }
            x += col;
        }
        let chart_w = right - x;
        let chart_h = 70. * s;
        let peak = if a.peak() > 0 {
            format!("Пик сети {}", rate_label(a.peak(), bits))
        } else {
            "Сейчас".to_owned()
        };
        Some(
            d.child(rect(x, 75. * s, chart_w, chart_h).child(activity::chart(
                a.history().collect(),
                chart_w,
                chart_h,
            )))
            .child(label(x, 164. * s, 82. * s, "За 60 с", 14. * s, MED, SILVER))
            .child(
                label(
                    x + 82. * s,
                    164. * s,
                    chart_w - 82. * s,
                    peak,
                    14. * s,
                    MED,
                    SILVER,
                )
                .text_align(TextAlign::Right),
            )
            .child(cover_outline(w, h, 18. * s)),
        )
    }

    pub(super) fn couch_meter(&self, t: &Transfer, slot: Slot, row: f32, s: f32) -> Div {
        let w = slot.width(row, s);
        let removal = self.removal_status(t);
        let local = LocalWork::for_transfer(t);
        let activity = self.couch_activity(t);
        let estimate = activity.and_then(|a| a.steam_rate_estimate);
        let rate = activity.map_or(0, |a| match t.phase {
            _ if local.is_some() => {
                if w >= 320. * s && a.disk_available {
                    a.file_rate()
                } else {
                    0
                }
            }
            Phase::Downloading if a.network_available => t.speed,
            Phase::Downloading => estimate.map_or(0, |(rate, _)| rate),
            Phase::Verifying | Phase::Staging if a.disk_available => a.file_rate(),
            _ => 0,
        });
        let compact = if local.is_some() || removal.is_some() {
            rate > 0 || w < 285. * s
        } else {
            rate > 0 && w < 320. * s
        };
        let (status, progress, detail) = if let Some(status) = removal {
            let (progress, count) = status.progress(compact).unzip();
            (
                status.label,
                progress,
                count.or_else(|| self.queued_reason(t)),
            )
        } else {
            (
                self.couch_transfer_label(t),
                fraction(t),
                self.couch_transfer_note(t, compact),
            )
        };
        let source = t.target.store();
        let color = accent(t.phase);
        let two_lines = detail.is_some() || rate > 0;
        let y = if progress.is_some() {
            8.
        } else if two_lines {
            13.
        } else {
            25.
        } * s;
        let small = w < 290. * s;
        let size = if small && t.applying_changes() {
            12.5
        } else if small {
            13.5
        } else {
            15.
        } * s;
        let pct_w = if progress.is_some() { 68. * s } else { 0. };
        let title = if local.is_some() || removal.is_some() || small && progress.is_some() {
            status.to_owned()
        } else {
            format!("{} · {status}", source.label())
        };
        let mut node = div()
            .relative()
            .flex_none()
            .w(px(w))
            .h(px(50. * s))
            .child(glyph(0., y, source.icon(), 16. * s, WHITE))
            .child(label(
                23. * s,
                y,
                w - pct_w - 24. * s,
                title,
                size,
                MED,
                color,
            ));
        if let Some(p) = progress {
            let value = if removal.is_some() {
                percent(p)
            } else {
                percentage(t, p)
            };
            node = node
                .child(
                    label(w - pct_w, y, pct_w, value, size, MED, WHITE)
                        .text_align(TextAlign::Right),
                )
                .child(
                    rect(0., 46. * s, w, 4. * s)
                        .rounded_full()
                        .bg(rgba(0xffffff30))
                        .child(rect(0., 0., w * p, 4. * s).rounded_full().bg(rgb(color))),
                );
        }
        let bits = local.is_none() && t.phase == Phase::Downloading && self.rt.prefs.network_bits;
        let speed_w = if rate == 0 {
            0.
        } else if bits {
            130. * s
        } else {
            122. * s
        };
        if let Some(detail) = detail {
            node = node.child(label(
                0.,
                y + 21. * s,
                w - speed_w,
                detail,
                size,
                REG,
                SILVER,
            ));
        }
        if rate > 0 {
            let name = if estimate.is_some() {
                "≈"
            } else if local.is_none() && t.phase == Phase::Downloading {
                "Сеть"
            } else {
                "Диск"
            };
            node = node.child(
                label(
                    w - speed_w,
                    y + 21. * s,
                    speed_w,
                    format!("{name} {}", rate_label(rate, bits)),
                    size,
                    MED,
                    WHITE,
                )
                .text_align(TextAlign::Right),
            );
        }
        node
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    #[::core::prelude::v1::test]
    fn transfer_status_and_controls_fit_on_compact_and_wide_screens() {
        for (w, h) in [
            (900., 540.),
            (1280., 720.),
            (2560., 1440.),
            (2560., 1080.),
            (3840., 2160.),
        ] {
            let l = Layout::new(w, h, Tab::Home);
            let full = l.w - l.pad * 2.;
            for slot in [Slot::Home, Slot::Library, Slot::Footer, Slot::Product] {
                let row = if matches!(slot, Slot::Home) {
                    full - l.card[0] - l.gap
                } else {
                    full
                };
                let width = slot.width(row, l.scale);
                assert!(width >= 245. * l.scale);
                assert!(width + slot.controls() * l.scale <= row + 0.1);
            }
            let l = Layout::new(w, h, Tab::Downloads);
            let [x, y, width, height] = tracking_bounds(l).unwrap();
            assert!(x + 0.1 >= 472. * l.scale);
            assert!(x + width <= full + 0.1);
            assert!(y >= 98. * l.scale);
            assert!(y + height < l.top - 31. * l.scale);
        }
        assert!(tracking_bounds(Layout::new(740., 450., Tab::Downloads)).is_none());
    }

    #[::core::prelude::v1::test]
    fn manifest_wait_ignores_old_byte_counts_in_both_card_sizes() {
        let mut t = Transfer::pending(crate::model::Target::Steam(1), "Game".into(), None);
        t.native_update = true;
        t.phase = Phase::Verifying;
        t.local_check = Some(crate::library::downloads::LocalCheck::Manifest);
        t.logical_speed = Some(0);
        t.done = 50;
        t.total = 100;
        assert_eq!(fraction(&t), None);
        for compact in [false, true] {
            assert_eq!(amount(&t, true, compact), None);
        }
    }

    #[::core::prelude::v1::test]
    fn patch_local_progress_never_reuses_network_or_previous_stage() {
        let mut t = Transfer::pending(
            crate::model::Target::Steam(252490),
            "Rust".into(),
            Some('D'),
        );
        t.native_update = true;
        t.logical_speed = Some(0);
        t.phase = Phase::Verifying;
        t.total = 56_000_000_000;
        t.done = 500_000_000;
        t.staged = Some((14_000_000_000, t.total));
        t.payload = Some((35_000_000, 140_000_000));
        assert_eq!(fraction(&t), Some(0.25));
        assert_eq!(
            amount(&t, true, false).as_deref(),
            Some("Проверено 14,00 ГБ из 56,00 ГБ")
        );
        t.staged = Some((0, t.total));
        assert_eq!(percentage(&t, fraction(&t).unwrap()), "0,0%");
        t.phase = Phase::Staging;
        t.staged = Some((50_000_000, 100_000_000));
        assert_eq!(fraction(&t), Some(0.5));
        assert_eq!(
            amount(&t, true, false).as_deref(),
            Some("Обработано 50,0 МБ из 100,0 МБ")
        );
        t.staged = None;
        assert!(fraction(&t).is_none());
        assert!(amount(&t, true, false).is_none());
    }

    #[::core::prelude::v1::test]
    fn file_progress_never_reuses_the_download_counter() {
        let mut t = Transfer::pending(crate::model::Target::Steam(42), String::new(), None);
        t.done = 40;
        t.total = 100;
        for phase in [Phase::Verifying, Phase::Staging] {
            t.phase = phase;
            assert_eq!(files_left(&t), None);
            assert_eq!(fraction(&t), None);
            assert_eq!(amount(&t, true, false), None);
        }
        t.phase = Phase::Downloading;
        t.staged = Some((10, 200));
        assert_eq!(files_left(&t), Some(190));
        t.staged = None;
        t.logical_speed = Some(0);
        t.phase = Phase::Verifying;
        assert_eq!(files_left(&t), Some(60));
        assert_eq!(fraction(&t), Some(0.4));
        t.total = 0;
        assert_eq!(files_left(&t), None);
        assert_eq!(fraction(&t), None);
    }

    #[::core::prelude::v1::test]
    fn unavailable_or_stale_transfer_counts_are_not_percentages() {
        let mut t = Transfer::pending(crate::model::Target::Steam(42), String::new(), None);
        for phase in [
            Phase::Downloading,
            Phase::Paused,
            Phase::Verifying,
            Phase::Update,
        ] {
            t.phase = phase;
            assert_eq!(fraction(&t), None);
            assert_eq!(amount(&t, false, false), None);
        }
        t.total = 1_000_000;
        t.done = 500_000;
        assert_eq!(fraction(&t), None);
        assert_eq!(amount(&t, false, false).as_deref(), Some("Объём · 1,0 МБ"));
        t.phase = Phase::Paused;
        assert_eq!(fraction(&t), Some(0.5));
        assert_eq!(
            amount(&t, false, false).as_deref(),
            Some("Сеть · 500 КБ / 1,0 МБ")
        );
        t.done = 1;
        assert_eq!(percentage(&t, fraction(&t).unwrap()), "<0,1%");
        t.done = t.total - 1;
        assert_eq!(percentage(&t, fraction(&t).unwrap()), ">99,9%");
    }

    #[gpui::test]
    fn removal_uses_only_measured_files_and_never_a_network_chart(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, _| {
            let mut t = a.rt.installs.test_removal();
            t.total = 150_000_000_000;
            assert_eq!(a.couch_transfer_label(&t), "Удаление файлов");
            assert!(a.couch_activity(&t).is_none());
            assert!(a.couch_transfer_detail(&t).is_none());
            assert!(a.couch_eta(&t).is_none());
            a.rt.installs.test_removal_progress(0, 64_000);
            assert_eq!(
                a.couch_transfer_detail(&t).as_deref(),
                Some("0 / 64\u{202f}000")
            );
            a.rt.installs.test_removal_progress(40_000, 64_000);
            assert_eq!(
                a.couch_transfer_note(&t, false).as_deref(),
                Some("Обработано 40\u{202f}000 из 64\u{202f}000")
            );
            assert!(a.couch_activity(&t).is_none());
            assert!(a.couch_eta(&t).is_none());
            for row in [940., 1350.] {
                let _ = a.couch_meter(&t, Slot::Home, row, 1.);
            }
            t.phase = Phase::Queued;
            assert_eq!(a.couch_transfer_label(&t), "Удаление в очереди");
            assert!(a.couch_transfer_detail(&t).is_none());
        });
    }

    #[gpui::test]
    fn native_progress_names_files_while_client_progress_names_payload(
        cx: &mut gpui::TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, _| {
            let mut t = Transfer::pending(crate::model::Target::Steam(42), String::new(), None);
            t.phase = Phase::Downloading;
            t.done = 14_150_000_000;
            t.total = 34_000_000_000;
            t.logical_speed = Some(54_000_000);
            t.speed = 26_000_000;
            assert_eq!(
                a.couch_transfer_detail(&t).as_deref(),
                Some("Файлы · 14,15 ГБ / 34,00 ГБ")
            );
            assert_eq!(
                a.couch_transfer_note(&t, true).as_deref(),
                Some("Файлы · 14,15 ГБ")
            );
            t.payload = Some((35_000_000, 140_000_000));
            assert_eq!(files_left(&t), Some(19_850_000_000));
            assert_eq!(
                a.couch_transfer_detail(&t).as_deref(),
                Some("Файлы · 14,15 ГБ / 34,00 ГБ")
            );
            t.native_update = true;
            assert_eq!(fraction(&t), Some(0.25));
            assert_eq!(
                a.couch_transfer_detail(&t).as_deref(),
                Some("Патч · 35,0 МБ / 140,0 МБ")
            );
            assert_eq!(files_left(&t), None);
            t.phase = Phase::Verifying;
            t.payload = Some((140_000_000, 140_000_000));
            assert_eq!(a.couch_transfer_label(&t), "Применение изменений");
            assert!(a.couch_transfer_detail(&t).is_none());
            assert!(fraction(&t).is_none());
            t.payload = Some((35_000_000, 140_000_000));
            t.phase = Phase::Paused;
            assert_eq!(
                a.couch_transfer_note(&t, true).as_deref(),
                Some("Патч · 140,0 МБ")
            );
            t.payload = None;
            assert!(a.couch_transfer_detail(&t).is_none());
            t.native_update = false;
            t.phase = Phase::Downloading;
            t.logical_speed = None;
            assert_eq!(
                a.couch_transfer_detail(&t).as_deref(),
                Some("Сеть · 14,15 ГБ / 34,00 ГБ")
            );
            t.download_counter = false;
            assert_eq!(a.couch_transfer_detail(&t), None);
            assert_eq!(fraction(&t), None);
            t.phase = Phase::Update;
            t.scheduled_at = Some(library::now() + 3600);
            let expected = steam_schedule(&t, library::now())
                .unwrap()
                .to_zoned(jiff::tz::TimeZone::system())
                .strftime("%d.%m в %H:%M")
                .to_string();
            assert_eq!(a.couch_transfer_label(&t), "По расписанию");
            assert_eq!(a.couch_transfer_detail(&t), Some(expected));
            t.scheduled_at = Some(1);
            assert_eq!(a.couch_transfer_label(&t), "Доступно обновление");
            assert_eq!(
                a.couch_transfer_detail(&t).as_deref(),
                Some("Объём · 34,00 ГБ")
            );
        });
    }
}
