use super::{library, Cx, Launcher, Operation, Path, PathBuf, Queue};
use std::collections::BTreeMap;

type Folders = BTreeMap<char, PathBuf>;

fn available(disk: char, folder: &Path) -> bool {
    disk == library::drive(folder)
        && super::is_local_folder(folder)
        && super::epic::check_write_root(folder).is_ok()
        && super::steam_protection::Guard::new(folder, None).is_ok()
}

pub fn destinations(custom: &Folders) -> BTreeMap<char, (PathBuf, u64)> {
    library::discovery::roots()
        .into_iter()
        .filter(|p| p.file_name().is_some_and(|s| s == "Games"))
        .filter_map(|p| {
            let disk = library::drive(&p);
            let dir = match custom.get(&disk) {
                Some(folder) if available(disk, folder) => folder.clone(),
                Some(_) => return None,
                None => p.with_file_name("DASH Games"),
            };
            Some((disk, (dir, crate::native::capacity(disk)?.1)))
        })
        .collect()
}

impl Queue {
    fn uses_folder(&self, disk: char) -> bool {
        self.jobs.iter().any(|j| {
            (j.operation == Operation::Install && j.row.disk == Some(disk))
                || matches!(&j.operation,Operation::Move { root: folder, .. } if library::drive(folder)==disk)
        })
    }
}

impl Launcher {
    fn editing_search_folders(&self) -> bool {
        self.page == crate::P::Settings && self.studio.settings_tab == 2 && !self.rt.loading
    }

    fn apply_search_folders(&mut self, next: Vec<PathBuf>, cx: &mut Cx) {
        let previous = std::mem::replace(&mut self.rt.prefs.discovery_folders, next);
        if !self.try_save_prefs() {
            self.rt.prefs.discovery_folders = previous;
        } else if !self.rt.prefs.disable_discovery {
            self.sync(cx);
        }
        cx.notify();
    }

    pub(crate) fn remove_search_folder(&mut self, index: usize, cx: &mut Cx) {
        if !self.editing_search_folders() || index >= self.rt.prefs.discovery_folders.len() {
            return;
        }
        let mut next = self.rt.prefs.discovery_folders.clone();
        next.remove(index);
        self.apply_search_folders(next, cx);
    }

    fn add_search_folder(&mut self, folder: PathBuf, cx: &mut Cx) {
        use library::discovery::{same_folder, MAX_FOLDERS};
        let folders = &self.rt.prefs.discovery_folders;
        if folders.iter().any(|p| same_folder(p, &folder)) {
            self.notice("Эта папка уже есть в списке поиска.");
        } else if folders.len() >= MAX_FOLDERS {
            self.notice("Достигнут лимит папок поиска. Уберите одну из списка.");
        } else {
            let mut next = folders.clone();
            next.push(folder);
            self.apply_search_folders(next, cx);
        }
    }

    pub(crate) fn pick_search_folder(&mut self, cx: &mut Cx) {
        if !self.editing_search_folders() || self.rt.prefs.disable_discovery {
            return;
        }
        let owner = (self.rt.session, self.rt.profile_key);
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Выбрать папку с установленными играми".into()),
        });
        cx.spawn(async move |weak, cx| {
            let picked = match picker.await {
                Ok(Ok(None)) => return,
                Ok(Ok(Some(mut paths))) if paths.len() == 1 => paths.pop(),
                _ => None,
            };
            let folder = cx
                .background_executor()
                .spawn(async move { picked.filter(|p| library::discovery::valid_search_folder(p)) })
                .await;
            let _ = weak.update(cx, |app, cx| {
                if !app.editing_search_folders()
                    || app.rt.prefs.disable_discovery
                    || (app.rt.session, app.rt.profile_key) != owner
                {
                    return;
                }
                if let Some(path) = folder {
                    app.add_search_folder(path, cx);
                } else {
                    app.notice("Выберите папку на локальном диске без ссылок или перенаправлений.");
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_folder(&mut self, disk: char, folder: Option<PathBuf>, cx: &mut Cx) {
        if self.rt.installs.uses_folder(disk) {
            self.notice("На этом диске есть задачи в очереди. Сначала завершите или отмените их");
        } else {
            let prefs = &mut self.rt.prefs;
            if let Some(folder) = folder {
                prefs.install_folders.insert(disk, folder);
                prefs.install_drive = Some(disk);
            } else {
                prefs.install_folders.remove(&disk);
            }
            // Discard any receipt scan begun against the previous folder.
            self.rt.installs.invalidate();
            self.save();
        }
        cx.notify();
    }
    pub(crate) fn reset_install_folder(&mut self, disk: char, cx: &mut Cx) {
        if self.page == crate::P::Settings
            && self.studio.settings_tab == 3
            && self.rt.prefs.install_folders.contains_key(&disk)
        {
            self.set_folder(disk, None, cx);
        }
    }
    pub(crate) fn pick_install_folder(&mut self, cx: &mut Cx) {
        if self.page != crate::P::Settings || self.studio.settings_tab != 3 || self.rt.loading {
            return;
        }
        let profile = self.rt.profile_key;
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Выбрать папку для игр".into()),
        });
        cx.spawn(async move |weak,cx|{
            let picked = match picker.await {
                Ok(Ok(None)) => return,
                Ok(Ok(Some(mut paths))) if paths.len()==1 => paths.pop(),
                _=>None,
            };
            let folder=cx.background_executor().spawn(async move {
                let folder=picked?;
                let disk=library::drive(&folder);
                if !destinations(&Folders::new()).contains_key(&disk) || !available(disk,&folder) { return None; }
                Some((disk,folder))
            }).await;
            let _=weak.update(cx,|app,cx|{
                if app.rt.loading || app.rt.profile_key!=profile || app.page!=crate::P::Settings || app.studio.settings_tab!=3 {return;}
                if let Some((disk,path)) = folder {
                    app.set_folder(disk,Some(path),cx);
                } else {
                    app.notice("Выберите локальную папку для игр без ссылок, вне служебных папок Steam, Epic Games и Windows.");
                    cx.notify();
                }
            });
        }).detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn steam_picker_allows_common_but_not_client_data() {
        let tmp = tempfile::tempdir().unwrap();
        let steam = tmp.path().join("Steam");
        let apps = steam.join("steamapps");
        let common = apps.join("common");
        let config = steam.join("config");
        std::fs::create_dir_all(&common).unwrap();
        std::fs::create_dir_all(&config).unwrap();
        let disk = library::drive(&steam);
        assert!(available(disk, &common));
        for dir in [steam, apps, config] {
            assert!(crate::install::is_local_folder(&dir));
            assert!(!available(disk, &dir));
        }
    }

    #[test]
    fn game_picker_preserves_read_access_to_epic_metadata_without_granting_write_access() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("Epic Games/Installed");
        let meta = game.join(".EgStore");
        let client = tmp.path().join("com.epicgames.eglv2/settings");
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::create_dir_all(&client).unwrap();
        let disk = library::drive(&game);
        assert!(available(disk, &game));
        for dir in [meta, client] {
            assert!(crate::install::is_local_folder(&dir));
            assert!(!available(disk, &dir));
        }
    }

    #[test]
    fn search_folder_matching_ignores_case_and_separators() {
        use library::discovery::same_folder;
        assert!(same_folder(
            Path::new("D:/Мои игры/"),
            Path::new(r"d:\мои Игры")
        ));
        assert!(!same_folder(Path::new("D:/Shelf"), Path::new("E:/Shelf")));
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn search_folder_click_cannot_remove_a_different_profiles_folder(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::studio::Cmd;
        use gpui::AppContext;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            a.demo = true;
            a.page = crate::P::Settings;
            a.studio.settings_tab = 2;
            a.rt.loading = false;
            let folder = PathBuf::from("C:/Library");
            a.add_search_folder(folder.clone(), cx);
            a.add_search_folder("c:/library".into(), cx);
            let session = a.rt.session;
            a.rt.session += 1;
            a.command(Cmd::RemoveSearchFolder(0, session, a.rt.revision), cx);
            assert_eq!(a.rt.prefs.discovery_folders, vec![folder]);
            a.command(Cmd::RemoveSearchFolder(0, a.rt.session, a.rt.revision), cx);
            assert!(a.rt.prefs.discovery_folders.is_empty());
        });
    }

    #[test]
    fn folder_change_guard_only_blocks_drives_referenced_by_jobs() {
        let mut q = crate::install::grants::tests::queue();
        assert!(q.uses_folder('D'));
        assert!(!q.uses_folder('C'));
        q.jobs[0].operation = Operation::Move { root: PathBuf::from(r"C:\New Folder"), record: [0; 32] };
        assert!(!q.uses_folder('D'));
        assert!(q.uses_folder('C'));
        q.jobs.clear();
        assert!(!q.uses_folder('C'));
    }

    #[test]
    fn folders_are_per_drive_and_must_exist_without_redirection() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("Мои игры");
        let d = library::drive(&dir);
        assert!(!available(d, &dir));
        std::fs::create_dir(&dir).unwrap();
        assert!(available(d, &dir));
        assert!(!available('?', &dir));
        assert!(!available(d, &dir.join("..")));
        let mut custom = Folders::from([(d, dir.clone())]);
        let prefs = library::Prefs {
            install_drive: Some(d),
            install_folders: custom.clone(),
            ..Default::default()
        };
        let decoded: library::Prefs =
            serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        assert_eq!(decoded.install_folders, custom);
        if destinations(&Folders::new()).contains_key(&d) {
            assert_eq!(destinations(&custom).get(&d).unwrap().0, dir);
            custom.insert(d, dir.join("removed"));
            assert!(!destinations(&custom).contains_key(&d));
        }
    }
}
