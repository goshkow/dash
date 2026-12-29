use crate::{runtime::Runtime, Cx, Launcher, Store, Target, D, P};

impl Runtime {
    /// Only DASH identities count. A library scan can discover a local client,
    /// its profile and installed games before anyone signs in to DASH.
    pub(crate) fn has_accounts(&self) -> bool {
        self.all_steam().any(|a| a.id.is_some()) || self.all_epic().any(|a| !a.id.is_empty())
    }

    fn signed_in(&self, store: Store) -> bool {
        match store {
            Store::Steam => self
                .all_steam()
                .any(|a| a.id.is_some() && a.session.is_some()),
            Store::Epic => self
                .all_epic()
                .any(|a| !a.id.is_empty() && a.session.is_some()),
            Store::Local => false,
        }
    }
}

impl Launcher {
    pub(crate) fn connect_message(&self, store: Store) -> String {
        format!(
            "Войдите в аккаунт {}, в библиотеке которого есть эта игра.",
            store.label()
        )
    }

    /// Called only when the chosen source has no confirmed license.
    /// The game's marketing metadata can refer to a different store.
    pub(crate) fn request_library_access(&mut self, target: &Target, cx: &mut Cx) {
        let store = target.store();
        if store == Store::Local {
            return;
        }
        if self.rt.signed_in(store) {
            self.notice(&format!(
                "Лицензия на игру в {} не подтверждена. Проверьте аккаунт и обновите библиотеку.",
                store.label()
            ));
        } else {
            self.popup = D::Connect(store);
        }
        cx.notify();
    }

    pub(crate) fn add_account(&mut self, store: Store, cx: &mut Cx) {
        if store == Store::Local {
            return;
        }
        // A fresh embedded Epic login covers the current page. Keep its navigation
        // history. Steam QR, pending challenges and the demo use the accounts page.
        if store == Store::Epic
            && self.popup == D::Connect(store)
            && !self.demo
            && !self.rt.egs.waiting
            && !self.rt.egs.busy
        {
            self.popup = D::None;
        } else {
            self.goto(P::Settings);
            self.studio.settings_tab = 0;
        }
        // Reopening an existing login should retain the current QR code or
        // browser challenge, including an expected owner on reauthorization.
        match store {
            Store::Steam if !self.rt.steam.busy => self.steam_login(false, cx),
            Store::Epic if !self.rt.egs.waiting && !self.rt.egs.busy => self.begin_epic_login(cx),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{studio::Cmd, Launch, A};
    use gpui::{AppContext, TestAppContext};
    use std::time::Instant;

    #[test]
    fn detected_profiles_and_pending_logins_do_not_skip_welcome() {
        let mut rt = Runtime::default();
        rt.user = 76561198000000007;
        rt.live = true;
        rt.epic_live = true;
        rt.steam.busy = true;
        rt.egs.waiting = true;
        assert!(!rt.has_accounts());
        rt.accounts.steam.push(Default::default());
        rt.accounts.steam[0].id = Some(rt.user);
        assert!(rt.has_accounts());
        rt.accounts.steam.clear();
        rt.accounts.epic.push(Default::default());
        rt.accounts.epic[0].id = "a".repeat(32);
        assert!(rt.has_accounts());
        rt.accounts.epic.clear();
        assert!(!rt.has_accounts());
    }

    #[gpui::test]
    fn selected_source_controls_play_and_install_prompts(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            for target in [Target::Epic("test".into()), Target::Steam(42)] {
                let store = target.store();
                a.rt.steam.id = (store == Store::Epic).then_some(76561198000000007);
                a.rt.egs.id = if store == Store::Steam {
                    "a".repeat(32)
                } else {
                    String::new()
                };
                let game = &mut a.games[0];
                game.store = if store == Store::Steam {
                    Store::Epic
                } else {
                    Store::Steam
                };
                game.drive = 'D';
                game.sources = vec![Launch {
                    target,
                    bytes: 0,
                    dir: "D:/test".into(),
                }];
                a.goto(P::Home);
                a.demo = false;
                a.act(A::Run(0), cx);
                a.demo = true;
                assert!(a.page == P::Home && a.popup == D::Connect(store));
                a.act(A::Dismiss, cx);
                a.rt.couch.active = true;
                a.execute_selected(0, cx);
                assert!(a.popup == D::Connect(store));
                a.act(A::Dismiss, cx);
                a.games[0].drive = '-';
                a.games[0].sources[0].dir.clear();
                a.begin_install(0, None, cx);
                assert!(a.popup == D::Connect(store));
                a.act(A::Dismiss, cx);
                a.queue_install(0, None, cx);
                assert!(a.popup == D::Connect(store));
                assert!(
                    a.rt.playing.is_empty() && a.rt.transfers.is_empty() && a.rt.opened.is_empty()
                );
                a.rt.couch.active = false;
                a.act(A::Ui(Cmd::AddAccount(store)), cx);
                assert!(a.popup == D::None && a.page == P::Settings && a.studio.settings_tab == 0);
            }
        });
    }

    #[gpui::test]
    fn other_steam_user_keeps_files_busy_without_claiming_their_activity(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            a.sample_players(i, true, cx);
            let id = a.games[i].steam;
            let owner = a.rt.steam.id.unwrap() as u32;
            let other = a.rt.accounts.steam[0].id.unwrap() as u32;
            a.motion = false;
            a.slide = 1;
            assert!(a.set_steam_activity(id, other));
            assert_eq!(a.slide, 1);
            assert!(a.game_in_use(&a.games[i]) && !a.is_playing(&a.games[i]));
            assert!(!a.rt.own_steam_activity());
            a.goto(P::Games);
            a.goto(P::Home);
            assert_eq!(a.slide, 1);
            assert_ne!(a.hero_status(&a.games[i]), "ВЫ СЕЙЧАС В ИГРЕ");
            a.execute_selected(i, cx);
            assert!(a.popup == D::Notice && a.rt.status.contains("уже запущена"));
            assert!(a.rt.playing.is_empty() && a.rt.starting.is_empty());
            a.queue_install(i, None, cx);
            assert!(a.rt.transfers.is_empty() && a.rt.accounts.pending_install.is_none());

            // Same AppID, different ActiveUser. Both transitions must repaint.
            assert!(a.set_steam_activity(id, owner));
            assert!(a.rt.own_steam_activity());
            assert!(a.is_playing(&a.games[i]));
            assert!(!a.set_steam_activity(id, owner));
            assert!(a.set_steam_activity(id, other));
            assert!(!a.is_playing(&a.games[i]));
            a.rt.steam.id = a.rt.accounts.steam[0].id;
            assert!(a.is_playing(&a.games[i]));
            a.rt.steam.id = None;
            assert!(!a.is_playing(&a.games[i]));
            assert!(a.set_steam_activity(0, 0));
            assert!(!a.game_in_use(&a.games[i]));
        });
    }

    #[gpui::test]
    fn secondary_session_without_a_license_and_local_files_do_not_request_login(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.rt.accounts.steam.push(Default::default());
            let steam = &mut a.rt.accounts.steam[0];
            steam.id = Some(76561198000000007);
            steam.session = Some(Default::default());
            a.request_library_access(&Target::Steam(42), cx);
            assert!(a.popup == D::Notice && a.rt.status.contains("Steam"));
            a.act(A::Dismiss, cx);
            a.request_library_access(&Target::File("D:/test.exe".into()), cx);
            a.request_library_access(&Target::Xbox("test".into()), cx);
            assert!(a.popup == D::None);
        });
    }
}
