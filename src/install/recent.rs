//! Only successful DASH installations. A disappearing external transfer may
//! have been paused, cancelled or removed, so it never implies success.
use super::{resume, Cx, Job, Launcher, Operation, Progress, Target};
use crate::{
    library::{now, Prefs},
    A, P,
};
use serde::{Deserialize, Deserializer, Serialize};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::Ordering;

const LIMIT: usize = 12;
const LIFETIME: u64 = 30 * 86400;

#[derive(Clone, Copy, Hash, Serialize, Deserialize)]
enum Kind {
    Install,
    Update,
    Refresh,
}

#[derive(Clone, Hash, Serialize, Deserialize)]
pub(crate) struct Record {
    // No names, folder paths or login data in the history. Only look up a
    // currently visible library source with the same account and product.
    owner: String,
    target: Target,
    pub at: u64,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    downloaded: bool,
    kind: Kind,
}

impl Record {
    fn valid(&self, time: u64) -> bool {
        self.owner.len() == 64
            && self.owner.bytes().all(|c| c.is_ascii_hexdigit())
            && match &self.target {
                Target::Steam(id) => *id != 0,
                Target::Epic(s) => {
                    !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control)
                }
                _ => false,
            }
            && self.at <= time.saturating_add(300)
            && time.saturating_sub(self.at) < LIFETIME
    }
    pub fn finished_at(&self) -> Option<String> {
        let timestamp = jiff::Timestamp::from_second(i64::try_from(self.at).ok()?).ok()?;
        Some(
            timestamp
                .to_zoned(jiff::tz::TimeZone::system())
                .strftime("%d.%m в %H:%M")
                .to_string(),
        )
    }

    pub fn status(&self) -> &'static str {
        match self.kind {
            Kind::Install => "Установлено",
            Kind::Update => "Обновлено",
            Kind::Refresh => "Файлы проверены",
        }
    }

    pub fn size_label(&self) -> Option<String> {
        use crate::library::downloads::bytes;
        if self.downloaded {
            return Some(if self.bytes == 0 {
                "Без скачивания".into()
            } else {
                // A resumed job calculates a fresh plan from the partial files.
                format!("Скачано за сеанс {}", bytes(self.bytes))
            });
        }
        // Legacy records only have a full installation size.
        if !matches!(self.kind, Kind::Install) {
            return None;
        }
        (self.bytes > 0).then(|| format!("На диске {}", bytes(self.bytes)))
    }
}

fn remember(list: &mut Vec<Record>, row: Record, time: u64) {
    list.retain(|e| e.valid(time) && (e.target != row.target || e.owner != row.owner));
    list.insert(0, row);
    list.truncate(LIMIT);
}

// An invalid entry must not make unrelated launcher settings unreadable.
pub(crate) fn read<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Record>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    let mut list = Vec::new();
    let time = now();
    if let Some(rows) = v.as_array() {
        for value in rows.iter().take(LIMIT).rev() {
            if let Ok(row) = Record::deserialize(value) {
                if row.valid(time) {
                    remember(&mut list, row, time);
                }
            }
        }
    }
    Ok(list)
}

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Open(u64),
    Folder(u64),
    Clear(u64),
}

pub(crate) struct Row<'a> {
    pub index: usize,
    pub slot: usize,
    pub stamp: u64,
    pub record: &'a Record,
}

pub(crate) fn collection_key(rows: &[Row<'_>]) -> u64 {
    let mut h = DefaultHasher::new();
    for row in rows {
        row.stamp.hash(&mut h);
    }
    h.finish()
}

impl Launcher {
    fn save_download_history(&self, cx: &mut Cx) {
        if cfg!(any(test, feature = "previews")) || self.demo {
            return;
        }
        let prefs = self.rt.prefs.clone();
        let profile = self.rt.profile_key;
        let ticket = Prefs::ticket();
        cx.background_executor()
            .spawn(async move {
                if prefs.save_version(profile, ticket).is_err() {
                    crate::native::log("Не удалось сохранить историю загрузок");
                }
            })
            .detach();
    }

    pub(super) fn finish_native_transfer(
        &mut self,
        job: &Job,
        meter: &Progress,
        completed: &str,
        cx: &mut Cx,
    ) {
        self.rt.transfer_msg.clear();
        let target = &job.row.target;
        let store = target.store();
        // A refresh of this same account may overlap the last disk write.
        // Keep the result, but never save it into a switching profile.
        let selected = self.rt.selected_profile_key();
        if self.rt.profile_key != selected
            || self.rt.profile_key == 0
            || !job.operation.matches_profile(self.rt.profile_key, selected)
        {
            return;
        }
        if job.operation != Operation::Install {
            if self.show_download(&job.row) {
                self.rt.transfer_msg = meter.completion(&job.row.title, completed);
            }
            if matches!(job.operation, Operation::Remove { .. }) {
                let items = &mut self.rt.prefs.completed_downloads;
                let before = items.len();
                items.retain(|row| row.target != *target);
                if items.len() != before {
                    self.save_download_history(cx);
                }
            }
            return;
        }
        let Some(owner) = self
            .rt
            .identity(job.owner)
            .and_then(|id| resume::owner_key(store, &id))
        else {
            return;
        };
        let payload = meter.payload().filter(|_| job.row.native_update);
        let kind = if job.receipt.as_ref().is_some_and(|r| r.fresh) {
            Kind::Install
        } else if job.background.is_some() || payload.is_some_and(|(done, _)| done > 0) {
            Kind::Update
        } else {
            Kind::Refresh
        };
        let at = now();
        let record = Record {
            owner,
            target: target.clone(),
            at,
            bytes: if job.row.native_update {
                payload.map_or(0, |(done, _)| done)
            } else {
                meter.total.load(Ordering::Relaxed)
            },
            downloaded: payload.is_some(),
            kind,
        };
        if !record.valid(at) {
            return;
        }
        if meter.backup_note.get().is_some() && self.show_download(&job.row) {
            self.rt.transfer_msg = meter.completion(&job.row.title, completed);
        }
        remember(&mut self.rt.prefs.completed_downloads, record, at);
        self.save_download_history(cx);
    }

    pub(crate) fn finished_downloads(&self, time: u64) -> Vec<Row<'_>> {
        let list = &self.rt.prefs.completed_downloads;
        if list.is_empty()
            || (!self.demo
                && (self.rt.loading
                    || self.rt.profile_key == 0
                    || self.rt.profile_key != self.rt.selected_profile_key()))
        {
            return Vec::new();
        }
        list.iter()
            .filter_map(|record| {
                if !record.valid(time) || self.rt.installs.contains(&record.target) {
                    return None;
                }
                let owner = if self.demo {
                    0
                } else {
                    self.rt.owners(&record.target).into_iter().find(|&slot| {
                        self.rt
                            .identity(slot)
                            .and_then(|id| resume::owner_key(record.target.store(), &id))
                            .as_ref()
                            == Some(&record.owner)
                    })?
                };
                let (index, slot) = self.games.iter().enumerate().find_map(|(i, g)| {
                    let slot = g
                        .sources
                        .iter()
                        .position(|s| s.target == record.target && !s.dir.as_os_str().is_empty())?;
                    self.visible(g).then_some((i, slot))
                })?;
                let game = &self.games[index];
                let mut h = DefaultHasher::new();
                (
                    self.rt.profile_key,
                    owner,
                    record,
                    &game.uid,
                    &game.sources[slot].dir,
                )
                    .hash(&mut h);
                Some(Row {
                    index,
                    slot,
                    record,
                    stamp: h.finish(),
                })
            })
            .collect()
    }

    pub(crate) fn download_history_action(&mut self, action: Action, cx: &mut Cx) {
        if self.page != P::Downloads {
            return;
        }
        let rows = self.finished_downloads(now());
        match action {
            Action::Clear(key) => {
                if rows.is_empty() || key != collection_key(&rows) {
                    return;
                }
                let keys: Vec<_> = rows
                    .iter()
                    .map(|r| (r.record.owner.clone(), r.record.target.clone()))
                    .collect();
                self.rt.prefs.completed_downloads.retain(|r| {
                    !keys
                        .iter()
                        .any(|(owner, target)| owner == &r.owner && target == &r.target)
                });
                self.save_download_history(cx);
                cx.notify();
            }
            Action::Open(key) | Action::Folder(key) => {
                let Some(row) = rows.iter().find(|r| r.stamp == key) else {
                    return;
                };
                if matches!(action, Action::Open(_)) {
                    self.act(A::Go(P::Game(row.index)), cx);
                } else if let Some(a) = self.install_folder_action(row.index, row.slot) {
                    self.act(a, cx);
                } else {
                    self.notice("Папка игры недоступна. Проверьте подключение диска.");
                }
            }
        }
    }
}

#[cfg(feature = "previews")]
impl Launcher {
    pub(crate) fn preview_completed_downloads(&mut self) {
        use crate::model::Launch;
        let time = now();
        for (name, kind, delay, bytes) in [
            ("witcher", Kind::Refresh, 94500, 48_750_000_000),
            ("aw2", Kind::Install, 4220, 85_300_000_000),
            ("cyberpunk", Kind::Update, 260, 34_000_000_000),
        ] {
            let i = self.index(name);
            let g = &mut self.games[i];
            let target = if name == "aw2" {
                Target::Epic("test:aw2".into())
            } else {
                Target::Steam(g.steam)
            };
            g.sources = vec![Launch {
                target: target.clone(),
                dir: if name == "aw2" {
                    r"C:\Games\Demo".into()
                } else {
                    r"D:\Games\Demo".into()
                },
                bytes,
            }];
            g.owned = true;
            let row = Record {
                owner: "a".repeat(64),
                target,
                kind,
                bytes: if matches!(kind, Kind::Update) {
                    1_000_000_000
                } else {
                    bytes
                },
                downloaded: matches!(kind, Kind::Update),
                at: time - delay,
            };
            remember(&mut self.rt.prefs.completed_downloads, row, time);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "previews")]
    use gpui::AppContext;
    fn row(id: u32, at: u64) -> Record {
        Record {
            target: Target::Steam(id),
            owner: "a".repeat(64),
            at,
            bytes: 1,
            downloaded: false,
            kind: Kind::Install,
        }
    }
    #[test]
    fn patch_history_does_not_label_an_old_install_size_as_a_download() {
        let mut item = row(252490, now());
        item.bytes = 100_000_000_000;
        assert_eq!(item.size_label().as_deref(), Some("На диске 100,00 ГБ"));
        item.kind = Kind::Update;
        assert!(item.size_label().is_none());
        item.target = Target::Epic("ns:item:game".into());
        assert!(item.size_label().is_none());
        item.downloaded = true;
        item.bytes = 1_000_000_000;
        assert_eq!(
            item.size_label().as_deref(),
            Some("Скачано за сеанс 1,00 ГБ")
        );
        item.bytes = 0;
        assert_eq!(item.size_label().as_deref(), Some("Без скачивания"));
    }

    #[test]
    fn history_limits_repeats_and_rejects_stale_untrusted_rows_without_resetting_preferences() {
        let t = now();
        let mut entries = Vec::new();
        for n in 1..=30 {
            remember(&mut entries, row(n, t), t);
        }
        remember(&mut entries, row(20, t), t);
        assert_eq!(entries.len(), LIMIT);
        assert_eq!(
            entries
                .iter()
                .filter(|r| r.target == Target::Steam(20))
                .count(),
            1
        );
        assert_eq!(entries[0].target, Target::Steam(20));
        let mut local = row(2, t);
        local.target = Target::File("bad".into());
        let serialized = serde_json::json!({"network_bits":true,"completed_downloads":[row(5,t),row(6,t-LIFETIME),row(8,t+600),local,17,null]});
        let prefs: Prefs = serde_json::from_value(serialized).unwrap();
        assert!(prefs.network_bits);
        assert_eq!(prefs.completed_downloads.len(), 1);
        assert_eq!(prefs.completed_downloads[0].target, Target::Steam(5));
        assert!(serde_json::from_str::<Prefs>("{}")
            .unwrap()
            .completed_downloads
            .is_empty());
    }
    #[cfg(feature = "previews")]
    #[gpui::test]
    fn completed_task_survives_reload_only_for_its_current_owner(cx: &mut gpui::TestAppContext) {
        use crate::library::downloads::Transfer;
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        e.update(cx, |app, cx| {
            let i = app.index("deadlock");
            app.sample_players(i, true, cx);
            app.demo = false;
            app.rt.loading = true;
            let source = &app.games[i].sources[0];
            let mut job = Job {
                owner: app.rt.accounts.steam[0].generation,
                row: Transfer::pending(
                    source.target.clone(),
                    app.games[i].title.clone(),
                    Some('D'),
                ),
                receipt: None,
                dir: source.dir.clone(),
                stop: Default::default(),
                operation: Operation::Install,
                resume: false,
                cancel: false,
                run_now: false,
                play_during_session: false,
                move_files: Default::default(),
                background: None,
            };
            let meter = crate::install::tests::progress();
            meter.total.store(12345, Ordering::Relaxed);
            app.finish_native_transfer(&job, &meter, "Готово", cx);
            assert!(app.finished_downloads(now()).is_empty());
            app.rt.loading = false;
            let exported = serde_json::to_string(&app.rt.prefs.completed_downloads).unwrap();
            for private in [
                "DASH Games".into(),
                job.row.title.clone(),
                app.rt.identity(job.owner).unwrap(),
                "Mira".into(),
            ] {
                assert!(!exported.contains(&private));
            }
            app.rt.prefs =
                serde_json::from_slice(&serde_json::to_vec(&app.rt.prefs).unwrap()).unwrap();
            let visible = app.finished_downloads(now());
            assert_eq!(visible.len(), 1);
            assert_eq!(visible[0].record.bytes, 12345);
            assert!(visible[0].record.finished_at().unwrap().contains(" в "));
            assert_eq!(visible[0].index, i);
            let old = visible[0].stamp;
            app.goto(P::Downloads);
            // Another account still owns this installation. It must not
            // inherit a record made for an account which lost its license.
            let licenses = app.rt.accounts.steam[0].games.take();
            app.rt.accounts.invalidate_owners();
            assert!(app.finished_downloads(now()).is_empty());
            app.download_history_action(Action::Open(old), cx);
            assert!(app.page == P::Downloads);
            app.rt.accounts.steam[0].games = licenses;
            app.rt.accounts.invalidate_owners();
            app.rt.profile_key = 123;
            assert!(app.finished_downloads(now()).is_empty());
            app.rt.profile_key = app.rt.selected_profile_key();
            assert_eq!(app.finished_downloads(now()).len(), 1);
            job.operation = Operation::Remove {
                verify: false,
                profile: app.rt.profile_key.wrapping_add(1),
                record: [1; 32],
            };
            app.finish_native_transfer(&job, &meter, "Удалено", cx);
            assert_eq!(app.rt.prefs.completed_downloads.len(), 1);
            job.operation = Operation::Remove {
                verify: false,
                profile: app.rt.profile_key,
                record: [1; 32],
            };
            app.finish_native_transfer(&job, &meter, "Удалено", cx);
            assert!(app.rt.prefs.completed_downloads.is_empty());
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn history_tracks_the_right_copy_and_never_uses_an_obsolete_clear_button(
        cx: &mut gpui::TestAppContext,
    ) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        e.update(cx, |app, cx| {
            app.demo = true;
            app.rt = crate::runtime::Runtime::preview();
            app.goto(P::Downloads);
            app.preview_completed_downloads();
            let rows = app.finished_downloads(now());
            assert_eq!(rows.len(), 3);
            let old = collection_key(&rows);
            let original = rows[1].stamp;
            let game = rows[1].index;
            assert_eq!(app.games[game].key, "aw2");
            let uid = app.games[game].uid.clone();
            app.rt.prefs.hidden.insert(uid.clone());
            assert_eq!(app.finished_downloads(now()).len(), 2);
            app.download_history_action(Action::Clear(old), cx);
            app.download_history_action(Action::Open(original), cx);
            assert!(app.page == P::Downloads);
            assert_eq!(app.rt.prefs.completed_downloads.len(), 3);
            app.rt.prefs.hidden.remove(&uid);
            app.games.swap(0, game);
            app.download_history_action(Action::Open(original), cx);
            assert!(app.page == P::Game(0));
            app.goto(P::Downloads);
            app.games[0].sources[0].dir = "".into();
            let key = collection_key(&app.finished_downloads(now()));
            app.download_history_action(Action::Clear(key), cx);
            assert_eq!(app.rt.prefs.completed_downloads.len(), 1);
            assert_eq!(app.games[0].uid, uid);
        });
    }
}
