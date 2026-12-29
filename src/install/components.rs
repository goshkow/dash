//! Each choice belongs to one source, account and directory. A change to an
//! existing installation is additionally bound to its transaction and inventory.
//! Never reuse a previous dialog, even if a second click opens the same game.
use super::*;
use crate::accounts::{self, epic::Library};

const STALE: &str = "Игра или аккаунт изменились. Начните установку заново";
const UNAVAILABLE: &str = "Не удалось получить состав игры из Epic Games. Повторите попытку";
const VERIFY: &str = "Сначала проверьте файлы игры в DASH";
fn ticket() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Toggle(usize),
    All(bool),
    Confirm,
    Verify,
    Retry,
    Disk,
}

pub(crate) struct Plan {
    pub ticket: u64,
    pub change: bool,
    dir: PathBuf,
    pub disk: char,
    pub free: u64,
    pub data: Option<Result<Components>>,
    i: usize,
    slot: usize,
    uid: String,
    target: Target,
    owner: u64,
    profile: u64,
    catalog: Arc<Library>,
    session: std::sync::Weak<egs_api::EpicGames>,
    task: Option<tokio::task::AbortHandle>,
    closing: bool,
    #[cfg(any(test, feature = "previews"))]
    preview: bool,
}

impl Drop for Plan {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Plan {
    pub(crate) fn needs_verification(&self) -> bool {
        self.change
            && self.dir.is_absolute()
            && matches!(self.target, Target::Epic(_))
            && matches!(self.data, Some(Err(VERIFY)))
    }

    pub(crate) fn source(&self) -> usize {
        self.slot
    }

    fn current(&self, a: &Launcher) -> bool {
        if a.popup != D::Components(self.i)
            || !a.games.get(self.i).is_some_and(|g| g.uid == self.uid)
        {
            return false;
        }
        #[cfg(any(test, feature = "previews"))]
        if self.preview {
            return true;
        }
        let g = &a.games[self.i];
        let Target::Epic(app) = &self.target else {
            return false;
        };
        if a.rt.profile_key != self.profile
            || a.rt.selected_profile_key() != self.profile
            || a.rt.preferred_owner(&self.target) != Some(self.owner)
            || a.hidden(g)
            || !g.sources.get(self.slot).is_some_and(|s| {
                s.target == self.target
                    && if self.change {
                        s.dir == self.dir
                    } else {
                        s.dir.as_os_str().is_empty()
                    }
            })
            || a.rt.installs.contains(&self.target)
        {
            return false;
        }
        let Some(link) = a.rt.all_epic().find(|e| e.generation == self.owner) else {
            return false;
        };
        let Some(now) = &link.library else {
            return false;
        };
        if link.id.is_empty()
            || link.id != self.catalog.id
            || link.id != now.id
            // provider() checked the account when we opened this request.
            // A weak identity avoids copying the SDK's UserData every frame.
            || !link.session.as_ref().is_some_and(|api| self.session.as_ptr() == Arc::as_ptr(api))
        {
            return false;
        }
        // Avoid scanning a large library on every render. A refreshed catalog
        // is fine only if it still grants exactly this build of this game.
        Arc::ptr_eq(now, &self.catalog)
            || now
                .games
                .iter()
                .find(|g| g.app == *app)
                .is_some_and(|game| {
                    self.catalog
                        .games
                        .iter()
                        .any(|g| g.app == *app && g.version == game.version)
                })
    }
}

impl Launcher {
    /// Cheap presentation check. Read the actual inventory and Epic tags
    /// on the worker only after the user opens the sheet.
    pub(crate) fn can_change_components(&self, i: usize, slot: usize) -> bool {
        self.games.get(i).is_some_and(|g| {
            !self.hidden(g)
                && g.sources.get(slot).is_some_and(|s| {
                    s.dir.is_absolute()
                        && matches!(&s.target, Target::Epic(app) if epic::supports_components(app))
                        && !self.rt.installs.contains(&s.target)
                })
        })
    }

    pub(crate) fn install_plan(&self, i: usize) -> Option<&Plan> {
        self.rt.installs.plan.as_deref().filter(|p| {
            p.i == i
                && if p.closing {
                    self.studio.shown_popup == D::Components(i)
                } else {
                    p.current(self)
                }
        })
    }

    pub(crate) fn reconcile_components(&mut self) {
        let Some(p) = self.rt.installs.plan.as_mut() else {
            return;
        };
        // Preserve the last frame for dismissal, without allowing commands
        // or a late manifest reply to change it during the transition.
        if self.popup == D::None
            && self.studio.shown_popup == D::Components(p.i)
            && self.rt.profile_key == p.profile
        {
            p.closing = true;
            if let Some(task) = p.task.take() {
                task.abort();
            }
            return;
        }
        if self
            .rt
            .installs
            .plan
            .as_ref()
            .is_some_and(|p| p.closing || !p.current(self))
        {
            self.rt.installs.plan = None;
            if matches!(self.popup, D::Components(_)) {
                self.rt.accounts.chosen = None;
                self.notice(STALE);
            }
        }
    }

    pub(super) fn prepare_components(
        &mut self,
        i: usize,
        slot: usize,
        owner: u64,
        dir: PathBuf,
        free: u64,
        cx: &mut Cx,
    ) {
        let target = self.games[i].sources[slot].target.clone();
        let (app, api) = match self.provider(&target, owner) {
            Ok(Source::Epic(app, api)) => (app, api),
            Err(message) => {
                self.rt.accounts.chosen = None;
                self.notice(message);
                return;
            }
            _ => return,
        };
        let Some(catalog) = self
            .rt
            .all_epic()
            .find(|e| e.generation == owner)
            .and_then(|e| e.library.clone())
        else {
            return;
        };
        let ticket = ticket();
        let change = self.games[i].sources[slot].dir.is_absolute();
        self.rt.installs.plan = Some(Box::new(Plan {
            ticket,
            change,
            dir: dir.clone(),
            disk: library::drive(&dir),
            free,
            data: None,
            i,
            slot,
            owner,
            target,
            session: Arc::downgrade(&api),
            task: None,
            closing: false,
            profile: self.rt.profile_key,
            uid: self.games[i].uid.clone(),
            catalog,
            #[cfg(any(test, feature = "previews"))]
            preview: false,
        }));
        self.popup = D::Components(i);
        cx.notify();
        if self.demo || cfg!(any(test, feature = "previews")) {
            return;
        }
        let Some(service) = accounts::service() else {
            self.finish_components(ticket, Err(UNAVAILABLE), cx);
            return;
        };
        let task = service.spawn(async move {
            tokio::time::timeout(Duration::from_secs(60), async {
                if change {
                    epic::installed_components(api.as_ref().clone(), &app, &dir).await
                } else {
                    epic::components(api.as_ref().clone(), &app, &dir).await
                }
            })
            .await
            .unwrap_or(Err(UNAVAILABLE))
        });
        if let Some(plan) = self.rt.installs.plan.as_mut() {
            plan.task = Some(task.abort_handle());
        }
        cx.spawn(async move |weak, cx| {
            let result = task.await.unwrap_or(Err(UNAVAILABLE));
            let _ = weak.update(cx, |a, cx| a.finish_components(ticket, result, cx));
        })
        .detach();
    }

    fn finish_components(&mut self, id: u64, result: Result<Components>, cx: &mut Cx) {
        self.reconcile_components();
        let Some(plan) = self
            .rt
            .installs
            .plan
            .as_mut()
            .filter(|p| !p.closing && p.ticket == id && p.data.is_none())
        else {
            return;
        };
        plan.task = None;
        plan.ticket = ticket();
        let result = result.and_then(|data| {
            (data.installed_bytes().is_some() == plan.change)
                .then_some(data)
                .ok_or(STALE)
        });
        let direct = !plan.change
            && result.as_ref().is_ok_and(|data| {
                data.tags().is_empty() && data.valid() && data.required() <= plan.free
            });
        plan.data = Some(result);
        let id = plan.ticket;
        if direct {
            self.components_action(id, Action::Confirm, cx);
        }
        cx.notify();
    }

    pub(crate) fn components_action(&mut self, id: u64, action: Action, cx: &mut Cx) {
        self.reconcile_components();
        let Some(p) = self
            .rt
            .installs
            .plan
            .as_deref_mut()
            .filter(|p| !p.closing && p.ticket == id)
        else {
            return;
        };
        let (i, slot, disk) = (p.i, p.slot, p.disk);
        let request = if p.change {
            Request::Components
        } else {
            Request::Install(Some(disk))
        };
        match action {
            Action::Verify => {
                if !p.needs_verification() {
                    return;
                }
                #[cfg(any(test, feature = "previews"))]
                if p.preview {
                    return;
                }
                // reconcile_components checked the ticket's source, profile,
                // session and catalog. Verify the live grant and folder too.
                let owner = p.owner;
                let source = &self.games[i].sources[slot];
                let ready = !self.rt.loading
                    && self.can_change_components(i, slot)
                    && self.repair_owner_ready(&source.target, owner)
                    && is_local_folder(&source.dir);
                let damaged = self.needs_repair(source);
                self.rt.installs.plan = None;
                self.popup = D::None;
                if !ready {
                    self.rt.accounts.chosen = None;
                    self.notice("Проверьте папку игры и подключение аккаунта Epic Games.");
                } else if damaged {
                    // A known broken copy must pass the normal repair guard.
                    // Never redirect this click to a different primary copy.
                    match self.game_access(&self.games[i]) {
                        crate::view::home::GameAccess::Repair(ticket)
                            if slot == 0 && self.current_repair(i, ticket) =>
                        {
                            self.queue_selection(i, slot, Request::Repair(ticket), None, cx);
                        }
                        _ => {
                            self.rt.accounts.chosen = None;
                            self.notice("Копия повреждена. Проверьте её через меню игры.");
                        }
                    }
                } else {
                    self.queue_source(i, slot, None, cx);
                }
            }
            Action::Retry => {
                if p.needs_verification() || !matches!(p.data, Some(Err(_))) {
                    return;
                }
                self.rt.installs.plan = None;
                self.popup = D::None;
                self.queue_selection(i, slot, request, None, cx);
            }
            Action::Disk if p.change => {
                self.rt.installs.plan = None;
                self.rt.accounts.chosen = None;
                self.popup = if self.rt.couch.active {
                    D::None
                } else {
                    D::Sources(i)
                };
            }
            Action::Disk => {
                self.rt.installs.plan = None;
                if slot != 0 {
                    library::select(&mut self.games[i], slot);
                }
                self.popup = D::InstallDisk(i);
            }
            _ => {
                let Some(Ok(data)) = &mut p.data else { return };
                match action {
                    Action::Toggle(index) if index < data.tags().len() => {
                        data.toggle(index);
                    }
                    Action::All(value) => {
                        data.all(value);
                    }
                    Action::Confirm if data.valid() && data.required() <= p.free => {
                        #[cfg(any(test, feature = "previews"))]
                        if p.preview {
                            return;
                        }
                        let selection = match data.choice() {
                            Ok(choice) => Some(choice),
                            Err(message) => {
                                p.data = Some(Err(message));
                                p.ticket = ticket();
                                cx.notify();
                                return;
                            }
                        };
                        self.popup = D::None;
                        self.queue_selection(i, slot, request, selection, cx);
                        self.reconcile_components();
                        cx.notify();
                        return;
                    }
                    _ => return,
                }
                p.ticket = ticket();
            }
        }
        cx.notify();
    }

    #[cfg(any(test, feature = "previews"))]
    pub(crate) fn preview_components(&mut self, i: usize, scene: &str) {
        let app = "ns:item:Fortnite";
        let dir = PathBuf::from(r"D:\DASH Games").join(key(&Target::Epic(app.into())));
        let verify = scene.ends_with("-verify")
            || (scene.ends_with("-changed") || scene.ends_with("-change"))
                && std::env::var("DASH_PREVIEW_CHANGE").as_deref() == Ok("verify");
        let change = verify
            || scene.ends_with("-change")
            || scene.ends_with("-changed")
            || scene.ends_with("-change-lowspace");
        let data = if verify {
            Some(Err(VERIFY))
        } else if scene.ends_with("-loading") {
            None
        } else if scene.ends_with("-error") {
            Some(Err(UNAVAILABLE))
        } else {
            let mut data = if change {
                Components::preview_installed(app, &dir)
            } else {
                Components::preview(app, &dir)
            };
            if scene.ends_with("-changed") {
                data.toggle(0);
            }
            if scene.ends_with("-partial") {
                data.all(false);
                data.toggle(0);
            }
            Some(Ok(data))
        };
        self.rt.installs.plan = Some(Box::new(Plan {
            ticket: ticket(),
            change,
            dir,
            disk: 'D',
            free: if scene.ends_with("-lowspace") {
                76 << 30
            } else {
                238 << 30
            },
            data,
            i,
            slot: 0,
            uid: self.games[i].uid.clone(),
            target: Target::Epic(app.into()),
            owner: 0,
            profile: self.rt.profile_key,
            catalog: Default::default(),
            session: Default::default(),
            task: None,
            closing: false,
            preview: true,
        }));
        self.popup = D::Components(i);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{accounts::epic::GameLicense, studio::Cmd, A};
    use egs_api::{api::types::account::UserData, EpicGames};
    use gpui::AppContext;

    const APP: &str = "ns:item:Fortnite";

    fn setup(a: &mut Launcher, root: &Path) -> PathBuf {
        let link = &mut a.rt.egs;
        link.generation = 15;
        link.id = format!("{:032x}", 15);
        let mut user = UserData::new();
        user.account_id = Some(link.id.clone());
        let mut api = EpicGames::new();
        api.set_user_details(user);
        link.session = Some(Arc::new(api));
        link.library = Some(Arc::new(Library {
            id: link.id.clone(),
            games: vec![GameLicense {
                app: APP.into(),
                version: "v1".into(),
                ..Default::default()
            }],
            ..Default::default()
        }));
        a.rt.profile_key = a.rt.selected_profile_key();
        a.rt.prefs
            .install_folders
            .insert(library::drive(root), root.into());
        let target = Target::Epic(APP.into());
        a.games[0].sources = vec![Launch {
            target: target.clone(),
            dir: PathBuf::new(),
            bytes: 0,
        }];
        library::select(&mut a.games[0], 0);
        // Keep queued transfers in memory, without ever starting a worker.
        a.rt.prefs.pause_while_playing = true;
        a.rt.playing.insert("other-game".into());
        root.join(key(&target))
    }

    fn command(a: &mut Launcher, id: u64, action: Action, cx: &mut Cx) {
        a.act(A::Ui(Cmd::Components(id, action)), cx)
    }

    #[gpui::test]
    fn epic_launch_requires_current_owner_catalog_and_sdk_session(cx: &mut gpui::TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            setup(a, temp.path());
            let target = Target::Epic(APP.into());
            let session = a.epic_game_session(&target, Some(15), None).unwrap();
            let still_ready = |a: &Launcher| {
                a.epic_game_session(&target, Some(15), Some(&session))
                    .is_ok()
            };
            assert!(still_ready(a));
            assert!(a.epic_game_session(&target, None, None).is_err());
            assert!(a.epic_game_session(&target, Some(16), None).is_err());

            let original = a.rt.egs.library.clone().unwrap();
            // Deliberately leave the owners index intact through these changes.
            Arc::make_mut(a.rt.egs.library.as_mut().unwrap()).id = format!("{:032x}", 16);
            assert!(!still_ready(a));
            a.rt.egs.library = Some(original.clone());
            Arc::make_mut(a.rt.egs.library.as_mut().unwrap())
                .games
                .clear();
            assert!(!still_ready(a));
            a.rt.egs.library = Some(original);
            assert!(still_ready(a));
            a.rt.egs.session = Some(Arc::new(session.as_ref().clone()));
            assert!(!still_ready(a));
            assert!(a.epic_game_session(&target, Some(15), None).is_ok());
            let mut other = session.as_ref().clone();
            let mut user = other.user_details();
            user.account_id = Some(format!("{:032x}", 16));
            other.set_user_details(user);
            a.rt.egs.session = Some(Arc::new(other));
            assert!(a.epic_game_session(&target, Some(15), None).is_err());
        });
    }

    #[gpui::test]
    fn epic_component_verification_requires_a_current_ticket_and_the_exact_error(
        cx: &mut gpui::TestAppContext,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let dir = setup(a, temp.path());
            fs::create_dir_all(&dir).unwrap();
            a.rt.loading = false;
            a.games[0].sources[0].dir = dir.clone();
            let primary = Target::Steam(42);
            a.games[0].sources.insert(
                0,
                Launch {
                    target: primary.clone(),
                    dir: temp.path().join("other"),
                    bytes: 42,
                },
            );
            let open = |a: &mut Launcher, cx: &mut Cx, message: &'static str| {
                a.prepare_components(0, 1, 15, dir.clone(), 1 << 30, cx);
                let ticket = a.install_plan(0).unwrap().ticket;
                a.finish_components(ticket, Err(message), cx);
                a.install_plan(0).unwrap().ticket
            };
            let offline = open(a, cx, UNAVAILABLE);
            command(a, offline, Action::Verify, cx);
            assert_eq!(a.install_plan(0).unwrap().ticket, offline);
            let stale = open(a, cx, VERIFY);
            let live = open(a, cx, VERIFY);
            command(a, stale, Action::Verify, cx);
            command(a, live, Action::Retry, cx);
            assert_eq!(a.install_plan(0).unwrap().ticket, live);
            assert!(a.rt.installs.jobs.is_empty());
            command(a, live, Action::Verify, cx);
            command(a, live, Action::Verify, cx);
            assert_eq!(a.rt.installs.jobs.len(), 1);
            let job = &a.rt.installs.jobs[0];
            assert_eq!(job.dir, dir);
            assert_eq!(job.owner, 15);
            assert_eq!(job.row.target, Target::Epic(APP.into()));
            assert_eq!(a.games[0].sources[0].target, primary);
            assert!(!a.rt.installs.running);
        });
    }

    #[gpui::test]
    fn epic_component_verification_rejects_replaced_sources_and_revoked_licenses(
        cx: &mut gpui::TestAppContext,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let dir = setup(a, temp.path());
            fs::create_dir_all(&dir).unwrap();
            a.rt.loading = false;
            for change in 0..3 {
                a.games[0].sources[0].dir = dir.clone();
                a.prepare_components(0, 0, 15, dir.clone(), 1 << 30, cx);
                let ticket = a.install_plan(0).unwrap().ticket;
                a.finish_components(ticket, Err(VERIFY), cx);
                let live = a.install_plan(0).unwrap().ticket;
                match change {
                    0 => a.games[0].sources[0].dir = temp.path().join("replacement"),
                    1 => a.rt.egs.busy = true,
                    _ => Arc::make_mut(a.rt.egs.library.as_mut().unwrap())
                        .games
                        .clear(),
                }
                command(a, live, Action::Verify, cx);
                assert!(a.rt.installs.jobs.is_empty());
                a.rt.egs.busy = false;
                a.popup = D::None;
            }
        });
    }

    #[gpui::test]
    fn change_installed_epic_components_requires_current_copy_delta_and_confirmation(
        cx: &mut gpui::TestAppContext,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let dir = setup(a, temp.path());
            let mut data = Components::tiny_installed(APP, &dir);
            a.games[0].sources[0].dir = dir.clone();
            a.games[0].sources[0].bytes = data.base();
            library::select(&mut a.games[0], 0);
            let start = |a: &mut Launcher, cx: &mut Cx| {
                a.popup = D::Sources(0);
                a.act(A::Ui(Cmd::ManageComponents(0, 0)), cx);
                let p = a.install_plan(0).expect("component editor");
                assert!(p.change);
                p.ticket
            };
            let first = start(a, cx);
            a.games[0].sources[0].dir = temp.path().join("moved");
            a.finish_components(first, Ok(data), cx);
            assert!(a.install_plan(0).is_none());
            assert!(a.rt.installs.jobs.is_empty());
            a.games[0].sources[0].dir = dir.clone();
            let second = start(a, cx);
            a.finish_components(second, Err("offline"), cx);
            let failed = a.install_plan(0).unwrap().ticket;
            command(a, failed, Action::Retry, cx);
            let retry = a.install_plan(0).unwrap().ticket;
            assert_ne!(retry, failed);
            data = Components::tiny_installed(APP, &dir);
            data.toggle(0);
            let delta = data.required();
            let total = data.bytes();
            assert!(0 < delta && delta < total);
            data.toggle(0);
            a.finish_components(retry, Ok(data), cx);
            let id = a.install_plan(0).unwrap().ticket;
            command(a, id, Action::Confirm, cx);
            assert!(a.rt.installs.jobs.is_empty());
            command(a, id, Action::Toggle(0), cx);
            let id = a.install_plan(0).unwrap().ticket;
            a.rt.installs.plan.as_mut().unwrap().free = delta - 1;
            command(a, id, Action::Confirm, cx);
            assert!(a.rt.installs.jobs.is_empty());
            a.rt.installs.plan.as_mut().unwrap().free = delta;
            command(a, id, Action::Confirm, cx);
            command(a, id, Action::Confirm, cx);
            assert_eq!(a.rt.installs.jobs.len(), 1);
            let job = &a.rt.installs.jobs[0];
            assert_eq!(job.dir, dir);
            assert_eq!(job.owner, 15);
            assert_eq!(job.row.total, total);
            assert!(!job.resume);
            assert!(!dir.exists());
        });
    }

    #[gpui::test]
    fn fresh_epic_requires_current_selection_and_space_before_queueing(
        cx: &mut gpui::TestAppContext,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let dir = setup(a, temp.path());
            let disk = library::drive(&dir);
            a.begin_install(0, Some(disk), cx);
            let first = a.install_plan(0).unwrap().ticket;
            assert!(a.rt.installs.jobs.is_empty());
            a.finish_components(first, Err("offline"), cx);
            let failed = a.install_plan(0).unwrap().ticket;
            command(a, failed, Action::Retry, cx);
            let loading = a.install_plan(0).unwrap().ticket;
            assert_ne!(loading, failed);
            a.finish_components(first, Err("late"), cx);
            assert!(a.install_plan(0).unwrap().data.is_none());
            let data = Components::tiny(APP, &dir);
            let base = data.base();
            a.rt.installs.plan.as_mut().unwrap().free = base;
            a.finish_components(loading, Ok(data), cx);
            let full = a.install_plan(0).unwrap().ticket;
            command(a, full, Action::Confirm, cx);
            assert!(a.rt.installs.jobs.is_empty());
            command(a, full, Action::All(false), cx);
            command(a, full, Action::Confirm, cx);
            assert!(a.rt.installs.jobs.is_empty());
            let ready = a.install_plan(0).unwrap().ticket;
            command(a, ready, Action::Confirm, cx);
            command(a, ready, Action::Confirm, cx);
            assert!(a.popup == D::None && !a.rt.installs.running);
            assert_eq!(a.rt.installs.jobs.len(), 1);
            let job = &a.rt.installs.jobs[0];
            assert_eq!(job.owner, 15);
            assert_eq!(job.dir, dir);
            assert_eq!(job.row.total, base);
            assert!(!dir.exists());
        });
    }

    #[gpui::test]
    fn dismiss_and_changes_of_account_build_or_source_reject_late_components(
        cx: &mut gpui::TestAppContext,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let dir = setup(a, temp.path());
            let disk = library::drive(&dir);
            for change in 0..4 {
                a.begin_install(0, Some(disk), cx);
                let id = a.install_plan(0).unwrap().ticket;
                let initial = a.rt.egs.library.clone();
                match change {
                    0 => {
                        a.studio.shown_popup = a.popup;
                        a.act(A::Dismiss, cx);
                    }
                    1 => a.rt.egs.generation += 1,
                    2 => {
                        Arc::make_mut(a.rt.egs.library.as_mut().unwrap()).games[0].version =
                            "v2".into()
                    }
                    _ => a.games[0].sources[0].dir = dir.clone(),
                }
                a.finish_components(id, Ok(Components::tiny(APP, &dir)), cx);
                command(a, id, Action::Confirm, cx);
                if change == 0 {
                    assert!(a.install_plan(0).unwrap().data.is_none());
                    a.studio.shown_popup = D::None;
                    a.reconcile_components();
                }
                assert!(a.rt.installs.plan.is_none());
                assert!(a.rt.installs.jobs.is_empty());
                a.popup = D::None;
                a.rt.egs.generation = 15;
                a.rt.egs.library = initial;
                a.games[0].sources[0].dir.clear();
            }
        });
    }
}
