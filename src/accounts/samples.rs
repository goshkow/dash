use super::{mpsc, profiles::slot, Arc, Cx, Instant, Launcher, ProtocolGame, Steam, Target};
use crate::model::Launch;

impl Launcher {
    pub(crate) fn sample_players(&mut self, i: usize, two: bool, cx: &mut Cx) {
        let game = &mut self.games[i];
        let id = game.steam;
        let (commands, mut rx) = mpsc::unbounded_channel();
        cx.spawn(async move |_, _| while rx.recv().await.is_some() {})
            .detach();
        let account = |n: u64, name: &str| Steam {
            generation: slot(),
            id: Some(0x0110_0001_0000_0000 + n),
            name: name.into(),
            session: Some(Arc::new("synthetic".into())),
            sample_cloud: true,
            commands: Some(commands.clone()),
            games: Some(Arc::new(vec![ProtocolGame {
                appid: id,
                name: game.title.clone(),
                app_type: Some("game".into()),
                public_build_id: Some(10),
                playtime_forever: 0,
                rtime_last_played: 0,
                img_icon_url: None,
                installdir: None,
                launch: vec![],
            }])),
            pics_received: Some(Instant::now()),
            dlc: std::collections::HashMap::from([(id, vec![2138330])]),
            ..Default::default()
        };
        self.rt.steam = account(1, "Atlas");
        self.rt.user = self.rt.steam.id.unwrap();
        self.rt.profile_key = self.rt.user;
        self.rt.accounts.steam = if two {
            vec![account(2, "Mira")]
        } else {
            vec![]
        };
        self.rt.accounts.invalidate_owners();
        game.owned = true;
        game.sources = vec![Launch {
            target: Target::Steam(id),
            dir: "D:\\DASH Games\\sample".into(),
            bytes: 1000,
        }];
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        extras::{Action, Catalog, Item},
        model::Target,
        Launcher, P,
    };
    use gpui::AppContext;
    #[gpui::test]
    fn switch_progress_never_changes_launch_owner_or_reuses_another_users_badges(
        cx: &mut gpui::TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.index("arc");
            let id = a.games[i].steam;
            a.sample_players(i, true, cx);
            a.goto(P::Awards(i));
            let (primary, _, multiple) = a.award_player(id).unwrap();
            assert!(multiple);
            let secondary = a.rt.accounts.steam[0].generation;
            let target = Target::Steam(id);
            a.rt.accounts.chosen = Some((target.clone(), primary));
            assert!(a.games[i].trophies.is_some());
            a.next_award_player(id, primary, cx);
            assert_eq!(a.rt.preferred_owner(&target), Some(primary));
            assert_eq!(a.award_player(id).unwrap().0, secondary);
            assert_eq!(a.games[i].award_account, a.rt.accounts.steam[0].id);
            assert!(a.games[i].trophies.is_none());
            a.next_award_player(id, primary, cx);
            assert_eq!(a.award_player(id).unwrap().0, secondary);
            a.rt.accounts.steam.clear();
            a.rt.accounts.invalidate_owners();
            a.fetch_game_achievements(i, cx);
            assert_eq!(a.games[i].award_account, a.rt.steam.id);
            assert!(a.award_player(id).is_none());
        });
    }

    #[gpui::test]
    fn confirmed_dlc_never_opens_checkout_and_verification_is_owner_bound(
        cx: &mut gpui::TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            let id = a.games[i].steam;
            a.sample_players(i, false, cx);
            a.goto(P::Extras(id));
            a.rt.prefs.pause_while_playing = true;
            a.rt.playing.insert("other".into());
            let owner = a.rt.steam.generation;
            a.rt.extras = Catalog {
                parent: id,
                ids: vec![2138330],
                items: vec![Item {
                    id: 2138330,
                    name: "Expansion".into(),
                    blurb: String::new(),
                    art: None,
                    soundtrack: false,
                    price: None,
                    discount: 0,
                }],
                ..Default::default()
            };
            a.extra_action(Action::Checkout(id, 2138330), cx);
            assert!(a.rt.opened.is_empty());
            a.extra_action(Action::Verify(id, owner + 1), cx);
            assert!(a.rt.transfers.is_empty());
            a.extra_action(Action::Verify(id, owner), cx);
            a.extra_action(Action::Verify(id, owner), cx);
            assert_eq!(a.rt.transfers.len(), 1);
            assert!(a.rt.transfers[0].matches(&Target::Steam(id)));
        });
    }
}

#[test]
fn game_status_upgrade_does_not_opt_in_secondary_accounts() {
    use crate::library::Prefs;
    let mut prefs = serde_json::from_str::<Prefs>(r#"{"start_page":1}"#).unwrap();
    assert!(prefs.steam_playing.permits(true));
    assert!(!prefs.steam_playing.permits(false));
    prefs.steam_playing = prefs.steam_playing.next();
    assert!(!prefs.steam_playing.permits(true) && !prefs.steam_playing.permits(false));
    prefs.steam_playing = prefs.steam_playing.next();
    let reloaded: Prefs = serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
    assert!(reloaded.steam_playing.permits(true) && reloaded.steam_playing.permits(false));
    assert_eq!(reloaded.start_page, 1);
}
