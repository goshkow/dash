//! A save snapshot belongs to one game license, account session and DASH profile.
//! The listing and its short-lived signed URLs die with the page.
use super::{epic_api, epic_save, Access, Contents, State, Status};
use crate::{accounts, model::Store, Cx, Launcher, P};
use dash_cm::cloud::File;
use egs_api::EpicGames;
use std::sync::{Arc, Weak};

pub(super) struct Source {
    pub slot: u64,
    profile: u64,
    uid: String,
    account: String,
    target: String,
    session: Option<Weak<EpicGames>>,
    history: Option<Arc<epic_api::Links>>,
    selected: usize,
    pub archive: Option<Arc<Archive>>,
}

impl State {
    /// Only expose the selected date and position, never a signed object URL.
    pub(crate) fn epic_snapshot(&self) -> Option<(usize, usize, u64)> {
        let source = self.epic.as_ref()?;
        let history = source.history.as_ref()?;
        Some((
            source.selected,
            history.len(),
            history.stamp(source.selected)?,
        ))
    }

    #[cfg(any(test, feature = "previews"))]
    pub(super) fn preview_epic_files(&mut self) {
        let Some(source) = self.epic.as_mut() else {
            return;
        };
        let links = source
            .history
            .get_or_insert_with(|| Arc::new(epic_api::Links::preview()));
        let selected = source.selected;
        let stamp = links.stamp(selected).unwrap();
        let files = [
            "ManualSave-1/sav.dat",
            "ManualSave-1/metadata.9.json",
            "AutoSave-6/sav.dat",
            "AutoSave-6/metadata.9.json",
            "QuickSave-3/sav.dat",
        ]
        .into_iter()
        .take(5 - selected)
        .enumerate()
        .map(|(n, name)| File {
            name: name.into(),
            modified: Some(stamp),
            bytes: Some(if n % 2 == 0 {
                3_120_000 + n as u64 * 64000
            } else {
                3644
            }),
        })
        .collect();
        self.install(Contents { files, quota: None });
    }
}

pub(super) struct Archive {
    snapshot: epic_api::Snapshot,
    saves: Vec<epic_save::Save>,
    unavailable: std::collections::HashSet<String>,
}

impl Archive {
    async fn load(
        links: &Arc<epic_api::Links>,
        api: &EpicGames,
        account: &str,
        app: &str,
        index: usize,
    ) -> Result<Self, ()> {
        let (snapshot, manifest) = links.snapshot(api, account, app, index).await?;
        let saves = epic_save::parse(&manifest, app, account).ok_or(())?;
        let unavailable = saves
            .iter()
            .filter(|save| !epic_save::available(save, |id| snapshot.has(id)))
            .map(|f| f.name.clone())
            .collect();
        Ok(Self {
            snapshot,
            saves,
            unavailable,
        })
    }

    pub(super) fn missing(&self, file: &File) -> bool {
        self.unavailable.contains(&file.name)
    }
    pub(super) async fn download(&self, file: &File) -> Option<Vec<u8>> {
        let save = self
            .saves
            .iter()
            .find(|f| f.name == file.name && Some(f.bytes) == file.bytes)?;
        if self.missing(file)
            || Some(self.snapshot.stamp) != file.modified
            || !super::can_copy(file)
        {
            return None;
        }
        let bytes = epic_save::read(save, &self.snapshot).await?;
        (bytes.len() as u64 == save.bytes).then_some(bytes)
    }
}

fn display(user: &accounts::epic::Epic) -> String {
    let name = user.library.as_ref().map_or("", |lib| lib.name.trim());
    if name.is_empty() {
        "Epic Games".into()
    } else {
        name.into()
    }
}

impl Launcher {
    pub(super) fn cloud_epic_options(&self, i: usize) -> Vec<(u64, String, Access, Store)> {
        let Some(g) = self.games.get(i) else {
            return vec![];
        };
        if !g.owned || !g.sources.iter().any(|s| s.target.store() == Store::Epic) {
            return vec![];
        }
        self.rt
            .all_epic()
            .filter_map(|u| {
                let (user, _) = self.epic_player_source(i, Some(u.generation))?;
                Some((
                    user.generation,
                    format!("{}  ·  {}", display(user), &user.id[user.id.len() - 4..]),
                    Access::Ready,
                    Store::Epic,
                ))
            })
            .collect()
    }
    pub(super) fn cloud_epic_player(&self, i: usize) -> Option<(u64, String)> {
        let source = self.rt.cloud.epic.as_ref()?;
        let game = self.games.get(i)?;
        if !game.owned || game.uid != source.uid || source.profile != self.rt.profile_key {
            return None;
        }
        let (user, target) = self.epic_player_source(i, Some(source.slot))?;
        let valid = match (&source.session, &user.session) {
            (Some(old), Some(session)) => old.ptr_eq(&Arc::downgrade(session)),
            (None, None) => cfg!(any(test, feature = "previews")),
            _ => false,
        };
        (valid && user.id == source.account && source.target == target)
            .then(|| (source.slot, display(user)))
    }
    pub(super) fn open_epic_cloud(&mut self, i: usize, slot: u64, cx: &mut Cx) {
        self.load_epic_cloud(i, slot, None, 0, cx);
    }

    pub(super) fn select_epic_snapshot(&mut self, i: usize, index: usize, cx: &mut Cx) {
        let Some(source) = &self.rt.cloud.epic else {
            return;
        };
        let Some(links) = &source.history else { return };
        if index == source.selected || index >= links.len() {
            return;
        }
        self.load_epic_cloud(i, source.slot, Some(links.clone()), index, cx);
    }

    fn load_epic_cloud(
        &mut self,
        i: usize,
        slot: u64,
        history: Option<Arc<epic_api::Links>>,
        selected: usize,
        cx: &mut Cx,
    ) {
        let Some((user, target)) = self.epic_player_source(i, Some(slot)) else {
            return;
        };
        let game = &self.games[i];
        if !game.owned || self.rt.profile_key == 0 {
            return;
        }
        let Some((_, name)) = target.rsplit_once(':') else {
            return;
        };
        let app_name = name.to_owned();
        let account = user.id.clone();
        let api = user.session.clone();
        let revision = self.rt.cloud.revision.wrapping_add(1);
        self.rt.cloud = State {
            picking: game.steam,
            revision,
            by_size: history.is_some() && self.rt.cloud.by_size,
            epic: Some(Source {
                slot,
                profile: self.rt.profile_key,
                uid: game.uid.clone(),
                account: account.clone(),
                target: target.to_owned(),
                session: api.as_ref().map(Arc::downgrade),
                history: history.clone(),
                selected,
                archive: None,
            }),
            ..Default::default()
        };
        self.enter_cloud(i, cx);
        #[cfg(feature = "previews")]
        if self
            .snapshot
            .as_deref()
            .is_some_and(|s| s.contains("epic-cloud"))
        {
            self.rt.cloud.preview_epic_files();
        }
        if cfg!(any(test, feature = "previews")) || self.demo {
            return;
        }
        let (Some(api), Some(service)) = (api, accounts::service()) else {
            return;
        };
        self.rt.cloud.status = Status::Loading;
        let (stop, cancelled) = tokio::sync::oneshot::channel();
        self.rt.cloud.list_lifetime = Some(stop);
        let job = service.spawn(async move {
            tokio::select! {
                biased;
                _ = cancelled => Err(()),
                result = async {
                    let links = match history {
                        Some(links) => links,
                        None => Arc::new(epic_api::list(&api, &account, &app_name).await?),
                    };
                    // A broken or expired manifest must not hide the rest of the history.
                    let archive = if links.len() == 0 {
                        Ok(None)
                    } else {
                        Archive::load(&links, &api, &account, &app_name, selected).await.map(Some)
                    };
                    Ok((links, archive))
                } => result,
            }
        });
        cx.spawn(async move |weak, cx| {
            let data = job.await.unwrap_or(Err(()));
            let _ = weak.update(cx, |a, cx| {
                let P::Cloud(j) = a.page else { return };
                if a.rt.cloud.revision != revision
                    || a.cloud_epic_player(j).is_none_or(|(s, _)| s != slot)
                {
                    return;
                }
                let state = &mut a.rt.cloud;
                state.list_lifetime = None;
                state.status = Status::Unavailable;
                if let Ok((links, archive)) = data {
                    let Some(source) = state.epic.as_mut() else {
                        return;
                    };
                    source.history = Some(links);
                    let Ok(archive) = archive else {
                        cx.notify();
                        return;
                    };
                    let files = archive.as_ref().map_or_else(Vec::new, |v| {
                        v.saves
                            .iter()
                            .map(|f| File {
                                name: f.name.clone(),
                                modified: Some(v.snapshot.stamp),
                                bytes: Some(f.bytes),
                            })
                            .collect()
                    });
                    source.archive = archive.map(Arc::new);
                    state.install(Contents { files, quota: None });
                }
                cx.notify();
            });
        })
        .detach()
    }
}
