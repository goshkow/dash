//! A comparison is a short-lived capability for one game, one session and one
//! version of one chosen file. No local paths or payloads are persisted by DASH.
use super::{restore_file, *};
use std::time::{Duration, Instant};

const REVIEW_LIMIT: Duration = Duration::from_secs(300);
const EXPIRED: &str = "Сравнение устарело. Выберите сохранение ещё раз";

pub struct Comparison {
    pub row: usize,
    pub(super) list_scroll: f32,
    pub local_path: String,
    pub local_bytes: u64,
    pub local_modified: Option<u64>,
    pub identical: bool,
    // Empty in previews and after the single-use payload has been consumed.
    payload: Option<Payload>,
}

struct Payload {
    game: String,
    file: File,
    bytes: Vec<u8>,
    candidate: restore_file::Candidate,
    checked: Instant,
}

impl Comparison {
    fn from_payload(row: usize, p: Payload) -> Self {
        Self {
            row,
            list_scroll: 0.,
            local_path: p.candidate.path.display().to_string(),
            local_bytes: p.candidate.bytes,
            local_modified: p.candidate.modified,
            identical: p.candidate.identical,
            payload: Some(p),
        }
    }
}

impl State {
    pub fn comparison(&self) -> Option<&Comparison> {
        self.comparison.as_ref()
    }
    pub fn can_restore(&self, file: &File) -> bool {
        self.can_export(file) && file.bytes != Some(0) && restore_file::eligible(&file.name)
    }
    pub(super) fn download_source(&self) -> Option<(Download, Option<u32>)> {
        match (self.owner, self.remote.clone(), self.epic.as_ref()) {
            (Some(owner), Some(remote), None) => {
                Some((Download::Steam(owner, remote), Some(owner.app)))
            }
            (None, None, Some(epic)) => Some((Download::Epic(epic.archive.clone()?), None)),
            _ => None,
        }
    }
    fn save_at(&self, row: usize) -> Option<&File> {
        let Status::Ready(list) = &self.status else {
            return None;
        };
        list.files.get(row).filter(|f| self.can_restore(f))
    }
    fn finish_restore(&mut self, row: usize, result: Option<Result<String, &'static str>>) {
        self.copy_lifetime = None;
        self.comparison = None;
        self.copying = None;
        self.restored = matches!(result, Some(Ok(_)));
        self.result_row = result.as_ref().map(|_| row);
        self.result = result;
        self.revision = self.revision.wrapping_add(1);
    }
    fn pending_review(&self, revision: u64, row: usize) -> bool {
        self.revision == revision
            && self.copying == Some(CopyJob::Compare(row))
            && self.comparison().is_some_and(|view| view.row == row)
    }
}

impl Launcher {
    pub(crate) const CLOUD_BUSY: &'static str =
        "Закройте игру и дождитесь завершения работы с файлами.";

    pub(crate) fn cloud_review_back(&mut self, cx: &mut Cx) -> bool {
        let P::Cloud(i) = self.page else { return false };
        let s = &self.rt.cloud;
        if s.comparison.is_none() {
            return false;
        }
        let revision = s.revision;
        if let Some((slot, _, _)) = self.cloud_player(i) {
            self.cloud_action(Action::Cancel(slot, revision), cx);
        } else {
            self.reconcile_cloud_owner(i);
        }
        true
    }

    // Steam can still be uploading after the game process has exited. The
    // runtime outlives the cloud page, but only the launch tasks hold leases.
    // Dropping the last one on completion or cancellation releases the game.
    #[must_use]
    pub(crate) fn hold_steam_cloud(&mut self, appid: u32) -> Arc<()> {
        let pending = &mut self.rt.steam_cloud_pending;
        pending.retain(|_, lease| lease.strong_count() > 0);
        if let Some(lease) = pending.get(&appid).and_then(|lease| lease.upgrade()) {
            return lease;
        }
        let lease = Arc::new(());
        if !matches!(appid, 0 | u32::MAX) {
            pending.insert(appid, Arc::downgrade(&lease));
        }
        lease
    }

    pub fn cloud_game_busy(&self, i: usize) -> bool {
        use crate::library::downloads::Phase;
        self.games.get(i).is_none_or(|game| {
            self.game_in_use(game)
                || self.rt.starting.contains(&game.uid)
                || self
                    .rt
                    .steam_cloud_pending
                    .get(&game.steam)
                    .is_some_and(|lease| lease.strong_count() > 0)
                || game
                    .sources
                    .iter()
                    .any(|s| self.rt.installs.contains(&s.target))
                || self
                    .display_transfer(game)
                    .is_some_and(|t| !matches!(t.phase, Phase::Update | Phase::Paused))
        })
    }

    pub(super) fn compare_save(&mut self, i: usize, revision: u64, row: usize, cx: &mut Cx) {
        let s = &self.rt.cloud;
        if self.demo
            || cfg!(any(test, feature = "previews"))
            || s.revision != revision
            || s.copying.is_some()
            || !self.cloud_valid(i)
            || self.cloud_game_busy(i)
        {
            return;
        }
        let Some(file) = s.save_at(row).cloned() else {
            return;
        };
        let Some((source, _)) = s.download_source() else {
            return;
        };
        let game = self.games[i].uid.clone();
        let selection = CopyJob::Compare(row);
        let revision = revision.wrapping_add(1);
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Сравнить с сохранением".into()),
        });
        let (lifetime, cancelled) = tokio::sync::oneshot::channel();
        let s = &mut self.rt.cloud;
        s.revision = revision;
        s.copy_lifetime = Some(lifetime);
        s.copying = Some(selection);
        s.result = None;
        s.result_row = None;
        s.restored = false;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let work: Result<Option<Comparison>, &'static str> = async {
                let path = match picker.await {
                    Ok(Ok(None)) => return Ok(None),
                    Ok(Ok(Some(mut paths))) if paths.len() == 1 => {
                        paths.pop().ok_or(FOLDER_ERROR)?
                    }
                    _ => return Err("Не удалось открыть выбранное сохранение"),
                };
                let mut active = || {
                    weak.update(cx, |app, _| {
                        app.page == P::Cloud(i)
                            && app.copying_cloud_file(&source, revision, selection)
                            && !app.cloud_game_busy(i)
                    })
                    .unwrap_or(false)
                };
                if !active() {
                    return Err(Self::CLOUD_BUSY);
                }
                let service = accounts::service().ok_or("Облачный сервис недоступен")?;
                let (file, data, _) = service
                    .spawn(source.clone().read_one(file, cancelled))
                    .await
                    .map_err(|_| "Не удалось получить копию из облака")??;
                // The game can start during the download. Do not acquire the
                // exclusive local save handle on behalf of an obsolete review.
                if !active() {
                    return Err(Self::CLOUD_BUSY);
                }
                cx.background_executor()
                    .spawn(async move {
                        let candidate = restore_file::inspect(path, &file.name, &data)?;
                        Ok(Some(Comparison::from_payload(
                            row,
                            Payload {
                                game,
                                file,
                                bytes: data,
                                candidate,
                                checked: Instant::now(),
                            },
                        )))
                    })
                    .await
            }
            .await;
            let review = weak
                .update(cx, |app, cx| {
                    if app.rt.cloud.revision != revision || app.rt.cloud.copying != Some(selection)
                    {
                        return false;
                    }
                    if app.page != P::Cloud(i)
                        || !app.copying_cloud_file(&source, revision, selection)
                    {
                        app.rt.cloud.clear();
                        cx.notify();
                        return false;
                    }
                    let work = if app.cloud_game_busy(i) {
                        Err(Self::CLOUD_BUSY)
                    } else {
                        work
                    };
                    if let Ok(Some(mut review)) = work {
                        review.list_scroll = app.scroll;
                        app.rt.cloud.comparison = Some(review);
                        app.rt.cloud.copy_lifetime = None;
                        app.enter_cloud(i, cx);
                        true
                    } else {
                        app.rt.cloud.finish_restore(row, work.err().map(Err));
                        cx.notify();
                        false
                    }
                })
                .unwrap_or(false);
            if review {
                drop(source);
                cx.background_executor().timer(REVIEW_LIMIT).await;
                let _ = weak.update(cx, |app, cx| {
                    if app.rt.cloud.pending_review(revision, row) {
                        app.rt.cloud.finish_restore(row, Some(Err(EXPIRED)));
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn restore_save(&mut self, i: usize, revision: u64, row: usize, cx: &mut Cx) {
        // Only a completed comparison can provide a payload. A new owner,
        // session, snapshot or sort discards the review and changes revision.
        let s = &self.rt.cloud;
        if !s.pending_review(revision, row) {
            return;
        }
        let Some(view) = s.comparison() else { return };
        if view.identical {
            return;
        }
        let Some(p) = view.payload.as_ref() else {
            return;
        };
        let same_save = s.save_at(row).is_some_and(|f| {
            f.name == p.file.name && f.modified == p.file.modified && f.bytes == p.file.bytes
        });
        if !same_save
            || self.page != P::Cloud(i)
            || !self.cloud_valid(i)
            || self.games[i].uid != p.game
            || p.checked.elapsed() >= REVIEW_LIMIT
        {
            self.rt.cloud.finish_restore(row, Some(Err(EXPIRED)));
            cx.notify();
            return;
        }
        if self.cloud_game_busy(i) {
            self.rt
                .cloud
                .finish_restore(row, Some(Err(Self::CLOUD_BUSY)));
            cx.notify();
            return;
        }
        let Some(p) = self
            .rt
            .cloud
            .comparison
            .as_mut()
            .and_then(|v| v.payload.take())
        else {
            return;
        };
        let selection = CopyJob::Restore(row);
        self.rt.cloud.copying = Some(selection);
        cx.notify();
        let write = self.rt.background_games.begin_write();
        cx.spawn(async move |weak, cx| {
            let _write = write;
            let staged = cx
                .background_executor()
                .spawn(async move { p.candidate.prepare(&p.bytes) })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if app.rt.cloud.revision != revision || app.rt.cloud.copying != Some(selection) {
                    return;
                }
                if app.page != P::Cloud(i) || !app.cloud_valid(i) || app.games[i].uid != p.game {
                    app.rt.cloud.clear();
                } else {
                    let result = if app.cloud_game_busy(i) {
                        Err(Self::CLOUD_BUSY)
                    } else {
                        staged.and_then(restore_file::Prepared::commit)
                    };
                    app.rt.cloud.finish_restore(row, Some(result));
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(feature = "previews")]
    pub(super) fn preview_comparison(&mut self) {
        if !self
            .snapshot
            .as_deref()
            .is_some_and(|v| v.ends_with("cloud-restore"))
        {
            return;
        }
        let s = &mut self.rt.cloud;
        let Status::Ready(list) = &s.status else {
            return;
        };
        let Some((row, f)) = list
            .files
            .iter()
            .enumerate()
            .find(|(_, f)| s.can_restore(f))
        else {
            return;
        };
        let title = f.name.split('/').rev().nth(1).unwrap_or("QuickSave-3");
        let delta = if s.is_epic() { 3600 } else { -7800 };
        s.comparison = Some(Comparison {
            row,
            list_scroll: 0.,
            local_path: format!(
                r"C:\Users\Player\Saved Games\CD Projekt Red\Cyberpunk 2077\{title}\sav.dat"
            ),
            local_bytes: 2_941_018,
            local_modified: f.modified.map(|t| t.saturating_add_signed(delta)),
            identical: false,
            payload: None,
        });
        s.copying = Some(CopyJob::Compare(row));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext;
    use std::{fs, path::Path};

    fn fixture(app: &mut Launcher, cx: &mut Cx, path: &Path) -> (usize, u64, u64, usize) {
        app.preview_epic_awards(cx);
        let i = app.index("cyberpunk");
        let slot = app.rt.egs.generation;
        app.goto(P::Game(i));
        app.cloud_action(Action::Open(i), cx);
        let s = &mut app.rt.cloud;
        s.preview_epic_files();
        let data = b"verified save".to_vec();
        let Status::Ready(list) = &mut s.status else {
            panic!()
        };
        let row = list
            .files
            .iter()
            .position(|f| f.name.ends_with("/sav.dat"))
            .unwrap();
        list.files[row].bytes = Some(data.len() as u64);
        let file = s.save_at(row).unwrap().clone();
        let candidate = restore_file::inspect(path.to_owned(), &file.name, &data).unwrap();
        s.copying = Some(CopyJob::Compare(row));
        s.comparison = Some(Comparison::from_payload(
            row,
            Payload {
                game: app.games[i].uid.clone(),
                file,
                bytes: data,
                candidate,
                checked: Instant::now(),
            },
        ));
        (i, slot, s.revision, row)
    }

    #[gpui::test]
    fn steam_cloud_holds_follow_the_app_until_the_last_task_drops(cx: &mut gpui::TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            a.games[0].steam = 42;
            a.games[1].steam = 42;
            a.games[2].steam = 43;
            let first = a.hold_steam_cloud(42);
            let second = a.hold_steam_cloud(42);
            a.rt.cloud.clear();
            assert!(a.cloud_game_busy(0) && a.cloud_game_busy(1));
            assert!(!a.cloud_game_busy(2));
            drop(first);
            assert!(a.cloud_game_busy(0));
            let other = a.hold_steam_cloud(43);
            drop(second);
            assert!(!a.cloud_game_busy(0) && !a.cloud_game_busy(1));
            assert!(a.cloud_game_busy(2));
            drop(other);
            assert!(!a.cloud_game_busy(2));
        });
    }

    #[gpui::test]
    fn steam_cloud_upload_blocks_restore_even_after_staging_started(cx: &mut gpui::TestAppContext) {
        for before in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("sav.dat");
            fs::write(&path, b"local").unwrap();
            let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
            let guard = entity.update(cx, |a, cx| {
                let (i, slot, revision, row) = fixture(a, cx, &path);
                // A merged game can restore an Epic copy to the same local file.
                a.games[i].steam = 42;
                let guard = before.then(|| a.hold_steam_cloud(42));
                a.cloud_action(
                    Action::Restore {
                        slot,
                        revision,
                        row,
                    },
                    cx,
                );
                if !before {
                    assert_eq!(a.rt.cloud.copying, Some(CopyJob::Restore(row)));
                }
                guard.unwrap_or_else(|| a.hold_steam_cloud(42))
            });
            cx.run_until_parked();
            entity.update(cx, |a, _| {
                assert_eq!(a.rt.cloud.result, Some(Err(Launcher::CLOUD_BUSY)));
            });
            assert_eq!(fs::read(&path).unwrap(), b"local");
            assert_eq!(dir.path().read_dir().unwrap().count(), 1);
            drop(guard);
        }
    }

    #[gpui::test]
    fn back_returns_to_the_same_cloud_list_position_in_both_layouts(cx: &mut gpui::TestAppContext) {
        use gpui::{point, px, Modifiers};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sav.dat");
        fs::write(&path, b"local").unwrap();
        for top in [true, false] {
            let (app, ui) = cx.add_window_view(|_, cx| {
                let mut a = Launcher::new(cx.focus_handle(), Instant::now());
                a.motion = false;
                a.rt.prefs.top_nav = top;
                a
            });
            ui.simulate_resize(gpui::size(px(if top { 920. } else { 1366. }), px(720.)));
            let i = app.update(ui, |a, cx| {
                let (i, _, _, _) = fixture(a, cx, &path);
                let s = &mut a.rt.cloud;
                if let Status::Ready(list) = &mut s.status {
                    let extra = list.files[0].clone();
                    list.files.extend((0..40).map(|_| extra.clone()));
                }
                s.comparison.as_mut().unwrap().list_scroll = 456.;
                i
            });
            ui.run_until_parked();
            let (x, y) = app.read_with(ui, |a, _| {
                (
                    a.studio.inset[0] + a.studio.pad + 44.,
                    a.studio.inset[1] + 59.,
                )
            });
            ui.simulate_click(point(px(x), px(y)), Modifiers::default());
            ui.run_until_parked();
            app.read_with(ui, |a, _| {
                assert!(
                    a.page == P::Cloud(i)
                        && a.rt.cloud.comparison.is_none()
                        && a.rt.cloud.copying.is_none()
                );
                assert_eq!((a.scroll, a.target), (456., 456.));
            });
        }
        assert_eq!(fs::read(path).unwrap(), b"local");
    }

    #[gpui::test]
    fn only_a_confirmed_current_review_can_publish_once(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sav.dat");
        fs::write(&path, b"local").unwrap();
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            let (i, slot, revision, row) = fixture(a, cx, &path);
            assert!(!a.cloud_game_busy(i));
            for stale in [
                Action::Restore {
                    slot: slot.wrapping_add(1),
                    revision,
                    row,
                },
                Action::Restore {
                    slot,
                    revision: revision.wrapping_sub(1),
                    row,
                },
                Action::Restore {
                    slot,
                    revision,
                    row: row + 1,
                },
                Action::Sort(slot, revision),
                Action::Snapshot {
                    slot,
                    revision,
                    index: 1,
                },
            ] {
                a.cloud_action(stale, cx);
                assert!(a.rt.cloud.pending_review(revision, row));
            }
            let confirm = Action::Restore {
                slot,
                revision,
                row,
            };
            a.cloud_action(confirm, cx);
            a.cloud_action(confirm, cx);
            a.cloud_action(Action::Cancel(slot, revision), cx);
            assert_eq!(a.rt.cloud.copying, Some(CopyJob::Restore(row)));
        });
        cx.run_until_parked();
        entity.update(cx, |a, _| {
            let s = &a.rt.cloud;
            assert!(s.restored && s.comparison.is_none() && s.copying.is_none());
            let backup = s.result.as_ref().unwrap().as_ref().unwrap();
            assert_eq!(fs::read(dir.path().join(backup)).unwrap(), b"local");
        });
        assert_eq!(fs::read(path).unwrap(), b"verified save");
        assert_eq!(dir.path().read_dir().unwrap().count(), 2);
    }

    #[gpui::test]
    fn cancellation_expiry_and_changes_before_commit_preserve_the_original(
        cx: &mut gpui::TestAppContext,
    ) {
        for case in 0..8 {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("sav.dat");
            fs::write(&path, b"local").unwrap();
            let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
            entity.update(cx, |a, cx| {
                let (i, slot, revision, row) = fixture(a, cx, &path);
                let key = a.games[i].uid.clone();
                let action = Action::Restore {
                    slot,
                    revision,
                    row,
                };
                match case {
                    0 => a.cloud_action(Action::Cancel(slot, revision), cx),
                    1 => {
                        a.rt.cloud
                            .comparison
                            .as_mut()
                            .unwrap()
                            .payload
                            .as_mut()
                            .unwrap()
                            .checked -= REVIEW_LIMIT
                    }
                    2 => {
                        a.rt.starting.insert(key.clone());
                    }
                    3 => a.rt.profile_key = 0,
                    4 => a.rt.cloud.comparison.as_mut().unwrap().identical = true,
                    _ => {}
                }
                a.cloud_action(action, cx);
                if case >= 5 {
                    assert_eq!(a.rt.cloud.copying, Some(CopyJob::Restore(row)));
                    match case {
                        5 => a.goto(P::Game(i)),
                        6 => a.rt.profile_key = 0,
                        _ => {
                            a.rt.starting.insert(key);
                        }
                    }
                }
            });
            cx.run_until_parked();
            assert_eq!(fs::read(&path).unwrap(), b"local", "case {case}");
            assert_eq!(dir.path().read_dir().unwrap().count(), 1, "case {case}");
        }
    }

    #[test]
    fn zero_length_unconfirmed_and_non_saves_are_export_only_or_unavailable() {
        let s = State::default();
        for (name, bytes, modified) in [
            ("sav.dat", Some(0), Some(1)),
            ("test.dll", Some(1), Some(2)),
            ("slot.sav", Some(10), None),
        ] {
            assert!(!s.can_restore(&File {
                name: name.into(),
                bytes,
                modified
            }));
        }
    }
}
