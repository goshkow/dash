//! Read-only cloud browsers share the same picker, listing and copy transaction.
//! Remote filenames are opaque labels. Export never replaces a local file.
//! A restore requires a separate picker, comparison and explicit confirmation.
mod restore;
mod restore_file;
pub use restore::Comparison;
mod archive;
mod epic;
mod epic_api;
mod epic_save;
use crate::{
    accounts,
    model::{Store, Target},
    Cx, Launcher, P,
};
use dash_cm::cloud::{Cloud, File, Listing, Quota};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub enum Action {
    Open(usize),
    Pick(u64),
    Select(u32, u64),
    SelectEpic(u64, u64),
    Snapshot {
        slot: u64,
        revision: u64,
        index: usize,
    },
    Refresh(u64),
    Sort(u64, u64),
    Cancel(u64, u64),
    SaveArchive(u64, u64),
    Compare {
        slot: u64,
        revision: u64,
        row: usize,
    },
    Restore {
        slot: u64,
        revision: u64,
        row: usize,
    },
    Save {
        slot: u64,
        revision: u64,
        row: usize,
    },
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Owner {
    profile: u64,
    steam: u64,
    slot: u64,
    app: u32,
}

pub struct Contents {
    pub files: Vec<File>,
    pub quota: Option<Quota>,
}

#[derive(Default)]
pub enum Status {
    Loading,
    Ready(Contents),
    #[default]
    Unavailable,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyJob {
    File(usize),
    Compare(usize),
    Restore(usize),
    Archive,
}

#[derive(Default)]
pub struct State {
    owner: Option<Owner>,
    picking: u32,
    remote: Option<Cloud>,
    epic: Option<epic::Source>,
    list_lifetime: Option<tokio::sync::oneshot::Sender<()>>,
    pub revision: u64,
    pub copying: Option<CopyJob>,
    comparison: Option<Comparison>,
    pub restored: bool,
    pub archive_done: usize,
    archive_bytes: Option<u64>,
    // Dropping the cloud view also stops a pending transfer.
    copy_lifetime: Option<tokio::sync::oneshot::Sender<()>>,
    pub result: Option<Result<String, &'static str>>,
    pub result_row: Option<usize>,
    pub status: Status,
    pub by_size: bool,
    pub bytes: Option<u64>,
}
const MAX_ARCHIVE_FILES: usize = 512;
const MAX_ARCHIVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_COPY_SIZE: u64 = 128 * 1024 * 1024;
const FOLDER_ERROR: &str = "Выберите папку на локальном диске без перенаправлений";
const SAVE_ERROR: &str = "Не удалось записать копию. Проверьте доступ и место на диске";

pub(crate) fn can_copy(file: &dash_cm::cloud::File) -> bool {
    file.bytes.is_some_and(|n| n <= MAX_COPY_SIZE)
        && file.modified.is_some_and(|t| t > 0)
        && !file.name.is_empty()
}

// Keep even partially written data out of existing saves. A modified folder
// choice or a collision with an existing file never grants overwrite rights.
struct PreparedCopy {
    temp: archive::PendingFile,
    name: String,
}

fn prepare_copy(
    folder: &std::path::Path,
    app: Option<u32>,
    stamp: u64,
    bytes: &[u8],
) -> Result<PreparedCopy, &'static str> {
    use std::io::Write;
    if bytes.len() as u64 > MAX_COPY_SIZE || app == Some(0) {
        return Err(SAVE_ERROR);
    }
    let mut temp = archive::PendingFile::create(folder)?;
    temp.write_all(bytes).map_err(|_| SAVE_ERROR)?;
    temp.prepare(app, stamp, false)
}

#[derive(Clone)]
enum Download {
    Steam(Owner, Cloud),
    Epic(Arc<epic::Archive>),
}
impl Download {
    async fn read_one(
        self,
        file: File,
        mut cancelled: tokio::sync::oneshot::Receiver<()>,
    ) -> Result<(File, Vec<u8>, tokio::sync::oneshot::Receiver<()>), &'static str> {
        let data = tokio::select! {
            biased;
            _ = &mut cancelled => Err("Скачивание отменено"),
            result = tokio::time::timeout(std::time::Duration::from_secs(180), self.read(&file)) =>
                result.unwrap_or(Err("Время загрузки истекло. Обновите список и попробуйте снова")),
        }?;
        if file.bytes != Some(data.len() as u64) {
            return Err("Размер файла изменился. Обновите список");
        }
        Ok((file, data, cancelled))
    }

    async fn read(&self, file: &File) -> Result<Vec<u8>, &'static str> {
        match self {
            Self::Epic(archive) => archive
                .download(file)
                .await
                .ok_or("Копия Epic недоступна. Обновите список и повторите попытку"),
            Self::Steam(owner, client) => {
                let plan = client
                    .download(owner.steam, owner.app, file)
                    .await
                    .map_err(|e| match e {
                        dash_cm::cloud::Failure::Disconnected => "Соединение со Steam прервано",
                        dash_cm::cloud::Failure::Rejected(_) => {
                            "Steam не разрешил скачать этот файл"
                        }
                        dash_cm::cloud::Failure::Unconfirmed => {
                            "Копия недоступна или файл изменился. Обновите список"
                        }
                    })?;
                crate::cloud_copy::fetch(plan).await
            }
        }
    }
}

impl PreparedCopy {
    // All network traffic, writes and flushing finish before the UI rechecks
    // the selected account. Cancellation drops the temp file without a rename.
    fn commit(self) -> Result<String, &'static str> {
        self.temp.publish(&self.name)?;
        Ok(self.name)
    }
}

impl State {
    pub fn clear(&mut self) {
        *self = Self {
            revision: self.revision.wrapping_add(1),
            ..Default::default()
        };
    }
    pub fn app(&self) -> u32 {
        self.owner.map_or(self.picking, |o| o.app)
    }
    pub fn can_export(&self, file: &File) -> bool {
        can_copy(file)
            && !self
                .epic
                .as_ref()
                .and_then(|e| e.archive.as_ref())
                .is_some_and(|a| a.missing(file))
    }
    pub fn archive_size(&self) -> Option<u64> {
        matches!(self.status, Status::Ready(_))
            .then_some(self.archive_bytes)
            .flatten()
    }

    fn measure_archive(&self, data: &Contents) -> Option<u64> {
        if !(2..=MAX_ARCHIVE_FILES).contains(&data.files.len()) {
            return None;
        }
        let mut names = std::collections::HashSet::with_capacity(data.files.len());
        data.files.iter().try_fold(0_u64, |sum, file| {
            if !self.can_export(file)
                || !names.insert(&file.name)
                || file.name.len() > 4096
                || file.name.trim().is_empty()
                || file.name.chars().any(char::is_control)
            {
                return None;
            }
            sum.checked_add(file.bytes?)
                .filter(|bytes| *bytes <= MAX_ARCHIVE_BYTES)
        })
    }

    pub fn is_epic(&self) -> bool {
        self.epic.is_some()
    }
    pub fn invalidate(&mut self, slot: u64) {
        if self.owner.is_some_and(|o| o.slot == slot)
            || self.epic.as_ref().is_some_and(|o| o.slot == slot)
        {
            let id = self.app();
            self.clear();
            self.picking = id;
        }
    }
    fn matches(&self, who: Owner, remote: Option<&Cloud>, revision: u64) -> bool {
        self.owner == Some(who)
            && self.revision == revision
            && match (self.remote.as_ref(), remote) {
                (Some(a), Some(b)) => a.same_session(b),
                (None, None) => true,
                _ => false,
            }
    }
    fn finish(&mut self, data: Option<Listing>) {
        self.status = Status::Unavailable;
        self.bytes = None;
        let Some(list) = data.filter(|v| {
            self.owner
                .is_some_and(|o| v.owner == o.steam && v.appid == o.app)
        }) else {
            return;
        };
        self.install(Contents {
            files: list.files,
            quota: list.quota,
        });
    }
    fn install(&mut self, list: Contents) {
        self.bytes = list.quota.and_then(|q| q.used_bytes).or_else(|| {
            list.files
                .iter()
                .try_fold(0u64, |sum, file| sum.checked_add(file.bytes?))
        });
        self.archive_bytes = self.measure_archive(&list);
        self.status = Status::Ready(list);
        self.sort();
    }
    fn sort(&mut self) {
        if let Status::Ready(list) = &mut self.status {
            list.files.sort_by(|a, b| {
                let field = if self.by_size {
                    b.bytes.cmp(&a.bytes)
                } else {
                    b.modified.cmp(&a.modified)
                };
                field.then_with(|| a.name.cmp(&b.name))
            });
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Ready,
    Waiting,
    Login,
}
impl Access {
    fn for_user(account: &accounts::Steam) -> Self {
        let has_cloud = account.cloud.is_some();
        #[cfg(any(test, feature = "previews"))]
        let has_cloud = has_cloud || account.sample_cloud;
        if account.connected() && has_cloud {
            Self::Ready
        } else if account.busy || account.session.is_some() {
            Self::Waiting
        } else {
            Self::Login
        }
    }
}
impl Launcher {
    fn cloud_owner(&self, i: usize, slot: Option<u64>) -> Option<(Owner, &accounts::Steam)> {
        let game = self.games.get(i)?;
        if !game.owned
            || game.steam == 0
            || !self.visible(game)
            || self.rt.profile_key == 0
            || self.rt.profile_key != self.rt.selected_profile_key()
        {
            return None;
        }
        let key = Target::Steam(game.steam);
        let owners = self.rt.owners(&key);
        let slot = slot.or_else(|| self.rt.preferred_owner(&key))?;
        if !owners.contains(&slot) {
            return None;
        }
        let user = self.rt.all_steam().find(|s| {
            s.generation == slot
                && !s.licenses_changing
                && s.games
                    .as_deref()
                    .is_some_and(|games| games.iter().any(|g| g.appid == game.steam))
        })?;
        Some((
            Owner {
                profile: self.rt.profile_key,
                steam: user.id?,
                slot,
                app: game.steam,
            },
            user,
        ))
    }
    pub fn cloud_available(&self, i: usize) -> bool {
        self.games.get(i).is_some_and(|g| {
            g.owned
                && self.visible(g)
                && ((g.steam > 0 && !self.rt.owners(&Target::Steam(g.steam)).is_empty())
                    || self.epic_player_source(i, None).is_some())
        })
    }
    pub(crate) fn reconcile_cloud_owner(&mut self, i: usize) {
        if let Some(source) = &self.rt.cloud.epic {
            if self.cloud_epic_player(i).is_none() {
                self.rt.cloud.invalidate(source.slot);
                self.scroll = 0.;
                self.target = 0.;
            }
        } else if let Some(owner) = self.rt.cloud.owner {
            if !self.cloud_valid(i) {
                self.rt.cloud.invalidate(owner.slot);
                self.scroll = 0.;
                self.target = 0.;
            }
        }
    }
    pub fn cloud_options(&self, i: usize) -> Vec<(u64, String, Access, Store)> {
        let Some(g) = self.games.get(i) else {
            return vec![];
        };
        let id = g.steam;
        let steam = if id != 0 {
            self.rt.owners(&Target::Steam(id))
        } else {
            vec![]
        };
        steam
            .into_iter()
            .filter_map(|slot| {
                let (who, account) = self.cloud_owner(i, Some(slot))?;
                Some((
                    who.slot,
                    format!(
                        "{}  ·  {:04}",
                        if account.name.trim().is_empty() {
                            "Steam"
                        } else {
                            &account.name
                        },
                        who.steam % 10000
                    ),
                    Access::for_user(account),
                    Store::Steam,
                ))
            })
            .chain(self.cloud_epic_options(i))
            .collect()
    }
    fn pick_cloud_player(&mut self, i: usize, cx: &mut Cx) {
        self.rt.cloud.clear();
        self.rt.cloud.picking = self.games[i].steam;
        self.goto(P::Cloud(i));
        self.scroll = 0.;
        self.target = 0.;
        cx.notify();
    }
    pub fn cloud_player(&self, i: usize) -> Option<(u64, String, bool)> {
        if self.rt.cloud.epic.is_some() {
            let (slot, name) = self.cloud_epic_player(i)?;
            return Some((slot, name, self.cloud_options(i).len() > 1));
        }
        let owner = self.rt.cloud.owner?;
        let (who, account) = self.cloud_owner(i, Some(owner.slot))?;
        if who != owner {
            return None;
        }
        let name = if account.name.trim().is_empty() {
            format!("Steam · {:04}", who.steam % 10000)
        } else {
            account.name.clone()
        };
        Some((who.slot, name, self.cloud_options(i).len() > 1))
    }
    pub fn cloud_valid(&self, i: usize) -> bool {
        let s = &self.rt.cloud;
        if s.epic.is_some() {
            return self.cloud_epic_player(i).is_some();
        }
        s.owner
            .and_then(|o| self.cloud_owner(i, Some(o.slot)))
            .is_some_and(|(o, u)| u.connected() && s.matches(o, u.cloud.as_ref(), s.revision))
    }
    fn copying_cloud_file(&self, source: &Download, revision: u64, selection: CopyJob) -> bool {
        let s = &self.rt.cloud;
        matches!(self.page,P::Cloud(i) if self.cloud_valid(i))
            && s.revision == revision
            && s.copying == Some(selection)
            && match source {
                Download::Steam(owner, remote) => s.matches(*owner, Some(remote), revision),
                Download::Epic(archive) => s
                    .epic
                    .as_ref()
                    .and_then(|e| e.archive.as_ref())
                    .is_some_and(|v| Arc::ptr_eq(v, archive)),
            }
    }

    fn copy_cloud_file(&mut self, i: usize, revision: u64, selection: CopyJob, cx: &mut Cx) {
        let s = &self.rt.cloud;
        if s.revision != revision || s.copying.is_some() || !self.cloud_valid(i) {
            return;
        }
        let Status::Ready(list) = &s.status else {
            return;
        };
        let Some((source, id)) = s.download_source() else {
            return;
        };
        let files = match selection {
            CopyJob::File(row) => {
                let Some(file) = list.files.get(row).filter(|f| s.can_export(f)).cloned() else {
                    return;
                };
                vec![file]
            }
            CopyJob::Archive if s.archive_size().is_some() => list.files.clone(),
            _ => return,
        };
        let title = self.games[i].title.clone();
        // Give each transfer a distinct generation, even for retries of the same row.
        let revision = revision.wrapping_add(1);
        self.rt.cloud.revision = revision;
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(
                match selection {
                    CopyJob::File(_) => "Сохранить копию в эту папку",
                    CopyJob::Archive => "Сохранить ZIP в эту папку",
                    _ => return,
                }
                .into(),
            ),
        });
        let (lifetime, cancelled) = tokio::sync::oneshot::channel();
        self.rt.cloud.copy_lifetime = Some(lifetime);
        self.rt.cloud.copying = Some(selection);
        self.rt.cloud.archive_done = 0;
        self.rt.cloud.restored = false;
        self.rt.cloud.result = None;
        self.rt.cloud.result_row = None;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let work: Result<Option<PreparedCopy>, &'static str> =
                async {
                    let folder = match picker.await {
                        Ok(Ok(None)) => return Ok(None),
                        Ok(Ok(Some(mut paths))) if paths.len() == 1 => {
                            paths.pop().ok_or(FOLDER_ERROR)?
                        }
                        _ => return Err(FOLDER_ERROR),
                    };
                    let checked =
                        cx.background_executor()
                            .spawn(async move {
                                crate::install::is_local_folder(&folder).then_some(folder)
                            })
                            .await
                            .ok_or(FOLDER_ERROR)?;
                    let service = accounts::service().ok_or("Облачный сервис недоступен")?;
                    let mut cancelled = cancelled;
                    let mut writer = None;
                    // Keep one payload in memory. Cancellation drops the uncommitted
                    // archive, including any files completed in previous iterations.
                    for (n, file) in files.into_iter().enumerate() {
                        let active = weak
                            .update(cx, |app, cx| {
                                if !app.copying_cloud_file(&source, revision, selection) {
                                    return false;
                                }
                                app.rt.cloud.archive_done = n;
                                cx.notify();
                                true
                            })
                            .unwrap_or(false);
                        if !active {
                            return Ok(None);
                        }
                        if selection == CopyJob::Archive && writer.is_none() {
                            let folder = checked.clone();
                            let game = title.clone();
                            writer = Some(
                                cx.background_executor()
                                    .spawn(async move {
                                        archive::ArchiveWriter::new(
                                            &folder,
                                            id,
                                            &game,
                                            crate::library::now(),
                                        )
                                    })
                                    .await?,
                            );
                        }
                        let (file, data, rx) = service
                            .spawn(source.clone().read_one(file, cancelled))
                            .await
                            .map_err(|_| "Не удалось получить копию из облака")??;
                        cancelled = rx;
                        if !weak
                            .update(cx, |app, _| {
                                app.copying_cloud_file(&source, revision, selection)
                            })
                            .unwrap_or(false)
                        {
                            return Ok(None);
                        }
                        let Some(mut out) = writer else {
                            let stamp = file.modified.ok_or(SAVE_ERROR)?;
                            return cx.background_executor().spawn(async move {
                            prepare_copy(&checked, id, stamp, &data).map(Some)
                        }).await;
                        };
                        writer = Some(
                            cx.background_executor()
                                .spawn(async move {
                                    out.append(&file, &data)?;
                                    Ok::<_, &'static str>(out)
                                })
                                .await?,
                        );
                    }
                    let writer = writer.ok_or(SAVE_ERROR)?;
                    cx.background_executor()
                        .spawn(async move { writer.finish().map(Some) })
                        .await
                }
                .await;
            let _ = weak.update(cx, |app, cx| {
                if app.copying_cloud_file(&source, revision, selection) {
                    app.rt.cloud.copying = None;
                    app.rt.cloud.copy_lifetime = None;
                    app.rt.cloud.result = work
                        .transpose()
                        .map(|prepared| prepared.and_then(PreparedCopy::commit));
                    app.rt.cloud.result_row = match selection {
                        CopyJob::File(row) if app.rt.cloud.result.is_some() => Some(row),
                        _ => None,
                    };
                    cx.notify();
                } else if app.rt.cloud.revision == revision
                    && app.rt.cloud.copying == Some(selection)
                {
                    if let P::Cloud(i) = app.page {
                        app.reconcile_cloud_owner(i);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn enter_cloud(&mut self, i: usize, cx: &mut Cx) {
        if self.page != P::Cloud(i) {
            self.history.retain(|(p, _, _)| !matches!(p, P::Cloud(_)));
            self.goto(P::Cloud(i));
        }
        self.scroll = 0.;
        self.target = 0.;
        cx.notify();
    }
    pub fn cloud_action(&mut self, action: Action, cx: &mut Cx) {
        if let P::Cloud(i) = self.page {
            self.reconcile_cloud_owner(i);
        }
        let (i, slot) = match (self.page, action) {
            (P::Game(i), Action::Open(j))
                if i == j && self.cloud_available(i) && !self.on_store_product(i) =>
            {
                let choices = self.cloud_options(i);
                match choices.as_slice() {
                    [(slot, _, Access::Ready, Store::Epic)]
                        if self
                            .epic_player_source(i, Some(*slot))
                            .is_some_and(|(_, app)| {
                                let key = Target::Epic(app.to_owned());
                                self.rt.owners(&key).len() == 1
                                    && self.rt.preferred_owner(&key) == Some(*slot)
                            }) =>
                    {
                        self.open_epic_cloud(i, *slot, cx);
                        return;
                    }
                    [(slot, _, Access::Ready, Store::Steam)]
                        if self.rt.owners(&Target::Steam(self.games[i].steam)).len() == 1
                            && self
                                .cloud_owner(i, None)
                                .is_some_and(|(o, _)| o.slot == *slot) =>
                    {
                        (i, Some(*slot))
                    }
                    _ => {
                        self.pick_cloud_player(i, cx);
                        return;
                    }
                }
            }
            (P::Cloud(i), Action::SelectEpic(revision, slot))
                if self.rt.cloud.revision == revision
                    && self.rt.cloud.owner.is_none()
                    && self.rt.cloud.epic.is_none() =>
            {
                self.open_epic_cloud(i, slot, cx);
                return;
            }
            (P::Cloud(i), Action::Select(id, slot))
                if self.rt.cloud.picking == id
                    && self.rt.cloud.owner.is_none()
                    && self.rt.cloud.epic.is_none()
                    && self.games.get(i).is_some_and(|g| g.steam == id && id != 0) =>
            {
                (i, Some(slot))
            }
            (P::Cloud(i), cmd) => {
                let Some((current, _, many)) = self.cloud_player(i) else {
                    return;
                };
                if matches!(self.rt.cloud.copying, Some(CopyJob::Restore(_))) {
                    return;
                }
                match cmd {
                    Action::Compare {
                        slot,
                        revision,
                        row,
                    } if slot == current => {
                        self.compare_save(i, revision, row, cx);
                        return;
                    }
                    Action::Restore {
                        slot,
                        revision,
                        row,
                    } if slot == current => {
                        self.restore_save(i, revision, row, cx);
                        return;
                    }
                    Action::Pick(slot) if slot == current && many => {
                        self.pick_cloud_player(i, cx);
                        return;
                    }
                    Action::Snapshot {
                        slot,
                        revision,
                        index,
                    } if slot == current
                        && self.rt.cloud.revision == revision
                        && self.rt.cloud.copying.is_none()
                        && self.rt.cloud.is_epic() =>
                    {
                        self.select_epic_snapshot(i, index, cx);
                        return;
                    }
                    Action::Save {
                        slot,
                        revision,
                        row,
                    } if slot == current => {
                        self.copy_cloud_file(i, revision, CopyJob::File(row), cx);
                        return;
                    }
                    Action::SaveArchive(slot, revision) if slot == current => {
                        self.copy_cloud_file(i, revision, CopyJob::Archive, cx);
                        return;
                    }
                    Action::Cancel(slot, revision)
                        if slot == current
                            && self.rt.cloud.revision == revision
                            && self.rt.cloud.copying.is_some() =>
                    {
                        let s = &mut self.rt.cloud;
                        s.revision = s.revision.wrapping_add(1);
                        s.copy_lifetime = None;
                        if let Some(review) = s.comparison.take() {
                            self.scroll = review.list_scroll;
                            self.target = self.scroll;
                        }
                        s.copying = None;
                        s.result_row = None;
                        s.result = None;
                        cx.notify();
                        return;
                    }
                    Action::Refresh(_) | Action::Sort(..) if self.rt.cloud.copying.is_some() => {
                        return
                    }
                    Action::Refresh(slot) if slot == current => {
                        if self.cloud_valid(i) && matches!(self.rt.cloud.status, Status::Loading) {
                            return;
                        }
                        if self.rt.cloud.is_epic() {
                            self.open_epic_cloud(i, slot, cx);
                            return;
                        }
                        (i, Some(slot))
                    }
                    Action::Sort(slot, revision)
                        if slot == current
                            && self.cloud_valid(i)
                            && self.rt.cloud.revision == revision
                            && matches!(self.rt.cloud.status, Status::Ready(_)) =>
                    {
                        self.rt.cloud.revision = self.rt.cloud.revision.wrapping_add(1);
                        self.rt.cloud.result_row = None;
                        self.rt.cloud.by_size = !self.rt.cloud.by_size;
                        self.rt.cloud.sort();
                        self.scroll = 0.;
                        self.target = 0.;
                        cx.notify();
                        return;
                    }
                    _ => return,
                }
            }
            _ => return,
        };
        let Some((owner, user)) = self.cloud_owner(i, slot) else {
            return;
        };
        match Access::for_user(user) {
            Access::Waiting => return,
            Access::Login => {
                self.activate_account(owner.slot, cx);
                return;
            }
            Access::Ready => {}
        }
        let remote = user.cloud.clone();
        let revision = self.rt.cloud.revision.wrapping_add(1);
        self.rt.cloud = State {
            owner: Some(owner),
            remote: remote.clone(),
            revision,
            ..Default::default()
        };
        self.enter_cloud(i, cx);
        let Some(remote) = remote else { return };
        let Some(service) = accounts::service() else {
            return;
        };
        self.rt.cloud.status = Status::Loading;
        let client = remote.clone();
        let job = service.spawn(async move { client.list(owner.steam, owner.app).await });
        cx.spawn(async move |weak, cx| {
            let data = job.await.ok().and_then(Result::ok);
            let _ = weak.update(cx, |app, cx| {
                let P::Cloud(index) = app.page else { return };
                if !app.rt.cloud.matches(owner, Some(&remote), revision) || !app.cloud_valid(index)
                {
                    return;
                }
                app.rt.cloud.finish(data);
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(feature = "previews")]
impl Launcher {
    pub(crate) fn preview_cloud(&mut self, cx: &mut Cx) {
        use dash_cm::cloud::{File, Quota};
        let i = self.index("cyberpunk");
        if self
            .snapshot
            .as_deref()
            .is_some_and(|s| s.contains("epic-cloud") || s == "mixed-cloud")
        {
            self.preview_epic_awards(cx);
            if self.snapshot.as_deref() == Some("mixed-cloud") {
                let source = self.games[i].sources[0].clone();
                self.games[i].steam = 1091500;
                self.sample_players(i, false, cx);
                self.games[i].sources.push(source);
                self.rt.accounts.invalidate_owners();
                self.goto(P::Game(i));
                self.pick_cloud_player(i, cx);
                return;
            }
            self.goto(P::Game(i));
            self.open_epic_cloud(i, self.rt.egs.generation, cx);
            self.preview_comparison();
            if self.snapshot.as_deref() == Some("compact-epic-cloud") {
                self.select_epic_snapshot(i, 1, cx);
            }
            return;
        }
        self.sample_players(i, true, cx);
        self.goto(P::Game(i));
        if self.snapshot.as_ref().is_some_and(|s| s.ends_with("-game")) {
            return;
        }
        if self.snapshot.as_deref() == Some("cloud-owners") {
            self.pick_cloud_player(i, cx);
            return;
        }
        let (o, _) = self.cloud_owner(i, Some(self.rt.steam.generation)).unwrap();
        let mut files = Vec::new();
        if self.snapshot.as_deref() != Some("cloud-empty") {
            for (n, title) in [
                "QuickSave-3",
                "AutoSave-15",
                "ManualSave-1",
                "AutoSave-14",
                "QuickSave-2",
                "AutoSave-13",
            ]
            .iter()
            .enumerate()
            {
                files.push(File {
                    name: format!("WinSavedGames/CD Projekt Red/Cyberpunk 2077/{title}/sav.dat"),
                    modified: Some(1797856620 - n as u64 * 1800),
                    bytes: Some(3_200_000 + 94000 * n as u64),
                });
            }
        }
        self.rt.cloud.owner = Some(o);
        self.rt.cloud.finish(Some(Listing {
            owner: o.steam,
            appid: o.app,
            files,
            quota: Some(Quota {
                used_files: None,
                used_bytes: None,
                max_files: Some(1000),
                max_bytes: Some(100000000),
            }),
        }));
        if self
            .snapshot
            .as_ref()
            .is_some_and(|s| s.ends_with("cloud-copy"))
        {
            self.rt.cloud.result_row = Some(2);
            self.rt.cloud.result = Some(Ok(format!("DASH-{}-1797853020-1.sav", o.app)));
        }
        if self
            .snapshot
            .as_ref()
            .is_some_and(|s| s.ends_with("cloud-archive"))
        {
            self.rt.cloud.copying = Some(CopyJob::Archive);
            self.rt.cloud.archive_done = 3;
        }
        self.goto(P::Cloud(i));
        self.preview_comparison();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dash_cm::cloud::File;
    use gpui::AppContext;
    fn save_copy(
        folder: &std::path::Path,
        app: u32,
        stamp: u64,
        bytes: &[u8],
    ) -> Result<String, &'static str> {
        prepare_copy(folder, Some(app), stamp, bytes)?.commit()
    }
    #[test]
    fn cancelled_or_conflicting_copy_never_publishes_or_overwrites_a_save() {
        let root = tempfile::tempdir().unwrap();
        let pending = prepare_copy(root.path(), Some(123), 456, b"private").unwrap();
        let file = root.path().join(&pending.name);
        assert!(!file.exists());
        drop(pending);
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
        let pending = prepare_copy(root.path(), Some(123), 456, b"private").unwrap();
        std::fs::write(&file, b"another").unwrap();
        assert!(pending.commit().is_err());
        assert_eq!(std::fs::read(file).unwrap(), b"another");
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    }
    #[test]
    fn backup_uses_only_new_local_files_and_never_uses_cloud_paths() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path();
        let first = save_copy(folder, 123, 456, b"original").unwrap();
        let second = save_copy(folder, 123, 456, b"another").unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read(folder.join(&first)).unwrap(), b"original");
        assert_eq!(std::fs::read(folder.join(&second)).unwrap(), b"another");
        assert!(save_copy(&folder.join(first), 123, 456, b"x").is_err());
        assert!(save_copy(&folder.join(".."), 123, 456, b"x").is_err());
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 2);
    }

    #[test]
    fn backup_rejects_unconfirmed_files_and_resets_on_cloud_close() {
        let mut file = dash_cm::cloud::File {
            name: "../../untrusted.sav".into(),
            modified: Some(1),
            bytes: Some(133),
        };
        assert!(super::can_copy(&file));
        file.bytes = Some(super::MAX_COPY_SIZE + 1);
        assert!(!super::can_copy(&file));
        file.bytes = None;
        assert!(!super::can_copy(&file));
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let mut state = super::State {
            copy_lifetime: Some(tx),
            copying: Some(CopyJob::File(1)),
            result: Some(Ok("a.sav".into())),
            ..Default::default()
        };
        state.clear();
        assert_eq!(
            rx.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        );
        assert!(state.copying.is_none() && state.result.is_none() && state.revision > 0);
    }

    fn files(owner: Owner) -> Listing {
        Listing {
            owner: owner.steam,
            appid: owner.app,
            quota: None,
            files: vec![
                File {
                    name: "slot1".into(),
                    bytes: Some(8320),
                    modified: Some(500),
                },
                File {
                    name: "slot2".into(),
                    bytes: Some(1234),
                    modified: Some(2000),
                },
            ],
        }
    }
    #[test]
    fn cloud_payload_must_match_owner_and_game_and_entries_remain_remote() {
        let who = Owner {
            profile: 14,
            steam: 17,
            slot: 45,
            app: 440,
        };
        let mut state = State {
            owner: Some(who),
            revision: 5,
            ..Default::default()
        };
        state.finish(Some(files(Owner { steam: 15, ..who })));
        assert!(matches!(state.status, Status::Unavailable));
        state.finish(Some(files(Owner { app: 730, ..who })));
        assert!(matches!(state.status, Status::Unavailable));
        state.finish(Some(files(who)));
        assert_eq!(state.bytes, Some(9554));
        assert!(matches!(&state.status,Status::Ready(v) if v.files[0].name=="slot2"));
        state.by_size = true;
        state.sort();
        assert!(matches!(&state.status,Status::Ready(v) if v.files[0].name=="slot1"));
        let mut no_size = files(who);
        no_size.files[0].bytes = None;
        state.finish(Some(no_size));
        assert_eq!(state.bytes, None);
        state.clear();
        assert!(state.owner.is_none() && !state.matches(who, None, 5));
        assert!(matches!(state.status, Status::Unavailable));
    }
    #[test]
    fn epic_export_uses_only_a_generated_local_name() {
        let root = tempfile::tempdir().unwrap();
        let data = b"epic save";
        let first = prepare_copy(root.path(), None, 45, data)
            .unwrap()
            .commit()
            .unwrap();
        assert_eq!(first, "DASH-Epic-45-1.sav");
        let second = prepare_copy(root.path(), None, 45, b"two")
            .unwrap()
            .commit()
            .unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read(root.path().join(first)).unwrap(), data);
    }
    #[test]
    fn archive_requires_a_complete_bounded_snapshot() {
        let row = File {
            name: "a.sav".into(),
            modified: Some(7),
            bytes: Some(MAX_COPY_SIZE),
        };
        let check = |rows: Vec<File>| {
            let mut s = State::default();
            s.install(Contents {
                files: rows,
                quota: None,
            });
            s.archive_size()
        };
        assert_eq!(check(vec![row.clone()]), None);
        assert_eq!(check(vec![row.clone(), row.clone()]), None);
        let rows = |n| {
            (0..n)
                .map(|i| File {
                    name: format!("{i}.sav"),
                    ..row.clone()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(check(rows(16)), Some(MAX_ARCHIVE_BYTES));
        assert_eq!(check(rows(17)), None);
        let mut many = rows(MAX_ARCHIVE_FILES + 1);
        for f in &mut many {
            f.bytes = Some(1);
        }
        assert_eq!(check(many), None);
        let mut missing = rows(3);
        missing[2].modified = None;
        assert_eq!(check(missing), None);
    }

    #[gpui::test]
    fn stale_sort_or_cancel_cannot_interrupt_a_new_listing_or_copy(cx: &mut gpui::TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        entity.update(cx, |a, cx| {
            a.preview_epic_awards(cx);
            let i = a.index("cyberpunk");
            let slot = a.rt.egs.generation;
            a.goto(P::Game(i));
            a.cloud_action(Action::Open(i), cx);
            let rev = a.rt.cloud.revision;
            a.rt.cloud.status = Status::Loading;
            a.cloud_action(Action::Sort(slot, rev), cx);
            assert_eq!(a.rt.cloud.revision, rev);
            a.rt.cloud.install(Contents {
                files: vec![],
                quota: None,
            });
            a.cloud_action(Action::Sort(slot, rev), cx);
            assert_ne!(a.rt.cloud.revision, rev);
            a.cloud_action(Action::SaveArchive(slot, rev), cx);
            assert!(a.rt.cloud.copying.is_none());
            a.rt.cloud.copying = Some(CopyJob::Archive);
            let (send, mut recv) = tokio::sync::oneshot::channel();
            a.rt.cloud.copy_lifetime = Some(send);
            a.cloud_action(Action::Cancel(slot, rev), cx);
            assert_eq!(a.rt.cloud.copying, Some(CopyJob::Archive));
            a.cloud_action(Action::Cancel(slot, a.rt.cloud.revision), cx);
            assert!(a.rt.cloud.copying.is_none());
            assert!(matches!(
                recv.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Closed)
            ));
        });
    }
    #[gpui::test]
    fn epic_history_rejects_stale_clicks_and_resets_files_and_owner(cx: &mut gpui::TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        entity.update(cx, |a, cx| {
            a.preview_epic_awards(cx);
            let i = a.index("cyberpunk");
            let slot = a.rt.egs.generation;
            a.goto(P::Game(i));
            a.cloud_action(Action::Open(i), cx);
            a.rt.cloud.preview_epic_files();
            let revision = a.rt.cloud.revision;
            let select = |slot, index| Action::Snapshot { slot, revision, index };
            for bad in [select(slot + 1, 1), select(slot, 3), select(slot, 0)] {
                a.cloud_action(bad, cx);
                assert_eq!(a.rt.cloud.revision, revision);
            }
            a.rt.cloud.copying = Some(CopyJob::Archive);
            a.cloud_action(select(slot, 1), cx);
            assert_eq!(a.rt.cloud.copying, Some(CopyJob::Archive));
            a.rt.cloud.copying = None;
            a.rt.cloud.result = Some(Ok("old.sav".into()));
            let (send, mut recv) = tokio::sync::oneshot::channel();
            a.rt.cloud.list_lifetime = Some(send);
            a.cloud_action(select(slot, 1), cx);
            assert_eq!(a.rt.cloud.epic_snapshot(), Some((1, 3, 1797853000)));
            assert!(a.rt.cloud.result.is_none() && a.rt.cloud.bytes.is_none());
            assert!(a.rt.cloud.archive_size().is_none());
            assert!(matches!(recv.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Closed)));
            a.rt.cloud.preview_epic_files();
            a.cloud_action(select(slot, 2), cx);
            assert_eq!(a.rt.cloud.epic_snapshot(), Some((1, 3, 1797853000)));
            assert!(matches!(&a.rt.cloud.status, Status::Ready(c) if c.files.len() == 4 && c.files.iter().all(|f| f.modified == Some(1797853000))));
            let revision = a.rt.cloud.revision;
            a.rt.profile_key = 0;
            a.cloud_action(Action::Snapshot { slot, revision, index: 0 }, cx);
            assert!(a.rt.cloud.epic_snapshot().is_none());
            assert!(a.rt.cloud.bytes.is_none());
        });
    }

    #[gpui::test]
    fn epic_history_buttons_navigate_even_if_one_snapshot_failed(cx: &mut gpui::TestAppContext) {
        use gpui::{point, px, Modifiers};
        let (app, ui) = cx.add_window_view(|_, cx| {
            let mut a = Launcher::new(cx.focus_handle(), std::time::Instant::now());
            a.motion = false;
            a.rt.prefs.top_nav = true;
            a
        });
        for width in [920., 1366.] {
            ui.simulate_resize(gpui::size(px(width), px(720.)));
            app.update(ui, |a, cx| {
                a.preview_epic_awards(cx);
                let i = a.index("cyberpunk");
                a.goto(P::Game(i));
                a.cloud_action(Action::Open(i), cx);
                a.rt.cloud.preview_epic_files();
            });
            ui.run_until_parked();
            let (right, y) =
                app.read_with(ui, |a, _| (width - a.studio.pad, a.studio.inset[1] + 197.));
            for (dx, expected) in [(153., 0), (63., 1), (63., 2), (63., 2), (153., 1)] {
                ui.simulate_click(point(px(right - dx), px(y)), Modifiers::default());
                ui.run_until_parked();
                assert_eq!(
                    app.read_with(ui, |a, _| a.rt.cloud.epic_snapshot().unwrap().0),
                    expected
                );
            }
        }
    }

    #[gpui::test]
    fn cloud_epic_only_game_removes_snapshot_when_session_changes(cx: &mut gpui::TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        entity.update(cx, |a, cx| {
            a.preview_epic_awards(cx);
            let i = a.index("cyberpunk");
            let slot = a.rt.egs.generation;
            a.goto(P::Game(i));
            assert_eq!(a.games[i].steam, 0);
            assert!(a.cloud_available(i));
            a.cloud_action(Action::Open(i), cx);
            assert!(a.page == P::Cloud(i));
            assert!(a.cloud_valid(i));
            assert_eq!(a.cloud_player(i), Some((slot, "Mira".into(), false)));
            a.rt.cloud.install(Contents {
                files: vec![File {
                    name: "a.sav".into(),
                    modified: Some(1775670000),
                    bytes: Some(42),
                }],
                quota: None,
            });
            assert_eq!(a.rt.cloud.bytes, Some(42));
            let (send, mut recv) = tokio::sync::oneshot::channel();
            a.rt.cloud.copy_lifetime = Some(send);
            a.rt.egs.generation += 1;
            assert!(!a.cloud_valid(i));
            a.reconcile_cloud_owner(i);
            assert!(a.rt.cloud.bytes.is_none() && !a.rt.cloud.is_epic());
            assert!(matches!(
                recv.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Closed)
            ));
            a.go_back();
            assert!(a.page == P::Game(i));
            a.rt.egs.library = None;
            assert!(!a.cloud_available(i));
        });
    }
    #[gpui::test]
    fn cloud_cross_store_picker_is_explicit_and_never_switches_launch_user(
        cx: &mut gpui::TestAppContext,
    ) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        entity.update(cx, |a, cx| {
            a.preview_epic_awards(cx);
            let i = a.index("cyberpunk");
            let original = a.games[i].sources[0].clone();
            let id = 1091500;
            a.games[i].steam = id;
            a.sample_players(i, false, cx);
            a.games[i].sources.push(original);
            a.rt.accounts.invalidate_owners();
            let steam = a.rt.steam.generation;
            let epic = a.rt.egs.generation;
            let launch = a.rt.preferred_owner(&Target::Steam(id));
            a.goto(P::Game(i));
            a.cloud_action(Action::Open(i), cx);
            assert_eq!(a.cloud_options(i).len(), 2);
            assert!(a.cloud_player(i).is_none());
            let rev = a.rt.cloud.revision;
            a.cloud_action(Action::SelectEpic(rev.wrapping_add(1), epic), cx);
            assert!(a.cloud_player(i).is_none());
            a.cloud_action(Action::SelectEpic(rev, epic), cx);
            assert_eq!(a.cloud_player(i), Some((epic, "Mira".into(), true)));
            a.cloud_action(Action::Select(id, steam), cx);
            assert_eq!(a.cloud_player(i).unwrap().0, epic);
            a.rt.cloud.install(Contents {
                files: vec![],
                quota: None,
            });
            a.cloud_action(Action::Pick(epic), cx);
            assert!(a.rt.cloud.bytes.is_none());
            a.cloud_action(Action::SelectEpic(rev, epic), cx);
            assert!(a.cloud_player(i).is_none());
            a.cloud_action(Action::Select(id, steam), cx);
            assert_eq!(a.cloud_player(i), Some((steam, "Atlas".into(), true)));
            assert_eq!(a.rt.preferred_owner(&Target::Steam(id)), launch);
            assert!(!a.rt.cloud.is_epic());
        });
    }
    #[gpui::test]
    fn a_connected_account_without_a_cloud_handle_still_waits(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            a.sample_players(a.index("cyberpunk"), false, cx);
            let user = &mut a.rt.steam;
            assert!(matches!(Access::for_user(user), Access::Ready));
            user.sample_cloud = false;
            assert!(user.connected());
            assert!(matches!(Access::for_user(user), Access::Waiting));
        });
    }

    #[gpui::test]
    fn account_losing_its_license_returns_to_the_remaining_owner(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            a.sample_players(i, true, cx);
            let first = a.rt.steam.generation;
            let second = a.rt.accounts.steam[0].generation;
            let id = a.games[i].steam;
            a.goto(P::Game(i));
            a.cloud_action(Action::Open(i), cx);
            a.cloud_action(Action::Select(id, second), cx);
            let original = a.rt.cloud.owner.unwrap();
            a.rt.cloud.finish(Some(files(original)));
            a.rt.accounts.steam[0].games = Some(std::sync::Arc::new(vec![]));
            a.reconcile_cloud_owner(i);
            assert!(a.rt.cloud.owner.is_none() && a.rt.cloud.bytes.is_none());
            assert_eq!(a.rt.cloud.picking, id);
            a.cloud_action(Action::Select(id, first), cx);
            assert_eq!(a.rt.cloud.owner.unwrap().slot, first);
            let mut offline = accounts::Steam::default();
            assert!(matches!(Access::for_user(&offline), Access::Login));
            offline.busy = true;
            assert!(matches!(Access::for_user(&offline), Access::Waiting));
        })
    }
    #[gpui::test]
    fn cloud_selection_is_separate_from_launch_and_private_data_expires_on_back(
        cx: &mut gpui::TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            a.sample_players(i, true, cx);
            let first = a.rt.steam.generation;
            let second = a.rt.accounts.steam[0].generation;
            let id = a.games[i].steam;
            let target = Target::Steam(id);
            let preferred = a.rt.preferred_owner(&target);
            a.goto(P::Game(i));
            a.scroll = 237.;
            a.cloud_action(Action::Open(i), cx);
            assert!(a.page == P::Cloud(i));
            assert!(a.rt.cloud.owner.is_none());
            assert_eq!(a.cloud_options(i).len(), 2);
            a.cloud_action(Action::Select(id, first), cx);
            let original = a.rt.cloud.owner.unwrap();
            assert_eq!(original.slot, first);
            let request = a.rt.cloud.revision;
            assert!(matches!(a.rt.cloud.status, Status::Unavailable));
            a.rt.cloud.finish(Some(files(original)));
            a.cloud_action(Action::Pick(first), cx);
            assert!(a.rt.cloud.owner.is_none() && a.rt.cloud.bytes.is_none());
            a.cloud_action(Action::Select(id + 1, second), cx);
            assert!(a.rt.cloud.owner.is_none());
            a.cloud_action(Action::Select(id, second), cx);
            assert_eq!(a.cloud_player(i).unwrap().0, second);
            assert_eq!(a.rt.preferred_owner(&target), preferred);
            assert!(!a.rt.cloud.matches(original, None, request));
            assert!(matches!(a.rt.cloud.status, Status::Unavailable));
            a.cloud_action(Action::Refresh(first), cx);
            assert_eq!(a.cloud_player(i).unwrap().0, second);
            a.rt.hidden_steam.insert(id);
            assert!(!a.cloud_valid(i));
            a.rt.hidden_steam.remove(&id);
            assert!(a.cloud_valid(i));
            a.rt.accounts.steam[0].licenses_changing = true;
            a.rt.cloud.invalidate(second);
            assert!(a.rt.cloud.owner.is_none() && !a.cloud_valid(i));
            assert_eq!(a.cloud_options(i).len(), 1);
            a.cloud_action(Action::Select(id, second), cx);
            assert!(a.rt.cloud.owner.is_none());
            a.go_back();
            assert!(a.page == P::Game(i));
            assert_eq!(a.scroll, 237.);
            assert!(a.rt.cloud.owner.is_none());
            a.cloud_action(Action::Open(i), cx);
            assert!(!a.rt.cloud.matches(original, None, request));
            a.rt.profile_key += 1;
            assert!(!a.cloud_valid(i));
        });
    }
}
